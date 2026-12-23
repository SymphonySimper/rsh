//! Job control as Unix does it: each job is a process group, and the terminal
//! belongs to one group at a time.

use std::collections::HashMap;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use nix::errno::Errno;
use nix::sys::signal::{SigSet, Signal, killpg};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::{Pid, getpgrp, tcsetpgrp};

use crate::Left;

/// Keeps the shell from being paused itself, as when it takes the terminal
/// back from a job. Call this before starting any thread, as they copy it.
pub fn protect_shell() -> io::Result<()> {
    stop_signals().thread_block()?;
    Ok(())
}

fn stop_signals() -> SigSet {
    SigSet::from_iter([Signal::SIGTTOU, Signal::SIGTTIN, Signal::SIGTSTP])
}

/// Starts a program that can be paused. Programs copy what the shell blocks.
fn spawn(command: &mut Command) -> io::Result<Child> {
    stop_signals().thread_unblock()?;
    let child = command.spawn();
    protect_shell()?;
    child
}

pub struct Job {
    group: Pid,
    /// Each program's exit status, once it has ended.
    programs: HashMap<Pid, Option<i32>>,
    last: Pid,
    /// The terminal's settings when the job was paused.
    modes: Option<Termios>,
}

impl Job {
    /// Starts programs, which the caller has joined by pipes. The first error
    /// stops the rest.
    pub fn start(commands: Vec<Command>) -> Result<Self, (usize, io::Error)> {
        let mut job: Option<Self> = None;
        for (i, mut command) in commands.into_iter().enumerate() {
            command.process_group(job.as_ref().map_or(0, |job| job.group.as_raw()));
            let child = match spawn(&mut command) {
                Ok(child) => child,
                Err(e) => {
                    if let Some(job) = job {
                        // Without the rest, what did start has no purpose.
                        let _ = killpg(job.group, Signal::SIGKILL);
                        for pid in job.programs.keys() {
                            let _ = waitpid(*pid, None);
                        }
                    }
                    let _ = give_terminal(getpgrp());
                    return Err((i, e));
                }
            };
            let pid = Pid::from_raw(child.id() as i32);
            let job = job.get_or_insert_with(|| Self {
                group: pid,
                programs: HashMap::new(),
                last: pid,
                modes: None,
            });
            job.last = pid;
            job.programs.insert(pid, None);
            if i == 0 {
                let _ = give_terminal(pid);
            }
        }
        job.ok_or_else(|| (0, io::Error::other("there is nothing to run")))
    }

    /// Continues a paused job. Follow with `foreground`.
    pub fn resume(&mut self) -> io::Result<()> {
        give_terminal(self.group)?;
        if let Some(modes) = self.modes.take() {
            tcsetattr(io::stdin(), SetArg::TCSADRAIN, &modes)?;
        }
        killpg(self.group, Signal::SIGCONT)?;
        Ok(())
    }

    /// Continues a paused job without giving it the terminal.
    pub fn background(&self) -> io::Result<()> {
        killpg(self.group, Signal::SIGCONT)?;
        Ok(())
    }

    /// Waits until the job ends or is paused, then takes the terminal back.
    pub fn foreground(&mut self) -> io::Result<Left> {
        let modes = tcgetattr(io::stdin());
        let left = self.wait();
        if matches!(left, Ok(Left::Suspended)) {
            self.modes = tcgetattr(io::stdin()).ok();
        }
        give_terminal(getpgrp())?;
        // A program that crashed may have left the terminal unusable.
        let failed = !matches!(left, Ok(Left::Ended(0)));
        if let (true, Ok(modes)) = (failed, modes) {
            tcsetattr(io::stdin(), SetArg::TCSADRAIN, &modes)?;
        }
        left
    }

    fn wait(&mut self) -> io::Result<Left> {
        let mut early = true;
        while self.programs.values().any(Option::is_none) {
            let group = Pid::from_raw(-self.group.as_raw());
            match waitpid(group, Some(WaitPidFlag::WUNTRACED)) {
                // It asked for the terminal just before being given it.
                Ok(WaitStatus::Stopped(_, Signal::SIGTTIN | Signal::SIGTTOU)) if early => {
                    early = false;
                    killpg(self.group, Signal::SIGCONT)?;
                }
                Ok(WaitStatus::Stopped(..)) => return Ok(Left::Suspended),
                Ok(status) => self.note(status),
                Err(Errno::EINTR) => {}
                Err(Errno::ECHILD) => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Left::Ended(self.status()))
    }

    /// The exit status, if the job ended while in the background.
    pub fn ended(&mut self) -> Option<i32> {
        while self.programs.values().any(Option::is_none) {
            let group = Pid::from_raw(-self.group.as_raw());
            match waitpid(group, Some(WaitPidFlag::WNOHANG)) {
                Ok(WaitStatus::StillAlive) => return None,
                Ok(status) => self.note(status),
                Err(_) => break,
            }
        }
        Some(self.status())
    }

    fn note(&mut self, status: WaitStatus) {
        let (pid, code) = match status {
            WaitStatus::Exited(pid, code) => (pid, code),
            WaitStatus::Signaled(pid, signal, _) => (pid, 128 + signal as i32),
            _ => return,
        };
        self.programs.insert(pid, Some(code));
    }

    /// Fails if any program did, except those cut short by the one after them.
    fn status(&self) -> i32 {
        const SIGPIPE: i32 = 128 + Signal::SIGPIPE as i32;
        let last = self
            .programs
            .get(&self.last)
            .copied()
            .flatten()
            .unwrap_or(0);
        if last != 0 {
            return last;
        }
        let others = self.programs.values().flatten();
        others
            .copied()
            .find(|code| !matches!(*code, 0 | SIGPIPE))
            .unwrap_or(0)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // Paused programs cannot see that the terminal is gone.
        if self.programs.values().any(Option::is_none) {
            let _ = killpg(self.group, Signal::SIGHUP);
            let _ = killpg(self.group, Signal::SIGCONT);
        }
    }
}

fn give_terminal(group: Pid) -> io::Result<()> {
    tcsetpgrp(io::stdin(), group)?;
    Ok(())
}
