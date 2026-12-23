//! The interactive shell.

mod complete;
mod dirs;
mod editor;
mod files;
mod history;
mod line;
mod man;
mod search;
mod state;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rsh_core::{Diag, Link, Outcome, Rejected, Session};
use unicode_width::UnicodeWidthStr;

use complete::{Completer, Completions};
use editor::{Prompt, Read};
use history::History;
use state::State;

const USAGE: &str = "\
Usage: rsh [--version]

The interactive shell. To run a script, use `rsh-run <script>`.
";

/// The status of a line that did not pass its checks.
const NOT_VALID: i32 = 2;

struct Shell {
    session: Session,
    state: State,
    completer: Completer,
    status: i32,
}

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
    rsh_jobs::native::protect_shell()?;
    let interrupt = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&interrupt);
    ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed)).map_err(io::Error::other)?;

    let data = dirs::data_dir();
    let mut history = History::load(&data);
    let mut shell = Shell {
        session: Session::default(),
        state: State::new(data, interrupt),
        completer: Completer::default(),
        status: 0,
    };
    shell.load_config();
    loop {
        shell.state.report_ended();
        if let Some(status) = shell.state.exit {
            return Ok(status);
        }
        fresh_row()?;
        shell.state.prepare();
        let prompt = shell.prompt();
        match editor::read(&prompt, &history, &mut shell)? {
            Read::End => {
                shell.run_line("exit");
            }
            Read::Cancelled => shell.status = 130,
            Read::Line(line) if line.trim().is_empty() => {}
            Read::Line(line) => {
                if let Err(e) = history.add(&line) {
                    eprintln!("error: cannot save history: {e}");
                }
                if line.trim_start().starts_with("history") {
                    shell.state.history = history.entries().join("\n") + "\n";
                }
                shell.run_line(&line);
                shell.state.history = String::new();
            }
        }
    }
}

/// Starts a new row if the last program did not, and shows that it did not.
fn fresh_row() -> io::Result<()> {
    if cfg!(windows) {
        // Asking is cheap there, and consoles differ in how they wrap.
        if crossterm::cursor::position()?.0 > 0 {
            println!("\x1b[90m¬\x1b[0m");
        }
        return Ok(());
    }
    let width = crossterm::terminal::size().map_or(80, |(cols, _)| usize::from(cols));
    // The spaces only reach the next row if the cursor was not at the start.
    let spaces = " ".repeat(width.saturating_sub(1));
    let mut out = io::stdout();
    write!(out, "\x1b[90m¬\x1b[0m{spaces}\r\x1b[K")?;
    out.flush()
}

fn config_file() -> Option<PathBuf> {
    let set = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        set("APPDATA")
    } else {
        set("XDG_CONFIG_HOME").or_else(|| Some(std::env::home_dir()?.join(".config")))
    };
    Some(base?.join("rsh").join("config.rsh"))
}

impl Shell {
    fn load_config(&mut self) {
        let Some(file) = config_file() else { return };
        // Having none is normal.
        if let Ok(text) = std::fs::read_to_string(&file) {
            self.run_code(&text, &file.display().to_string());
        }
    }

    fn prompt(&self) -> Prompt {
        let mut parts: Vec<(&str, String)> = Vec::new();
        let here = std::env::current_dir().unwrap_or_default();
        let home = std::env::home_dir().and_then(|home| {
            let rest = here.strip_prefix(home).ok()?.display().to_string();
            let slash = if rest.is_empty() {
                ""
            } else {
                std::path::MAIN_SEPARATOR_STR
            };
            Some(format!("~{slash}{rest}"))
        });
        parts.push(("36", home.unwrap_or_else(|| here.display().to_string())));
        if let Some(branch) = branch() {
            parts.push(("35", branch));
        }
        if self.state.job_count() > 0 {
            parts.push(("33", format!("[{}]", self.state.job_count())));
        }
        if self.status != 0 {
            parts.push(("31", self.status.to_string()));
        }
        let mut text = String::new();
        let mut width = 2;
        for (colour, part) in parts {
            let part = part.replace(char::is_control, "?");
            width += part.width() + 1;
            text += &format!("\x1b[{colour}m{part}\x1b[0m ");
        }
        text += "> ";
        // With a long path on a small screen, a short prompt is better.
        let screen = crossterm::terminal::size().map_or(80, |(cols, _)| usize::from(cols));
        if width > screen * 2 / 3 {
            return Prompt {
                text: "> ".to_owned(),
                width: 2,
            };
        }
        Prompt { text, width }
    }

