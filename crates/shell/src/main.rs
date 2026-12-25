//! The interactive shell.

mod ask;
mod clock;
mod commands;
mod complete;
mod dirs;
mod editor;
mod files;
mod finder;
mod foreground;
mod git;
mod highlight;
mod hints;
mod history;
mod items;
mod later;
mod line;
mod man;
mod programs;
mod project;
mod prompt;
mod search;
mod select;
mod state;
mod store;
mod tasks;
mod terminal;

use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use rsh_core::{
    Diag, Failed, Link, NOT_VALID, Outcome, Rejected, Session, Sources, duration, facts, next_words,
};

use commands::{COMMANDS, FILES};
use complete::{Completer, Completions};
use editor::Read;
use highlight::{Change, Known};
use history::History;
use prompt::Prompt;
use state::State;

const USAGE: &str = "\
Usage: rsh [--version]

The interactive shell. To run a script, use `rsh-run <script>`.
";

struct Shell {
    session: Session,
    state: State,
    completer: Completer,
    status: i32,
    /// How long the last line took.
    duration: Duration,
    /// Whether there is something above the next prompt.
    follows: bool,
    /// The functions that are commands, once something has asked.
    own: OnceCell<Vec<String>>,
    /// How many rows the last prompt had above the text, without a footer and
    /// with one.
    rows: [usize; 2],
}

#[expect(clippy::disallowed_methods, reason = "the end of the shell")]
fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version" | "-V") => {
            println!("rsh {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(tasks::FLAG) => return run_task(),
        Some(project::FLAG) => return run_project(),
        Some(_) => {
            eprint!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    match run() {
        // Skip freeing everything one by one: the system does it at once.
        Ok(status) => std::process::exit(status),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Runs a command of a project, for a shell that needs its output elsewhere.
#[expect(clippy::disallowed_methods, reason = "the end of this process")]
fn run_project() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let status = match project::run(&args, &BTreeMap::new(), None) {
        Ok(()) => 0,
        Err((message, status)) => {
            if !message.is_empty() {
                eprintln!("error: {message}");
            }
            status
        }
    };
    std::process::exit(status)
}

/// Runs a line in the background, for a shell that has sent it.
#[expect(
    clippy::disallowed_methods,
    reason = "another process, which only runs the line it reads"
)]
fn run_task() -> ExitCode {
    // Reading the keyboard then fails, where it would otherwise pause.
    #[cfg(unix)]
    let _ = foreground::protect_shell();
    let mut text = String::new();
    let read = io::Read::read_to_string(&mut io::stdin(), &mut text);
    let Some((source, line)) = read.ok().and_then(|_| tasks::unpack(&text)) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut shell = Shell::new(State::new(dirs::data_dir(), Arc::default()));
    shell.state.attended = false;
    shell.run_code(source, "input");
    if shell.status == 0 {
        shell.run_commands(line, &[]);
    }
    std::process::exit(shell.state.exit.unwrap_or(shell.status))
}

#[expect(
    clippy::disallowed_methods,
    reason = "only asks whether it is a terminal"
)]
fn run() -> io::Result<i32> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "this is the interactive shell, which needs a terminal: use `rsh-run` for scripts",
        ));
    }
    // Older Windows consoles print escape codes as text until told not to.
    #[cfg(windows)]
    if !crossterm::ansi_support::supports_ansi() {
        return Err(io::Error::other(
            "this terminal is too old: it needs Windows 10 or later",
        ));
    }
    // Before any thread starts, as threads copy this.
    #[cfg(unix)]
    foreground::protect_shell()?;
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupt);
    let handler = move || {
        flag.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        foreground::pass_on_interrupt();
    };
    ctrlc::set_handler(handler).map_err(io::Error::other)?;

    let data = dirs::data_dir();
    let mut history = History::open(&data);
    let mut shell = Shell::new(State::new(data, interrupt));
    shell.use_usual_prompt();
    shell.load_config();
    // What the next line starts with.
    let mut line = String::new();
    loop {
        if let Some(status) = shell.state.exit {
            shell.state.later.finish();
            return Ok(status);
        }
        fresh_row("\x1b[90m¬\x1b[0m")?;
        shell.show_news();
        terminal::is_waiting();
        let mut prompt = shell.prompt();
        let start = std::mem::take(&mut line);
        let read = editor::read(&mut prompt, &mut history, &mut shell, start)?;
        prompt.stop();
        (shell.follows, shell.duration) = (true, Duration::ZERO);
        match read {
            Read::End => shell.run_line("exit", &[]),
            Read::Cancelled => shell.status = 130,
            Read::Go(dir, rest) => {
                shell.run_line(&format!("cd {}", line::escape(&dir, None)), &[]);
                // The next prompt takes the place of this one.
                shell.follows = prompt.follows() || shell.status != 0;
                line = rest;
            }
            Read::Line(line) if line.trim().is_empty() => {}
            Read::Line(line) => {
                history.add(&line, &shell.state.later);
                shell.run_line(&line, history.entries());
            }
        }
    }
}

