//! Types into the real shell, in a simulated terminal, and reads its screen.

#![cfg_attr(
    unix,
    expect(clippy::disallowed_methods, reason = "nobody waits for a test")
)]
#![cfg(unix)]

use std::fs;
use std::io::{Read, Write};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

const TIMEOUT: Duration = Duration::from_secs(8);

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

struct Terminal {
    screen: Arc<Mutex<vt100::Parser>>,
    input: Writer,
    child: Box<dyn Child + Send + Sync>,
    dir: PathBuf,
    _master: Box<dyn MasterPty + Send>,
}

impl Terminal {
    /// Starts the shell in a new directory with nothing remembered.
    fn new(name: &str) -> Self {
        Self::with_config(name, "")
    }

    /// The same, with more code in its configuration.
    fn with_config(name: &str, more: &str) -> Self {
        Self::with_modules(name, more, &[])
    }

    /// The same, with other files next to the configuration.
    fn with_modules(name: &str, more: &str, modules: &[(&str, &str)]) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("rsh-{name}-{id}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home/projects/alpha")).expect("directories");
        fs::create_dir_all(dir.join("home/projects/beta")).expect("directories");
        fs::write(dir.join("home/notes.txt"), "one\ntwo\nthree\n").expect("file");
        fs::create_dir_all(dir.join("home/.config/rsh")).expect("directories");
        let config = "use std::*;\nfn double(x: int) -> int { x * 2 }\nfn base() -> int { 21 }\n";
        fs::write(
            dir.join("home/.config/rsh/config.rsh"),
            config.to_owned() + more,
        )
        .expect("file");
        for (file, text) in modules {
            fs::write(dir.join("home/.config/rsh").join(file), text).expect("file");
        }

        let size = PtySize {
            rows: 24,
            cols: 80,
            ..PtySize::default()
        };
        let pair = native_pty_system().openpty(size).expect("a terminal");
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_rsh"));
        command.cwd(dir.join("home"));
        command.env("HOME", dir.join("home"));
        command.env("RSH_DATA", dir.join("data"));
        command.env("MANPATH", dir.join("man"));
        command.env("TERM", "xterm-256color");
        // Programs that a test puts there stand in for real ones.
        let path = std::env::var("PATH").unwrap_or_default();
        command.env("PATH", format!("{}:{path}", dir.join("bin").display()));
        // Stands in for an editor: it changes the file and ends.
        command.env("EDITOR", "sed -i s/draft/final/");
        command.env_remove("VISUAL");
        command.env_remove("NO_COLOR");
        command.env_remove("XDG_CONFIG_HOME");
        let child = pair.slave.spawn_command(command).expect("the shell");
        let mut output = pair.master.try_clone_reader().expect("output");
        let input: Writer = Arc::new(Mutex::new(pair.master.take_writer().expect("input")));
        let rows = NonZeroU16::new(24).expect("not zero");
        let cols = NonZeroU16::new(80).expect("not zero");
        let screen = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 0)));
        let (shown, answers) = (Arc::clone(&screen), Arc::clone(&input));
        std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(len @ 1..) = output.read(&mut buffer) {
                let mut screen = shown.lock().expect("screen");
                screen.process(&buffer[..len]);
                if buffer[..len].windows(4).any(|w| w == b"\x1b[6n") {
                    let (row, col) = screen.screen().cursor_position();
                    let mut input = answers.lock().expect("input");
                    let _ = write!(input, "\x1b[{};{}R", row + 1, col + 1);
                }
            }
        });
        let terminal = Self {
            screen,
            input,
            child,
            dir,
            _master: pair.master,
        };
        terminal.until("prompt", |screen| screen == "~\n>");
        terminal
    }

    fn send(&self, keys: &str) {
        let mut input = self.input.lock().expect("input");
        input.write_all(keys.as_bytes()).expect("typed");
        input.flush().expect("typed");
    }

    /// What is on the screen, without the times at the right.
    fn text(&self) -> String {
        let all = self.all();
        let rows = all.lines().map(|row| match row.rsplit_once("  ") {
            Some((left, right)) if is_time(right) => left.trim_end(),
            _ => row,
        });
        rows.collect::<Vec<_>>().join("\n")
    }

    fn all(&self) -> String {
        let screen = self.screen.lock().expect("screen");
        let rows: Vec<String> = screen
            .screen()
            .rows(0, 80)
            .map(|row| row.to_string())
            .collect();
        rows.join("\n").trim_end().to_owned()
    }

    /// Waits for a screen like this, and returns it: the next may differ.
    #[track_caller]
    fn until(&self, what: &str, check: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        loop {
            let text = self.text();
            if check(&text) {
                return text;
            }
            let late = start.elapsed() > TIMEOUT;
            assert!(!late, "no {what} on screen:\n{text}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    fn wait(&self, text: &str) {
        self.until(text, |screen| screen.contains(text));
    }

    /// Puts a program where the shell finds it.
    fn program(&self, name: &str, text: &str) {
        let file = self.dir.join("bin").join(name);
        fs::create_dir_all(self.dir.join("bin")).expect("a directory");
        // Another process writes it. Were it open here, a program that another
        // test starts could hold on to it, and Linux would not run it.
        let mut writer = Command::new("tee");
        let writer = writer
            .arg(&file)
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        let mut writer = writer.spawn().expect("tee");
        let input = writer.stdin.take();
        let text = format!("#!/bin/sh\n{text}\n");
        input
            .expect("input")
            .write_all(text.as_bytes())
            .expect("a program");
        writer.wait().expect("tee");
        let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&file, runs).expect("permissions");
    }

    /// Clears the screen, runs a line, and returns what it showed.
    #[track_caller]
    fn run(&self, line: &str) -> String {
        self.send("\x15\x0c");
        self.until("empty screen", |screen| {
            screen.lines().count() == 2 && screen.ends_with("\n>")
        });
        self.send(line);
        self.send("\r");
        let text = self.until("next prompt", |screen| {
            let marks = screen.lines().filter(|line| line.starts_with('>'));
            marks.count() >= 2 && screen.ends_with("\n>")
        });
        let lines: Vec<&str> = text.trim_end().lines().collect();
        // Each prompt has two rows.
        lines[2..lines.len() - 2].join("\n").trim_end().to_owned()
    }
}

