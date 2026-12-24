//! Lines that end with `&`. Each runs out of the way, in a shell of its own.
//!
//! A shell of its own has its own directory, so `cd` at the prompt cannot
//! change where such a line works. It gets a copy of the variables that the
//! line uses. Its output is kept here instead of mixed into the screen.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Tells the program that it is such a shell.
pub const FLAG: &str = "--task";
/// How much output to keep of each: the end says how it went.
const OUTPUT: usize = 256 << 10;
/// How many to remember that have ended.
const KEPT: usize = 20;
/// How long to wait for output after the end. A server that a task leaves
/// running can hold on to it forever.
const DRAIN: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Progress {
    output: Vec<u8>,
    process: Option<u32>,
    /// The user asked to stop it.
    stop: bool,
    end: Option<(i32, Duration)>,
}

struct Task {
    id: usize,
    line: String,
    started: Instant,
    progress: Arc<Mutex<Progress>>,
    /// The user knows how it ended.
    reported: Cell<bool>,
}

#[derive(Default)]
pub struct Tasks {
    all: Vec<Task>,
    last: usize,
}

fn lock(progress: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tasks {
    /// Starts a line. `source` defines what it uses. Returns its number at
    /// once: even starting a program can take long.
    pub fn start(
        &mut self,
        line: &str,
        source: &str,
        dir: PathBuf,
        env: &BTreeMap<String, String>,
    ) -> io::Result<usize> {
        let progress = Arc::new(Mutex::new(Progress::default()));
        let started = Instant::now();
        let input = pack(source, line);
        let (shared, env) = (Arc::clone(&progress), env.clone());
        std::thread::Builder::new().spawn(move || {
            let status = run(&input, dir, &env, &shared).unwrap_or_else(|e| {
                let message = format!("error: cannot start it: {}\n", rsh_core::reason(&e));
                lock(&shared).output.extend(message.as_bytes());
                126
            });
            lock(&shared).end = Some((status, started.elapsed()));
        })?;
        self.last += 1;
        self.all.push(Task {
            id: self.last,
            line: line.to_owned(),
            started,
            progress,
            reported: Cell::new(false),
        });
        Ok(self.last)
    }

    /// What to say about those that have ended since the last time.
    pub fn news(&mut self) -> Vec<String> {
        let mut news = Vec::new();
        for task in self.all.iter().filter(|task| !task.reported.get()) {
            let progress = lock(&task.progress);
            if progress.end.is_some() {
                task.reported.set(true);
                let mut text = task.describe(&progress);
                if progress.end.is_some_and(|(status, _)| status != 0) && !progress.stop {
                    text += &format!("  (`tasks {}` shows its output)", task.id);
                }
                news.push(text);
            }
        }
        let ended = self.all.iter().filter(|task| task.reported.get()).count();
        let mut old = ended.saturating_sub(KEPT);
        self.all.retain(|task| {
            let forget = task.reported.get() && old > 0;
            old -= usize::from(forget);
            !forget
        });
        news
    }

    pub fn list(&self) -> String {
        let rows = self.all.iter().map(|task| {
            let progress = lock(&task.progress);
            task.reported.set(progress.end.is_some());
            task.describe(&progress) + "\n"
        });
        rows.collect()
    }

    pub fn ids(&self) -> impl Iterator<Item = (String, String)> {
        let tasks = self.all.iter();
        tasks.map(|task| (task.id.to_string(), task.line.clone()))
    }

    fn find(&self, id: &str) -> Option<&Task> {
        self.all.iter().find(|task| task.id.to_string() == id)
    }

    /// The output so far.
    pub fn output(&self, id: &str) -> Option<String> {
        let progress = lock(&self.find(id)?.progress);
        let mut text = String::from_utf8_lossy(&progress.output).into_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        Some(text)
    }

    /// Returns whether there is such a task.
    pub fn stop(&self, id: &str) -> bool {
        let found = self.find(id);
        found.map(Task::stop).is_some()
    }

    pub fn running(&self) -> usize {
        let running = |task: &&Task| lock(&task.progress).end.is_none();
        self.all.iter().filter(running).count()
    }

    pub fn stop_all(&self) {
        self.all.iter().for_each(Task::stop);
    }
}

impl Task {
    fn describe(&self, progress: &Progress) -> String {
        let (state, time) = match progress.end {
            None => ("running for".to_owned(), self.started.elapsed()),
            Some((_, time)) if progress.stop => ("stopped after".to_owned(), time),
            Some((0, time)) => ("done in".to_owned(), time),
            Some((status, time)) => (format!("failed with status {status} after"), time),
        };
        format!("[{}] {state} {}: {}", self.id, duration(time), self.line)
    }

    fn stop(&self) {
        let mut progress = lock(&self.progress);
        if progress.end.is_none() {
            // Again for one that did not listen.
            let force = std::mem::replace(&mut progress.stop, true);
            if let Some(process) = progress.process {
                stop(process, force);
            }
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "a line in the background has a shell of its own"
)]
fn run(
    input: &str,
    dir: PathBuf,
    env: &BTreeMap<String, String>,
    shared: &Arc<Mutex<Progress>>,
) -> io::Result<i32> {
    let (mut reader, writer) = io::pipe()?;
    let mut command = Command::new(this_program()?);
    command
        .arg(FLAG)
        .current_dir(dir)
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    apart(&mut command);
    let mut child = command.spawn()?;
    // It holds the other end of the pipe.
    drop(command);
    let mut progress = lock(shared);
    progress.process = Some(child.id());
    if progress.stop {
        stop(child.id(), false);
    }
    drop(progress);

    let (done, drained) = channel::<()>();
    let output = Arc::clone(shared);
    std::thread::Builder::new().spawn(move || {
        let _done = done;
        let mut buffer = [0; 8192];
        while let Ok(len @ 1..) = reader.read(&mut buffer) {
            let mut progress = lock(&output);
            progress.output.extend_from_slice(&buffer[..len]);
            // Rarely, as this moves all of it.
            if progress.output.len() > 2 * OUTPUT {
                let from = progress.output.len() - OUTPUT;
                progress.output.drain(..from);
            }
        }
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        // If it is gone already, its status says why.
        let _ = stdin.write_all(input.as_bytes());
    }
    let status = child.wait()?;
    let _ = drained.recv_timeout(DRAIN);
    Ok(rsh_core::Exit::of("", status).map_or(0, |exit| exit.status()))
}

/// On Linux by a name that still works when a new version was installed.
pub fn this_program() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok("/proc/self/exe".into());
    }
    std::env::current_exe()
}

/// Ctrl+C at the prompt must not reach it, and it must not read the keyboard.
#[cfg(unix)]
fn apart(command: &mut Command) {
    std::os::unix::process::CommandExt::process_group(command, 0);
}

#[cfg(windows)]
fn apart(command: &mut Command) {
    /// A console of its own that nobody sees.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
}

/// Stops a shell and the programs it runs.
#[cfg(unix)]
fn stop(process: u32, force: bool) {
    use nix::sys::signal::{Signal, killpg};
    let signal = if force {
        Signal::SIGKILL
    } else {
        Signal::SIGTERM
    };
    // It may have ended just now.
    let _ = killpg(nix::unistd::Pid::from_raw(process as i32), signal);
}

#[cfg(windows)]
#[expect(
    clippy::disallowed_methods,
    reason = "the system has no other way to end a tree of processes"
)]
fn stop(process: u32, _: bool) {
    // Not waited for, as starting it takes a while.
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &process.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// What the new shell reads: the length of the source, the source, the line.
fn pack(source: &str, line: &str) -> String {
    format!("{}\n{source}{line}", source.len())
}

/// Takes that apart again.
pub fn unpack(text: &str) -> Option<(&str, &str)> {
    let (len, rest) = text.split_once('\n')?;
    rest.split_at_checked(len.parse().ok()?)
}

fn duration(time: Duration) -> String {
    let seconds = time.as_secs();
    match seconds {
        0..10 => format!("{:.1}s", time.as_secs_f64()),
        10..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_any_text() {
        for (source, line) in [("", "ls"), ("let a = \"é\n\";\n", "echo {a}\n")] {
            assert_eq!(unpack(&pack(source, line)), Some((source, line)));
        }
        assert_eq!(unpack("9\nshort"), None);
    }

    #[test]
    fn forgets_the_oldest() {
        let mut tasks = Tasks::default();
        for id in 1..=KEPT + 5 {
            let progress = Progress {
                end: Some((0, Duration::from_secs(75))),
                ..Progress::default()
            };
            tasks.all.push(Task {
                id,
                line: "make".to_owned(),
                started: Instant::now(),
                progress: Arc::new(Mutex::new(progress)),
                reported: Cell::new(false),
            });
        }
        assert_eq!(tasks.news()[0], "[1] done in 1m 15s: make");
        assert_eq!(tasks.all.len(), KEPT);
        assert_eq!(tasks.all[0].id, 6);
        assert!(tasks.news().is_empty());
    }
}