/// Starts a new row if the last program did not, and shows that with a mark,
/// which takes one column.
fn fresh_row(mark: &str) -> io::Result<()> {
    if cfg!(windows) {
        // Asking is cheap there, and consoles differ in how they wrap.
        if crossterm::cursor::position()?.0 > 0 {
            println!("{mark}");
        }
        return Ok(());
    }
    let width = crossterm::terminal::size().map_or(80, |(cols, _)| usize::from(cols));
    // The spaces only reach the next row if the cursor was not at the start.
    let spaces = " ".repeat(width.saturating_sub(1));
    let mut out = io::stdout();
    write!(out, "{mark}{spaces}\r\x1b[K")?;
    out.flush()
}

fn config_file() -> Option<PathBuf> {
    Some(facts::config_dir()?.join("rsh").join("config.rsh"))
}

impl Shell {
    fn new(state: State) -> Self {
        let mut session = Session::default();
        session.shell = Some(prompt::facts(0, Duration::ZERO));
        Self {
            session,
            state,
            completer: Completer::default(),
            status: 0,
            duration: Duration::ZERO,
            follows: false,
            own: OnceCell::new(),
            // As in the usual one.
            rows: [1, 2],
        }
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "nothing can run before the configuration"
    )]
    fn load_config(&mut self) {
        let Some(file) = config_file() else { return };
        // Having none is normal.
        if let Ok(text) = std::fs::read_to_string(&file) {
            self.run_config(&text, &file.display().to_string());
        }
    }

    /// `used` are earlier lines, for hints.
    fn run_line(&mut self, line: &str, used: &[String]) {
        self.state.interrupt.store(false, Ordering::Relaxed);
        self.state.missing.take();
        self.own.take();
        self.state.cleared = false;
        let start = Instant::now();
        self.session.shell = Some(prompt::facts(self.status, self.duration));
        if let Some(line) = line::in_background(line) {
            self.status = self.start_task(line);
            return;
        }
        terminal::is_running(line);
        let before = std::env::current_dir().ok();
        if line::is_code(line, |name| self.session.is_variable(name)) {
            self.run_code(line, "input");
        } else {
            self.run_commands(line, used);
        }
        self.duration = start.elapsed();
        self.follows = !self.state.cleared;
        self.state.moved(before);
        if line.trim_start().starts_with("learn") {
            self.completer.forget();
        }
    }

    /// Says what has happened elsewhere since the last prompt.
    fn show_news(&mut self) {
        let problem = self.state.later.problem();
        let problem = problem.map(|problem| format!("error: {problem}"));
        let failed = self.session.failed_tasks().into_iter();
        let failed = failed.map(|message| format!("error: in a task: {message}"));
        for message in problem.into_iter().chain(failed) {
            eprintln!("{message}");
            self.follows = true;
        }
        for message in self.state.tasks.news() {
            println!("{message}");
            self.follows = true;
        }
    }

    fn use_usual_prompt(&mut self) {
        self.run_config(prompt::USUAL, "the usual prompt");
    }

    /// Starts the next prompt. Falls back to the usual one if that of the user
    /// fails.
    fn prompt(&mut self) -> Prompt {
        self.session.shell = Some(prompt::facts(self.status, self.duration));
        let paint = |shell: &mut Self| {
            let follows = shell.follows;
            let canvas = shell.session.paint(follows).unwrap_or_default();
            let rows = &mut shell.rows[usize::from(follows)];
            let prompt = Prompt::new(canvas, *rows, follows);
            *rows = prompt.above();
            prompt
        };
        let prompt = paint(self);
        let Some(message) = prompt.failure() else {
            return prompt;
        };
        eprintln!("error: in the prompt: {message}");
        let status = self.status;
        self.use_usual_prompt();
        self.status = status;
        paint(self)
    }

    /// Runs a line in the background. What can be wrong with it is said now.
    fn start_task(&mut self, line: &str) -> i32 {
        if line::is_code(line, |name| self.session.is_variable(name)) {
            eprintln!("error: `&` is for commands: run code with `task::spawn(|| ...)`");
            return NOT_VALID;
        }
        if let Err(rejected) = self.session.check(line) {
            return reject(&rejected, &Sources::single("input", line));
        }
        let source = match self.session.source(line) {
            Ok(source) => self.state.disabling() + &source,
            Err(name) => {
                eprintln!(
                    "error: `{name}` cannot be used in the background, only text, numbers and lists"
                );
                return NOT_VALID;
            }
        };
        let started = std::env::current_dir().and_then(|dir| {
            let env = self.session.env();
            self.state.tasks.start(line, &source, dir, env)
        });
        match started {
            Ok(id) => {
                println!("[{id}] {line}");
                0
            }
            Err(e) => {
                eprintln!("error: cannot start it: {}", rsh_core::reason(&e));
                1
            }
        }
    }

    fn run_code(&mut self, code: &str, file: &str) {
        let out = Box::new(io::stdout());
        let interrupt = Arc::clone(&self.state.interrupt);
        let result = self.session.code(code, out, &mut self.state, &interrupt);
        self.report(result, &Sources::single(file, code));
    }

    fn run_config(&mut self, text: &str, file: &str) {
        let sources = match Sources::read(file, text) {
            Ok(sources) => sources,
            Err(message) => {
                eprint!("{message}");
                self.status = NOT_VALID;
                return;
            }
        };
        let out = Box::new(io::stdout());
        let interrupt = Arc::clone(&self.state.interrupt);
        let result = self
            .session
            .config(sources.text(), out, &mut self.state, &interrupt);
        self.report(result, &sources);
    }

    fn report(&mut self, result: Result<Outcome, Rejected>, sources: &Sources) {
        self.status = match result {
            Ok(outcome) => self.finish(outcome, |diag| sources.render(diag)),
            Err(rejected) => reject(&rejected, sources),
        };
    }

    fn run_commands(&mut self, line: &str, used: &[String]) {
        let commands = match Session::split(line) {
            Ok(commands) => commands,
            Err(rejected) => {
                self.status = reject(&rejected, &Sources::single("input", line));
                return;
            }
        };
        for (link, start) in commands {
            let wanted = match link {
                Link::Always => true,
                Link::IfDone => self.status == 0,
                Link::IfFailed => self.status != 0,
            };
            if !wanted {
                continue;
            }
            let command = line::timed(line, start).filter(|_| self.has_own("time"));
            let begin = Instant::now();
            let out = Box::new(io::stdout());
            let interrupt = Arc::clone(&self.state.interrupt);
            let start = command.unwrap_or(start);
            let result = self
                .session
                .command(line, start, out, &mut self.state, &interrupt);
            self.status = match result {
                // The line is right above, so the message is enough.
                Ok((outcome, _)) => self.finish(outcome, |diag| format!("error: {}", diag.message)),
                Err(rejected) => reject(&rejected, &Sources::single("input", line)),
            };
            self.hint(used);
            if command.is_some() {
                eprintln!("took {}", duration::show(begin.elapsed()));
            }
            if self.state.interrupted() || self.state.exit.is_some() {
                break;
            }
        }
    }

    /// Says what the user may have meant by a command that does not exist.
    fn hint(&self, used: &[String]) {
        let Some((name, args)) = self.state.missing.take() else {
            return;
        };
        if let Some(hint) = hints::hint(&name, &args, used, self.own(), &self.state.programs) {
            eprintln!("  = help: {hint}");
        }
    }

    /// Whether this is still the command of the shell.
    fn has_own(&self, name: &str) -> bool {
        let is_it = |other: &String| other == name;
        !self.state.disabled.iter().any(is_it) && !self.own().iter().any(is_it)
    }

    fn own(&self) -> &[String] {
        self.own.get_or_init(|| {
            let commands = self.session.commands();
            let own = next_words(&commands, &[]).into_iter();
            own.map(|(name, _)| name.to_owned()).collect()
        })
    }

    /// Whether there is a command with this name, as far as is known.
    fn knows(&self, name: &str, external: bool) -> Known {
        let known = self.state.programs.knows(name);
        if external || known == Known::Yes {
            return known;
        }
        let shell = COMMANDS.iter().chain(&FILES).map(|(own, ..)| *own);
        let shell = shell.filter(|own| !self.state.disabled.iter().any(|off| off == own));
        let all = shell.chain(self.own().iter().map(String::as_str));
        let starts = all.filter(|own| own.starts_with(name));
        match starts.map(str::len).min() {
            Some(len) if len == name.len() => Known::Yes,
            Some(_) => Known::Start,
            None => known,
        }
    }

    /// Reports how something ended, and returns its status.
    fn finish(&mut self, outcome: Outcome, show: impl Fn(&Diag) -> String) -> i32 {
        match outcome {
            Outcome::Done => 0,
            Outcome::Exit(status) => {
                if self.state.interrupted() {
                    // Leaves the `^C`, unless a question has done so.
                    let _ = fresh_row(" ");
                } else {
                    self.state.exit = Some(status);
                }
                status
            }
            Outcome::Failed(diag, status) => {
                if !diag.message.is_empty() {
                    eprintln!("{}", show(&diag).trim_end());
                }
                status
            }
        }
    }
}