    fn run_line(&mut self, line: &str) {
        self.state.interrupt.store(false, Ordering::Relaxed);
        let before = std::env::current_dir().ok();
        if line::is_code(line, |name| self.session.is_variable(name)) {
            self.run_code(line, "input");
        } else {
            self.run_commands(line);
        }
        self.state.moved(before);
        if line.trim_start().starts_with("learn") {
            self.completer.forget();
        }
    }

    fn run_code(&mut self, code: &str, file: &str) {
        let out = Box::new(io::stdout());
        let interrupt = Arc::clone(&self.state.interrupt);
        let result = self.session.code(code, out, &mut self.state, &interrupt);
        self.status = match result {
            Ok(outcome) => self.finish(outcome, |diag| diag.render(file, code)),
            Err(rejected) => reject(&rejected, file, code),
        };
    }

    fn run_commands(&mut self, line: &str) {
        let commands = match Session::split(line) {
            Ok(commands) => commands,
            Err(rejected) => {
                self.status = reject(&rejected, "input", line);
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
            let out = Box::new(io::stdout());
            let interrupt = Arc::clone(&self.state.interrupt);
            let result = self
                .session
                .command(line, start, out, &mut self.state, &interrupt);
            self.status = match result {
                // The line is right above, so the message is enough.
                Ok((outcome, _)) => self.finish(outcome, |diag| format!("error: {}", diag.message)),
                Err(rejected) => reject(&rejected, "input", line),
            };
            if self.state.interrupted() || self.state.exit.is_some() {
                break;
            }
        }
        let words = line::partial(line);
        if self.status == 127
            && words
                .words
                .iter()
                .chain([&words.word])
                .any(|word| word == "=")
        {
            eprintln!("  = help: to make a variable, use `let name = value;`");
        }
    }

    /// Reports how something ended, and returns its status.
    fn finish(&mut self, outcome: Outcome, show: impl Fn(&Diag) -> String) -> i32 {
        match outcome {
            Outcome::Done => 0,
            Outcome::Exit(status) => {
                if self.state.interrupted() {
                    println!();
                } else {
                    self.state.exit = Some(status);
                }
                status
            }
            Outcome::Failed(diag, status) => {
                if !std::mem::take(&mut self.state.quiet) && !diag.message.is_empty() {
                    eprintln!("{}", show(&diag).trim_end());
                }
                status
            }
        }
    }
}

fn reject(rejected: &Rejected, file: &str, text: &str) -> i32 {
    for diag in &rejected.diags {
        eprint!("{}", diag.render(file, text));
    }
    NOT_VALID
}

/// The current branch, or the start of the commit's name.
fn branch() -> Option<String> {
    let head = std::fs::read_to_string(complete::git_dir()?.join("HEAD")).ok()?;
    let head = head.trim();
    let name = head.strip_prefix("ref: refs/heads/").or(head.get(..8));
    name.map(str::to_owned)
}

impl editor::Helper for Shell {
    fn complete(&mut self, line: &str) -> Completions {
        self.completer.complete(line, &self.session, &self.state)
    }

    fn is_incomplete(&self, line: &str) -> bool {
        if line::is_code(line, |name| self.session.is_variable(name)) {
            Session::is_incomplete(line)
        } else {
            Session::split(line).is_err_and(|rejected| rejected.incomplete)
        }
    }
}