/// Whether this ends like `took 2.5s 14:05`.
fn is_time(text: &str) -> bool {
    let clock = text.get(text.len().saturating_sub(5)..).unwrap_or_default();
    clock.replace(|c: char| c.is_ascii_digit(), "0") == "00:00"
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn runs_code_and_commands() {
    let t = Terminal::new("mixed");
    assert_eq!(t.run("double(base())"), "42");
    assert_eq!(t.run("let name = \"a b\";"), "");
    assert_eq!(t.run("echo {name}! {double(4)}"), "a b! 8");
    assert_eq!(t.run("printf '%s|' {name} x"), "a b|x|¬");
    assert_eq!(t.run("cat notes.txt | search t | tr a-z A-Z"), "TWO\nTHREE");
    assert_eq!(
        t.run("sort -r < notes.txt > out.txt && cat out.txt"),
        "two\nthree\none"
    );
    assert_eq!(t.run("false || echo no && echo yes"), "no\nyes");
    assert_eq!(t.run("false && echo no; echo done"), "done");
    assert_eq!(t.run("yes | head -n 2"), "y\ny");
    assert_eq!(t.run("ls *.txt"), "notes.txt  out.txt");
    assert_eq!(t.run("xyzzy"), "error: program `xyzzy` not found");
}

#[test]
fn says_what_was_meant() {
    let t = Terminal::new("hints");
    t.run("pub fn greet_all() {}");
    t.program("frobnicate", "");
    let hint = |line: &str| {
        let shown = t.run(line);
        let (_, hint) = shown.split_once(" not found\n  = help: ").expect(&shown);
        hint.to_owned()
    };
    assert_eq!(hint("histroy"), "did you mean `history`?");
    assert_eq!(hint("gret-all"), "did you mean `greet-all`?");
    assert_eq!(hint("frobnicat"), "did you mean `frobnicate`?");
    assert_eq!(hint("projects"), "use `cd projects`");
    assert_eq!(hint("x = 1"), "use `let x = 1;`");
    assert_eq!(
        hint("cat notes.txt | histroy; echo on"),
        "did you mean `history`?\non"
    );
}

#[test]
fn times_commands() {
    let t = Terminal::new("time");
    t.program("slow", "sleep 0.3; echo out; exit 3");
    assert!(t.run("time slow").starts_with("out\ntook "));
    assert_eq!(t.run("shell::status()"), "3");
    // All of the pipe, and only that command of the line.
    assert!(
        t.run("time slow | tr a-z A-Z; print(1)")
            .starts_with("OUT\ntook ")
    );
    assert!(t.run("time ls 2>/dev/null >/dev/null").starts_with("took "));
    assert_eq!(t.run("time"), "error: usage: time <command>");
    assert!(t.run("time --help").contains("how long it took"));
    t.program("time", "echo program $1");
    assert_eq!(t.run("time -p"), "program -p");
}

#[test]
fn redirects_errors() {
    let t = Terminal::new("errors");
    t.program("both", "echo out; echo bad >&2");
    assert_eq!(t.run("both 2>/dev/null"), "out");
    assert_eq!(t.run("both &> /dev/null"), "");
    assert_eq!(t.run("both > /dev/null"), "bad");
    assert_eq!(t.run("both 2> log && cat log"), "out\nbad");
    assert_eq!(t.run("both &>> log && cat log"), "bad\nout\nbad");
    assert_eq!(t.run("both |& tr a-z A-Z"), "OUT\nBAD");
    assert_eq!(t.run("both > /dev/null |& tr a-z A-Z"), "BAD");
    // The commands of the shell do the same.
    assert_eq!(t.run("ls nope 2>/dev/null"), "");
    assert_eq!(t.run("shell::status()"), "1");
    assert!(t.run("ls nope |& tr a-z A-Z").contains("ERROR: "));
    assert!(t.run("ls nope | cat").contains("error: "));
    // Files are completed after each of them.
    assert_eq!(t.run("both 2> /dev/null > no\t; cat notes.txt"), "out");
}

#[test]
fn edits_lines() {
    let t = Terminal::new("edit");
    // Moves by word, deletes, and types in the middle.
    assert_eq!(
        t.run("echo one three\x1bbtwo \x05 four"),
        "one two three four"
    );
    // A long line wraps, and is still edited correctly.
    let long = "x".repeat(150);
    let shown = t.run(&format!("echo {long}\x01\x1bf \x1b[3~\x05y"));
    assert!(
        shown.replace('\n', "").ends_with(&format!("{long}y")),
        "{shown}"
    );
    // Goes on until the block is closed.
    let shown = t.run("for i in 0..2 {\rprint(\"n{i}\");\r}");
    assert!(shown.ends_with("n0\nn1"), "{shown}");
    // Up finds what starts the same way.
    assert_eq!(t.run("echo last"), "last");
    assert_eq!(t.run("echo on\x1b[A"), "one two three four");
    // The suggestion.
    assert_eq!(t.run("echo la\x1b[C"), "last");
    // Search, then edit what it found.
    assert_eq!(t.run("\x12two\r!"), "one two three four!");
    // Ctrl+C drops the line.
    t.send("echo dropped\x03");
    t.wait("^C");
    assert_eq!(
        t.run("history | search dropped"),
        "history | search dropped"
    );
    let runs = t.run("history -l | search 'echo one'");
    assert!(runs.contains("s ago  ~  echo one"), "{runs}");
    assert!(t.run("history -x").contains("usage: history [-l]"));
}

#[test]
fn completes() {
    let t = Terminal::new("complete");
    t.run("let base = 21;");
    let page = ".SH OPTIONS\n.TP\n.B \\-\\-loud\nMake noise.\n.TP\n.B \\-\\-long\nTake time.\n";
    fs::create_dir_all(t.dir.join("man/man1")).expect("directory");
    fs::write(t.dir.join("man/man1/printf.1"), page).expect("page");
    let sub = ".SH NAME\nprintf-hello \\- Say hello\n";
    fs::write(t.dir.join("man/man1/printf-hello.1"), sub).expect("page");
    assert_eq!(t.run("cat no\t"), "one\ntwo\nthree");
    assert_eq!(t.run("cat ~/nts\t"), "one\ntwo\nthree");
    t.send("\x0cprintf --\t");
    t.wait("Make noise");
    t.wait("Take time");
    // The common part is typed; Tab picks the first.
    t.send("\t");
    t.wait("printf --loud");
    t.send("\x03");
    t.send("\x0cprintf h\t");
    t.wait("printf hello");
    t.send("\x03");
    t.send("\x0cname\x15base.t\t");
    t.wait("base.to_float(");
    t.send("\x03");
    assert_eq!(t.run("echo {ba\t}"), "21");
}

#[test]
fn colours_the_line() {
    let t = Terminal::new("colours");
    t.program("frobnicate", "");
    let colour = |line: &str, col: u16, wanted: u8| {
        t.send("\x15");
        t.until("an empty line", |s| s.ends_with("\n>"));
        t.send(line);
        let start = Instant::now();
        loop {
            let found = {
                let screen = t.screen.lock().expect("screen");
                let row = screen.screen().cursor_position().0;
                let cell = screen.screen().cell(row, col);
                cell.map(|cell| cell.fgcolor())
            };
            if found == Some(vt100::Color::Idx(wanted)) {
                return;
            }
            assert!(start.elapsed() < TIMEOUT, "{line}: {found:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let (red, green, yellow, purple) = (1, 2, 3, 5);
    colour("cd x", 2, green);
    colour("frobnicate x", 2, green);
    colour("frobnicat x", 2, red);
    colour("xyzzy", 6, red);
    colour("cat 'x'", 6, yellow);
    colour("let x", 2, purple);
}

#[test]
fn moves_between_directories() {
    let t = Terminal::new("dirs");
    t.run("cd projects/alpha");
    assert!(t.run("pwd").ends_with("projects/alpha"));
    t.run("cd ../beta");
    t.run("cd -");
    assert!(t.run("pwd").ends_with("projects/alpha"));
    t.run("cd");
    assert!(t.run("z bet").ends_with("projects/beta"));
    assert!(t.run("pwd").ends_with("projects/beta"));
    t.run("z ~/projects/alpha");
    assert!(t.run("pwd").ends_with("projects/alpha"));
    assert_eq!(t.run("z nowhere"), "error: no directory matches `nowhere`");
    let list = t.run("z --list proj");
    assert_eq!(list.lines().count(), 2, "{list}");
    assert!(
        t.run("z -l bet | search -F projects")
            .ends_with("projects/beta")
    );
    assert!(t.run("z --help").starts_with("z [-l | -d]"));
    assert!(t.run("cd --help").starts_with("cd [dir]"));
    assert!(t.run("z --nope").contains("does not know the option"));
    // Forgets the one that is chosen, and `z .` remembers it again.
    t.send("\x15\x0cz -d alph\r");
    t.wait("Forget a directory");
    t.wait("1/");
    t.send("\r");
    t.until("the answer", |s| {
        s.contains("forgot /") && s.ends_with("\n>")
    });
    assert!(t.run("z -l alpha").contains("no directory matches"));
    t.run("z .");
    assert!(t.run("z -l alpha").ends_with("projects/alpha"));
    let path = t.run("z -l beta");
    assert_eq!(t.run(&format!("z -d {path}")), format!("forgot {path}"));
}

#[test]
fn enter_alone_gives_a_prompt() {
    let t = Terminal::new("enter");
    assert_eq!(t.run(""), "");
    assert_eq!(t.run("echo hi"), "hi");
}

#[test]
fn runs_the_program_after_a_caret() {
    let t = Terminal::new("caret");
    assert!(t.run("ls --version").contains("GNU") || cfg!(target_os = "macos"));
    assert_eq!(t.run("which ls"), "ls: built in");
    assert_eq!(t.run("^pwd | ^cat"), t.run("pwd"));
    assert!(t.run("^z").contains("program `z` not found"));
    // The shell's own commands are not offered.
    t.send("\x15\x0c^hist\t");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!t.text().contains("^history"), "{}", t.text());
}

#[test]
fn runs_the_commands_of_a_project() {
    let t = Terminal::new("run");
    let file = t.dir.join("home/run.rsh");
    let text = r#"use std::{env, fs};
enum Os { Linux, Windows }
/// Build it
pub fn build(os: Os, fast: bool) { print("built {os} {fast} {path("notes.txt").exists()}"); }
pub fn fail() -> Result<()> { cmd!("sh -c 'exit 3'").status()?.exit_ok()?; Ok(()) }
pub fn wait() { let _r = cmd!("sleep 60").status(); print("went on"); }
pub fn away() -> Result<()> { env::set_current_dir("/") }
"#;
    assert!(t.run("run").contains("there is no `run.rsh` here"));
    fs::write(&file, text).expect("a file");
    fs::create_dir_all(t.dir.join("home/sub")).expect("a directory");
    t.run("cd sub");
    assert!(t.run("run").contains("build <os> [--fast]  Build it"));
    // The shell stays where it is, also if the file is right there.
    t.run("cd ..");
    t.run("run away");
    assert!(t.run("pwd").ends_with("home"));
    t.run("cd sub");
    t.send("\x15\x0crun bu\t");
    t.until("the command", |screen| screen.ends_with("\n> run build"));
    t.send("w\t--f\t");
    t.wait("run build windows --fast");
    // Commands of a module have two words.
    let module = "/// Serve it\npub fn serve() { print(\"served\"); }";
    fs::write(t.dir.join("home/web.rsh"), module).expect("a file");
    fs::write(&file, text.to_owned() + "pub mod web;").expect("a file");
    t.send("\x15\x0crun we\t");
    t.until("the module", |screen| screen.ends_with("\n> run web"));
    t.send("s\t");
    t.until("its command", |screen| {
        screen.ends_with("\n> run web serve")
    });
    assert_eq!(t.run("run web serve"), "served");
    assert_eq!(t.run("run build linux --fast"), "built Linux true true");
    assert!(t.run("pwd").ends_with("sub"));
    assert_eq!(t.run("run build linux | cat"), "built Linux false true");
    assert!(t.run("run build --fats").contains("did you mean `--fast`?"));
    assert!(t.run("run fail").contains("`sh` failed with status 3"));
    assert_eq!(t.run("shell::status()"), "3");
    t.send("\x15\x0crun wait\r");
    std::thread::sleep(Duration::from_millis(300));
    t.send("\x03");
    t.until("prompt", |screen| screen.ends_with("\n>"));
    assert!(!t.text().contains("went on"));
    assert_eq!(t.run("shell::status()"), "130");
}

#[test]
fn runs_commands_from_code() {
    let t = Terminal::new("cmd");
    let exit = "cmd!(\"sh -c 'exit 4'\").status()?";
    assert_eq!(t.run(exit), "exit status: 4");
    assert_eq!(t.run("shell::status()"), "0");
    let shown = t.run(&format!("{exit}.exit_ok()?"));
    assert!(shown.contains("`sh` failed with status 4"), "{shown}");
    assert_eq!(t.run("shell::status()"), "4");
    // Programs get the terminal, except when their output is kept.
    assert_eq!(
        t.run("cmd!(\"sh -c 'test -t 0 && echo yes'\").status()?.success()"),
        "yes\ntrue"
    );
    assert_eq!(
        t.run("cmd!(\"sh -c 'test -t 0'\").output()?.status.success()"),
        "false"
    );
    // Files, and not the commands of the shell.
    t.send("\x15\x0clet _c = cmd!(\"tail not\t");
    t.wait("cmd!(\"tail notes.txt");
    // Ctrl+C stops the line, and not only the program.
    t.send("\x15\x0cfor i in 0..9 { print(i); let _s = cmd!(\"sleep 60\").status(); }\r");
    t.wait("\n0");
    t.send("\x03");
    t.until("prompt", |screen| screen.ends_with("\n>"));
    assert!(!t.text().contains("\n1"));
    assert_eq!(t.run("shell::status()"), "130");
}

#[test]
fn public_functions_are_commands() {
    let t = Terminal::new("own");
    t.run("enum Os { Linux, MacOs }");
    t.run("pub fn greet_all(who: Os, loud: bool) { print(\"hi {who} {loud}\"); }");
    t.send("\x15\x0cgreet\t");
    t.until("the command", |screen| screen.ends_with("\n> greet-all"));
    t.send("m\t--l\t");
    t.wait("greet-all mac-os --loud");
    assert_eq!(t.run("greet-all mac-os --loud"), "hi MacOs true");
    assert!(
        t.run("greet-all bsd")
            .contains("`who` must be one of linux, mac-os")
    );
    assert_eq!(t.run("shell::status()"), "2");
    assert!(
        t.run("greet-all --help")
            .contains("Usage: greet-all <who> [--loud]")
    );
    assert!(
        t.run("greet-all linux | cat")
            .contains("has no output for others")
    );
    // `cmd!` is for programs only.
    t.run("pub fn again() -> Result<()> { cmd!(\"again\").status()?.exit_ok() }");
    assert!(t.run("again").contains("program `again` not found"));
    // It comes before a command of the shell, which `^` skips as well.
    t.run("pub fn pwd() { print(\"mine\"); }");
    assert_eq!(t.run("pwd"), "mine");
    assert!(t.run("^pwd").ends_with("home"));
}

#[test]
fn commands_can_be_turned_off() {
    let t = Terminal::new("off");
    t.run("cd projects/alpha");
    t.run("shell::disable(\"z\")");
    assert!(
        t.run("shell::disable(\"zz\")")
            .contains("the shell has no command `zz`")
    );
    assert!(t.run("z alpha").contains("program `z` not found"));
    assert_eq!(t.run("help | search remembers"), "");
    // As in the documentation, and in a module.
    let page = include_str!("../../../docs/src/shell.md");
    let at = page.find("use std::{env, shell};").expect("the example");
    let code = page[at..].split("```").next().unwrap_or_default();
    let t = Terminal::with_config("zoxide", code);
    let log = t.dir.join("log");
    let beta = t.dir.join("home/projects/beta");
    let text = format!(
        "echo \"$@\" >> {}\n[ $1 = add ] || echo {}",
        log.display(),
        beta.display()
    );
    t.program("zoxide", &text);
    assert_eq!(t.run("z be ta"), "");
    assert!(t.run("pwd").ends_with("projects/beta"));
    t.run("z ..");
    assert!(t.run("pwd").ends_with("projects"));
    let known = fs::read_to_string(&log).expect("the log");
    assert!(known.starts_with("query -- be ta\nadd -- "), "{known}");
    let saved = fs::read_to_string(t.dir.join("data/dirs.txt")).unwrap_or_default();
    assert!(!saved.contains("beta"), "{saved}");
}

#[test]
fn opens_things() {
    let t = Terminal::new("open");
    let log = t.dir.join("log");
    for name in ["xdg-open", "open"] {
        t.program(name, &format!("echo \"$@\" >> {}\nsleep 3", log.display()));
    }
    // It never ends, but the prompt is back.
    assert_eq!(t.run("open notes.txt"), "");
    assert_eq!(t.run("os::open(\"https://a.example/?b&c\")"), "");
    assert!(
        t.run("open nope")
            .contains("cannot open `nope`: no such file")
    );
    let file = t.dir.join("home/notes.txt");
    let start = Instant::now();
    loop {
        let found = fs::read_to_string(&log).unwrap_or_default();
        let found: Vec<&str> = found.lines().collect();
        if found.len() == 2 {
            // They were started at the same time.
            assert!(found.contains(&&*file.to_string_lossy()), "{found:?}");
            assert!(found.contains(&"https://a.example/?b&c"), "{found:?}");
            break;
        }
        assert!(start.elapsed() < TIMEOUT, "{found:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn runs_lines_in_the_background() {
    let t = Terminal::new("tasks");
    t.run("let name = \"a b\";");
    // The prompt is back at once, and the line keeps its directory.
    t.run("cd projects");
    let started = t.run("sleep 0.4 && ls && echo got {name} && false &");
    assert!(started.starts_with("[1] sleep 0.4 &&"), "{started}");
    t.run("cd");
    assert!(t.run("tasks").starts_with("[1] running for "));
    // Each new prompt tells what has ended.
    let start = Instant::now();
    let mut news = String::new();
    while news.is_empty() && start.elapsed() < TIMEOUT {
        news = t.run("");
    }
    assert!(news.contains("[1] failed with status 1 after "), "{news}");
    let output = t.run("tasks 1");
    assert!(
        output.starts_with("alpha\nbeta\ngot a b\nerror: "),
        "{output}"
    );
    assert_eq!(t.run("shell::status()"), "0");
    // Stopping one stops the programs in it.
    // Other runs of this test have their own.
    let sleep = format!("sleep 77.{}", std::process::id());
    t.run(&format!("{sleep} | cat &"));
    std::thread::sleep(Duration::from_millis(200));
    t.run("tasks -k 2");
    std::thread::sleep(Duration::from_millis(200));
    assert!(t.run("tasks").contains("[2] stopped after"));
    assert_eq!(t.run(&format!("ps -eo args | search -F '{sleep}'")), "");
    // They cannot take the keyboard, and mistakes are found before.
    assert!(t.run("echo {nothing} &").contains("nothing"));
    t.run("ls | pick &");
    std::thread::sleep(Duration::from_millis(200));
    assert!(t.run("tasks 3").contains("needs the keyboard"));
}

/// Files that never answer stand in for a network drive that hangs.
#[test]
fn never_waits_for_a_drive() {
    let t = Terminal::new("hangs");
    t.run("mkdir projects/.git");
    t.run("mkfifo projects/.git/HEAD projects/.git/packed-refs");
    let start = Instant::now();
    t.run("cd projects");
    assert_eq!(t.run("echo one"), "one");
    // Tab finds nothing, and typing goes on.
    t.send("\x15\x0cgit checkout \t");
    std::thread::sleep(Duration::from_millis(100));
    t.send("\t\x15echo two\r");
    t.until("the output", |s| s.ends_with("\ntwo\n\n~/projects\n>"));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn never_leaves_a_paused_program_behind() {
    let t = Terminal::new("paused");
    t.send("\x15\x0ccat\r");
    std::thread::sleep(Duration::from_millis(200));
    t.send("\x1a");
    std::thread::sleep(Duration::from_millis(100));
    t.send("still here\r");
    t.until("an answer", |s| s.matches("still here").count() >= 2);
    t.send("\x04");
    t.until("the prompt", |s| s.ends_with("\n>"));
}

#[test]
fn configuration_in_several_files() {
    let module = "use std::env;
        /// Show the pods
        pub fn pods(name: Option<str>) { print(\"pods {name.unwrap_or(\"all\")}\"); }
        pub(crate) fn set() { env::set_var(\"K8S\", \"on\"); }";
    let main = "pub mod k8s; fn main() { k8s::set(); }";
    let t = Terminal::with_modules("modules", main, &[("k8s.rsh", module)]);
    t.send("\x15\x0ck8s \t");
    t.until("its command", |screen| screen.ends_with("\n> k8s pods"));
    assert_eq!(t.run("env::var(\"K8S\").unwrap()"), "on");
    assert_eq!(t.run("k8s pods web"), "pods web");
    assert_eq!(t.run("k8s::pods(None)"), "pods all");
    assert_eq!(t.run("k8s"), "  k8s pods [name]  Show the pods");
    assert!(t.run("k8s pod").contains("did you mean `pods`?"));
}

#[test]
fn completes_scripts() {
    let t = Terminal::new("scripts");
    let script = "#!/usr/bin/env rsh-run
enum Size { Small, Large }
/// Make it smaller
pub fn shrink(file: path, size: Option<Size>, force: bool) { print(\"{file} {size.is_some()} {force}\"); }
pub fn to_gif() {}";
    t.program("vidconv", "");
    t.program("rsh-run", "");
    fs::write(t.dir.join("bin/vidconv"), script).expect("a script");
    fs::write(
        t.dir.join("home/one.rsh"),
        "/// Read text\nfn main(lang: str, notes: path) { print(lang + notes.to_str()); }",
    )
    .expect("a script");
    t.send("\x0cvidconv \t");
    t.until("the commands", |s| {
        s.contains("shrink") && s.contains("Make it smaller")
    });
    // What is typed before Tab has answered makes it give up.
    for (keys, line) in [
        ("sh\t", "> vidconv shrink"),
        ("notes.txt --s\t", "> vidconv shrink notes.txt --size"),
        ("l\t", "> vidconv shrink notes.txt --size large"),
        ("--fo\t", "> vidconv shrink notes.txt --size large --force"),
        ("\x15\x0crsh-run on\t", "> rsh-run one.rsh"),
        ("--l\t", "> rsh-run one.rsh --lang"),
    ] {
        t.send(keys);
        t.wait(line);
    }
}

/// They need no first line for the system, and no permission to run.
#[test]
fn runs_scripts_by_name() {
    let t = Terminal::new("by-name");
    let script = "use std::env;
/// Greet somebody
pub fn hello(name: str) { print(\"hello {name}\"); }
pub fn away() -> Result<()> { env::set_current_dir(\"/\")?; Err(\"far\") }";
    t.program("other", "");
    fs::write(t.dir.join("bin/greet.rsh"), script).expect("a script");
    t.send("\x0cgree\t");
    t.wait("> greet");
    t.send(" \t");
    t.until("the commands", |s| s.contains("Greet somebody"));
    assert_eq!(t.run("greet hello you"), "hello you");
    assert_eq!(t.run("../bin/greet.rsh hello you"), "hello you");
    assert!(t.run("greet hello").contains("usage: greet hello <name>"));
    assert!(t.run("greet away").contains("far"));
    assert_eq!(t.run("shell::status()"), "1");
    assert!(t.run("pwd").ends_with("home"));
    assert!(t.run("which greet").ends_with("bin/greet.rsh"));
    // A program with this name comes first.
    t.program("greet", "echo program");
    assert_eq!(t.run("greet hello you"), "program");
}

#[test]
fn asks_questions() {
    let t = Terminal::new("ask");
    t.send("\x0cprint(\"<{io::input(\"Name:\").unwrap()}>\")\r");
    t.until("the question", |s| s.ends_with("\nName:"));
    t.send("xb\x1b[D\x7fa\r");
    t.until("the answer", |s| s.contains("\nName: ab\n<ab>\n"));
    t.send("\x0cio::confirm(\"Go?\").unwrap()\r");
    t.until("the question", |s| s.ends_with("\nGo? [y/n]"));
    t.send("what\r");
    t.until("it again", |s| s.ends_with("what\nGo? [y/n]"));
    t.send("y\r");
    t.until("the answer", |s| s.contains("y\ntrue\n"));

    t.send("\x0cio::choose(\"Project\", [\"api\", \"web\", \"docs\"]).unwrap().unwrap()\r");
    t.until("the finder", |s| {
        s.contains(" Project ") && s.contains("docs")
    });
    t.send("we\r");
    t.until("the choice", |s| s.ends_with("\nweb\n\n~\n>"));

    // Ctrl+C stops all of it.
    t.send("\x0cfor i in 0..3 { print(io::input(\"More?\").is_err()); }\r");
    t.until("the question", |s| s.ends_with("\nMore?"));
    t.send("\x03");
    t.until("the prompt", |s| s.ends_with("\nMore? ^C\n\n~\n>"));

    // Without the shell's editor, as when a script runs on its own.
    let text = "use std::io;
        pub fn pick() -> Result<()> {
            print(\"got {io::choose(\"Which?\", [\"one\", \"two\"])?.unwrap_or(\"none\")}\");
            Ok(())
        }";
    fs::write(t.dir.join("home/run.rsh"), text).expect("a file");
    t.send("\x0crun pick | cat\r");
    t.until("the list", |s| {
        s.ends_with("   1  one\n   2  two\nWhich? [1-2]")
    });
    t.send("x\r");
    t.until("it again", |s| {
        s.ends_with("`x` is not one of them\nWhich? [1-2]")
    });
    t.send("tw\r");
    t.until("the choice", |s| s.contains("\ngot two\n"));
}

#[test]
fn spaces_prompts_and_shows_times() {
    let t = Terminal::new("times");
    // Nothing is above the first prompt, and the time is at the right.
    let first = t.until("the time", |_| t.all().lines().next().is_some_and(is_time));
    assert_eq!(first, "~\n>");
    let all = t.all();
    let row = all.lines().next().expect("a row");
    assert_eq!((row.len(), row.starts_with("~  ")), (79, true), "{row}");
    assert!(!row.contains("took"));

    t.send("sleep 1.1\r");
    t.until("the prompt", |s| s.ends_with("> sleep 1.1\n\n~\n>"));
    let all = t.all();
    let row = all.lines().nth(3).expect("a row");
    let took = row.trim_start_matches(['~', ' ']);
    assert!(took.starts_with("took 1."), "{row}");
    // Also after an empty line, but not on an empty screen.
    t.send("\r");
    t.until("the prompt", |s| s.ends_with("\n\n~\n> \n\n~\n>"));
    t.send("\x0c");
    t.until("an empty screen", |s| s == "~\n>");
    t.send("ls; clear\r");
    t.until("an empty screen", |s| s == "~\n>");
    t.send("clear; ls\r");
    t.until("the files", |s| s.ends_with("projects\n\n~\n>"));

    t.send("\x0cshell::set_footer(|p| p.add(\"-- {shell::status()}\"));\r");
    t.until("the footer", |s| s.ends_with(";\n-- 0\n~\n>"));
}

#[test]
fn draws_the_prompt_with_a_function() {
    // The configuration knows the shell too, and runs its `main`.
    let main = "fn main() { env::set_var(\"START\", shell::path()); }";
    let t = Terminal::with_config("prompt", main);
    assert_eq!(t.run("env::var(\"START\").unwrap()"), "~");
    let set = |body: &str| {
        t.send(&format!(
            "\x05\x15\x0cshell::set_prompt(|p| {{ {body} }});\r"
        ))
    };
    set("p.add(shell::path()); p.add(\"{shell::status()}$\");");
    t.until("one row", |s| s.ends_with("\n~ 0$"));
    t.send("\x0cfalse\r");
    t.until("the status", |s| s == "~ 0$ false\n\n~ 1$");
    t.send("abc\x1b[D\x1b[DX");
    t.until("the text", |s| s.ends_with("~ 1$ aXbc"));

    // A slow part comes later, and what is typed stays where it is.
    set(
        "p.add(\"a\"); p.slow(|| { time::sleep(0.4); \"late\" }); p.add(\"b\"); p.new_line(); p.add(\"$\");",
    );
    t.until("the rest", |s| s.ends_with("\na b\n$"));
    t.send("typed");
    t.until("the slow part", |s| s.ends_with("\na late b\n$ typed"));

    // All of it can be late, and has its place.
    set("time::sleep(0.4); p.add(\"slow\"); p.new_line(); p.add(\"$\");");
    t.until("something to type on", |s| s.ends_with(";\n\n\n>"));
    t.send("typed");
    t.until("the late row", |s| s.ends_with("\nslow\n> typed"));

    // One that never ends is no reason to wait.
    set("p.add(\"up\"); while true {} p.new_line();");
    t.until("a plain prompt", |s| s.ends_with("\nup\n>"));

    set("p.add(\"{1 / shell::status()}\");");
    t.until("the usual prompt", |s| {
        s.contains("error: in the prompt: cannot divide by zero") && s.ends_with("\n~\n>")
    });
}

#[test]
fn ctrl_c_stops_programs_and_loops() {
    let t = Terminal::new("stop");
    for line in ["sleep 3", "loop {}", "cat"] {
        t.send("\x15\x0c");
        t.send(line);
        t.send("\r");
        std::thread::sleep(Duration::from_millis(150));
        t.send("\x03");
        t.until("the prompt", |s| {
            s.ends_with("\n>") && s.lines().count() > 2
        });
    }
    assert_eq!(t.run("echo alive"), "alive");
}

#[test]
fn finds() {
    let t = Terminal::new("find");
    // A file, then a directory.
    assert_eq!(t.run("cat \x14notes\r"), "one\ntwo\nthree");
    t.send("\x15\x0c\x1bcbeta\r");
    t.until("the directory", |s| s == "~/projects/beta\n>");
    t.run("cd");
    // Escape changes nothing.
    t.send("\x15\x0ctac \x14");
    t.wait("notes.txt");
    t.send("\x1b");
    t.until("only the line", |s| s == "~\n> tac");
}

#[test]
fn picks_in_pipes() {
    let t = Terminal::new("pick");
    for line in [
        "printf 'red\\ngreen\\nblue\\n' | pick",
        "printf 'red\\ngreen\\nblue\\n' | pick | cat",
    ] {
        t.send("\x15\x0c");
        t.until("empty screen", |s| s == "~\n>");
        t.send(line);
        t.send("\r");
        t.wait("3/3");
        t.send("gre");
        t.wait("1/3");
        t.send("\r");
        t.until("the choice", |s| s.ends_with("\ngreen\n\n~\n>"));
    }
}

#[test]
fn edits_in_an_editor() {
    let t = Terminal::new("editor");
    t.send("\x15\x0cecho a draft\x1be");
    t.wait("> echo a final");
    t.send("; echo b\r");
    t.until("its output", |s| {
        s.ends_with("; echo b\na final\nb\n\n~\n>")
    });
    let left = fs::read_dir(t.dir.join("data"))
        .expect("directory")
        .flatten();
    let left: Vec<_> = left.map(|entry| entry.file_name()).collect();
    assert!(
        !left
            .iter()
            .any(|name| name.to_string_lossy().starts_with("line")),
        "{left:?}"
    );
}

#[test]
fn shows_the_branch() {
    let t = Terminal::new("branch");
    fs::create_dir(t.dir.join("home/projects/.git")).expect("directory");
    fs::write(
        t.dir.join("home/projects/.git/HEAD"),
        "ref: refs/heads/topic\n",
    )
    .expect("file");
    t.send("\x0ccd projects/alpha\r");
    t.until("the branch", |s| s.ends_with("~/projects/alpha topic\n>"));
}