fn reject(rejected: &Rejected, sources: &Sources) -> i32 {
    for diag in &rejected.diags {
        eprint!("{}", sources.render(diag));
    }
    NOT_VALID
}

/// Opens the line in the user's editor, and returns what they made of it.
#[expect(clippy::disallowed_methods, reason = "the user opened their editor")]
fn edit_line(line: &str, dir: &Path, env: &BTreeMap<String, String>) -> Result<String, Failed> {
    let set = |name: &str| {
        let value = env.get(name).cloned().or_else(|| std::env::var(name).ok());
        value.filter(|value| !value.trim().is_empty())
    };
    let usual = if cfg!(windows) { "notepad" } else { "vi" };
    let editor = set("VISUAL").or_else(|| set("EDITOR"));
    let editor = editor.unwrap_or_else(|| usual.to_owned());
    // It can have options, as in `code --wait`.
    let mut words = editor.split_whitespace();
    let program = words.next().unwrap_or(usual);
    let path = env.get("PATH").map(String::as_str);
    let program = rsh_core::find_program(program, path)
        .ok_or_else(|| (format!("program `{program}` not found: set `EDITOR`"), 127))?;

    // Next to the history, where only the user can read it.
    let file = dir.join(format!("line-{}.rsh", std::process::id()));
    let failed = |what: &str, e: &io::Error| files::fail(what, &file, e);
    std::fs::create_dir_all(dir).map_err(|e| failed("create", &e))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&file)
        .and_then(|mut f| f.write_all(line.as_bytes()));
    written.map_err(|e| failed("write", &e))?;

    let status = std::process::Command::new(&program)
        .args(words)
        .arg(&file)
        .envs(env)
        .status();
    let text = std::fs::read_to_string(&file);
    let _ = std::fs::remove_file(&file);
    let status = status.map_err(|e| files::fail("run", &program, &e))?;
    if !status.success() {
        // As with `:cq` in Vim, which means to change nothing.
        return Ok(line.to_owned());
    }
    let text = text.map_err(|e| failed("read", &e))?;
    Ok(text.trim_end().replace("\r\n", "\n"))
}

impl editor::Helper for Shell {
    fn complete(&mut self, line: &str) -> Receiver<Completions> {
        self.completer.complete(line, &self.session, &self.state)
    }

    fn typed(&mut self, line: &str) {
        if !line::is_code(line, |name| self.session.is_variable(name)) {
            self.completer
                .prepare(line, &self.state, self.session.env());
        }
    }

    fn colours(&self, line: &str, ended: bool) -> Vec<Change> {
        if !facts::wants_colour() {
            return Vec::new();
        }
        if line::is_code(line, |name| self.session.is_variable(name)) {
            return highlight::code(line);
        }
        highlight::commands(line, ended, |name, external| self.knows(name, external))
    }

    fn edit(&mut self, line: &str) -> Result<String, String> {
        edit_line(line, &self.state.data, self.session.env()).map_err(|(message, _)| message)
    }

    fn is_incomplete(&self, line: &str) -> bool {
        if line::is_code(line, |name| self.session.is_variable(name)) {
            Session::is_incomplete(line)
        } else {
            let line = line::in_background(line).unwrap_or(line);
            Session::split(line).is_err_and(|rejected| rejected.incomplete)
        }
    }
}
