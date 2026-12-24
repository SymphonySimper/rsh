//! How programs end.

use std::process::ExitStatus;

use crate::commands::signal;

/// The end of a program that failed. One that did not has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub program: String,
    pub end: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Code(i32),
    Signal(i32),
}

impl Exit {
    pub fn of(program: &str, status: ExitStatus) -> Option<Self> {
        let end = match (status.code(), signal(status)) {
            _ if status.success() => return None,
            (_, Some(signal)) => End::Signal(signal),
            (code, None) => End::Code(code.unwrap_or(1)),
        };
        let program = program.to_owned();
        Some(Self { program, end })
    }

    /// `yes | head` stops `yes` early, which is not a failure.
    pub fn by_pipe(&self) -> bool {
        const SIGPIPE: i32 = 13;
        self.end == End::Signal(SIGPIPE)
    }

    /// What the program says itself. Nothing if it was stopped.
    pub fn code(&self) -> Option<i32> {
        match self.end {
            End::Code(code) => Some(code),
            End::Signal(_) => None,
        }
    }

    /// The exit status that shells give it.
    pub fn status(&self) -> i32 {
        match self.end {
            End::Code(code) => code,
            End::Signal(signal) => 128 + signal,
        }
    }

    /// Whether Ctrl+C stopped it.
    pub fn interrupted(&self) -> bool {
        self.status() == 130
    }

    pub fn message(&self) -> String {
        let name = &self.program;
        match self.end {
            End::Code(code) => format!("`{name}` failed with status {code}"),
            End::Signal(signal) => format!("`{name}` was stopped by signal {signal}"),
        }
    }
}

/// As Rust shows it.
pub fn show(exit: Option<&Exit>) -> String {
    match exit.map(|exit| exit.end) {
        None => "exit status: 0".to_owned(),
        Some(End::Code(code)) => format!("exit status: {code}"),
        Some(End::Signal(signal)) => format!("signal: {signal}"),
    }
}
