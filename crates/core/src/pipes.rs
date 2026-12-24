//! Pipes between programs, and how all of them end.
//!
//! In `yes | head`, `yes` is cut short when `head` has seen enough, which is
//! not a failure. On Unix a signal says so. On Windows `yes` fails to write
//! and ends with a status of its own, as it does for any other reason.
//!
//! So this keeps another end of the pipe, and the program does not notice that
//! the one after it is gone. Then it is still running, or it failed by itself.
//! If it still writes, nobody wants that, and only now it is cut short.

use std::io::{PipeReader, PipeWriter, Read};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::commands::{Failed, SIGNALS};
use crate::exit::Exit;

/// The output of a program, for the next one.
pub struct Pipe {
    pub writer: PipeWriter,
    pub reader: PipeReader,
    /// For the [`Worker`] that writes.
    pub kept: Option<PipeReader>,
}

impl Pipe {
    pub fn new() -> Result<Self, Failed> {
        Self::open(!SIGNALS).map_err(|e| (format!("cannot make a pipe: {e}"), 1))
    }

    fn open(keep: bool) -> std::io::Result<Self> {
        let (reader, writer) = std::io::pipe()?;
        let kept = keep.then(|| reader.try_clone()).transpose()?;
        Ok(Self {
            writer,
            reader,
            kept,
        })
    }
}

/// A part of a pipe that is running.
pub enum Worker<'a> {
    /// A program with its name, and another end of the pipe that it writes to.
    Program(&'a str, Child, Option<PipeReader>),
    /// Something that the shell does itself.
    Thread(JoinHandle<Result<(), Failed>>),
}

/// Waits for all of them. Returns the last program that failed.
pub fn wait(mut workers: Vec<Worker>) -> Result<Option<Exit>, Failed> {
    let mut failed = None;
    let mut result = Ok(());
    let mut last = true;
    // Whether the program was still writing when the one after it had ended.
    let mut cut = Arc::new(AtomicBool::new(false));
    while let Some(worker) = workers.pop() {
        match worker {
            Worker::Program(name, mut child, _) => match child.wait() {
                Ok(status) => {
                    let exit = Exit::of(name, status);
                    let is_cut = |exit: &Exit| exit.by_pipe() || cut.load(Ordering::SeqCst);
                    failed = failed.or(exit.filter(|exit| last || !is_cut(exit)));
                }
                Err(e) => result = Err((format!("cannot wait for `{name}`: {e}"), 1)),
            },
            Worker::Thread(thread) => {
                let stopped = Err(("a command stopped unexpectedly".to_owned(), 1));
                result = thread.join().unwrap_or(stopped).and(result);
            }
        }
        last = false;
        cut = Arc::default();
        if let Some(Worker::Program(_, child, kept)) = workers.last_mut()
            && let Some(kept) = kept.take()
            && matches!(child.try_wait(), Ok(None))
        {
            listen(kept, Arc::clone(&cut));
        }
    }
    match failed {
        // It has said more about it.
        Some(exit) => Ok(Some(exit)),
        None => result.map(|()| None),
    }
}

/// Notes whether the program goes on writing, and only then closes the pipe.
/// In a thread, as a server that the program has started may hold it.
fn listen(mut pipe: PipeReader, cut: Arc<AtomicBool>) {
    let listen = move || {
        let mut bytes = vec![0; 1 << 16];
        let mut more = || pipe.read(&mut bytes).is_ok_and(|count| count > 0);
        // First what was left in the pipe, which says nothing about later.
        cut.store(more() && more(), Ordering::SeqCst);
        drop(pipe);
    };
    // Without a thread, the pipe is closed at once.
    let _ = std::thread::Builder::new().spawn(listen);
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "these tests start themselves as programs"
)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, exit};
    use std::time::Duration;

    const ROLE: &str = "RSH_TEST_ROLE";

    /// Not a test, but the programs of the others.
    #[test]
    fn program() {
        let (mut input, mut output) = (std::io::stdin(), std::io::stdout());
        let role = std::env::var(ROLE).unwrap_or_default();
        let pause = || std::thread::sleep(Duration::from_millis(100));
        match role.as_str() {
            "writes" => {
                while output.write_all(&[b'x'; 1000]).is_ok() {}
                exit(3);
            }
            "fails" => exit(4),
            "fails late" => {
                pause();
                exit(5);
            }
            "reads one" => {
                let _ = input.read(&mut [0]);
                exit(0);
            }
            "reads all" => {
                let _ = std::io::copy(&mut input, &mut std::io::sink());
                pause();
                exit(0);
            }
            "ends" => exit(0),
            _ => {}
        }
    }

    /// The status of these programs in a pipe, by what each does.
    fn run(roles: &[&'static str]) -> Option<i32> {
        let mut input = None;
        let mut workers = Vec::new();
        for (i, role) in roles.iter().enumerate() {
            let mut command = Command::new(std::env::current_exe().expect("this program"));
            command.args(["--exact", "--nocapture", "pipes::tests::program"]);
            command.env(ROLE, role).stdin(std::process::Stdio::null());
            if let Some(input) = input.take() {
                command.stdin(input);
            }
            let mut kept = None;
            if i + 1 < roles.len() {
                // As on Windows, also where a signal would tell.
                let pipe = Pipe::open(true).expect("a pipe");
                command.stdout(pipe.writer);
                (input, kept) = (Some(pipe.reader), pipe.kept);
            }
            workers.push(Worker::Program(role, command.spawn().expect("it"), kept));
        }
        let exit = wait(workers).expect("they end");
        exit.map(|exit| exit.status())
    }

    #[test]
    fn knows_who_was_cut_short() {
        for (roles, status) in [
            (["writes", "reads one"], None),
            (["writes", "ends"], None),
            (["fails", "reads all"], Some(4)),
            (["fails late", "reads all"], Some(5)),
            (["fails late", "ends"], Some(5)),
            (["fails", "fails late"], Some(5)),
            (["writes", "fails"], Some(4)),
        ] {
            assert_eq!(run(&roles), status, "{roles:?}");
        }
        assert_eq!(run(&["writes", "reads one", "reads all"]), None);
        assert_eq!(run(&["writes", "writes", "ends"]), None);
        assert_eq!(run(&["fails", "reads one", "ends"]), Some(4));
    }
}
