//! Gives the terminal to the programs of a line, and takes it back.
//!
//! On Unix they are a process group, and the terminal belongs to one group at
//! a time. That way Ctrl+C reaches them and not the shell.

use std::process::ExitStatus;

#[cfg(unix)]
pub use unix::{Job, protect_shell};

#[cfg(unix)]
pub fn status_of(status: ExitStatus) -> i32 {
    const SIGPIPE: i32 = 13;
    match std::os::unix::process::ExitStatusExt::signal(&status) {
        // What it wrote to had seen enough.
        Some(SIGPIPE) => 0,
        Some(signal) => 128 + signal,
        None => status.code().unwrap_or(1),
    }
}

#[cfg(not(unix))]
pub fn status_of(status: ExitStatus) -> i32 {
    const CONTROL_C: i32 = 0xC000_013A_u32 as i32;
    match status.code() {
        Some(CONTROL_C) => 130,
        code => code.unwrap_or(1),
    }
}

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "this hands the terminal to programs and takes it back"
)]
mod unix {
    use std::collections::HashMap;
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    use nix::errno::Errno;
    use nix::sys::signal::{SigSet, Signal, killpg};
    use nix::sys::termios::{SetArg, tcgetattr, tcsetattr};
    use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
    use nix::unistd::{Pid, getpgrp, tcsetpgrp};

    /// Keeps the shell from being paused, as when it takes the terminal back. Call this before starting any thread, as they copy it.
    pub fn protect_shell() -> io::Result<()> {
        stop_signals().thread_block()?;
        Ok(())
    }

    fn stop_signals() -> SigSet {
        SigSet::from_iter([Signal::SIGTTOU, Signal::SIGTTIN, Signal::SIGTSTP])
    }

    /// Starts a program without that protection, as programs copy what the shell blocks.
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
                });
                job.last = pid;
                job.programs.insert(pid, None);
                if i == 0 {
                    let _ = give_terminal(pid);
                }
            }
            job.ok_or_else(|| (0, io::Error::other("there is nothing to run")))
        }

        /// Waits until all programs have ended, then takes the terminal back.
        /// Returns the exit status.
        pub fn wait(mut self) -> io::Result<i32> {
            let modes = tcgetattr(io::stdin());
            let ended = self.wait_all();
            give_terminal(getpgrp())?;
            ended?;
            let status = self.status();
            // A program that crashed may have left the terminal unusable.
            if let (true, Ok(modes)) = (status != 0, modes) {
                tcsetattr(io::stdin(), SetArg::TCSADRAIN, &modes)?;
            }
            Ok(status)
        }

        fn wait_all(&mut self) -> io::Result<()> {
            while self.programs.values().any(Option::is_none) {
                let group = Pid::from_raw(-self.group.as_raw());
                match waitpid(group, Some(WaitPidFlag::WUNTRACED)) {
                    // Somebody did this on purpose, from elsewhere.
                    Ok(WaitStatus::Stopped(_, Signal::SIGSTOP)) => {}
                    // Ctrl+Z, or it asked for the terminal just before being given
                    // it. There is no way to come back to a paused program, so
                    // never leave one behind: the prompt would wait forever.
                    Ok(WaitStatus::Stopped(..)) => {
                        let _ = give_terminal(self.group);
                        killpg(self.group, Signal::SIGCONT)?;
                    }
                    Ok(status) => self.note(status),
                    Err(Errno::EINTR) => {}
                    Err(Errno::ECHILD) => break,
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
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

    fn give_terminal(group: Pid) -> io::Result<()> {
        tcsetpgrp(io::stdin(), group)?;
        Ok(())
    }
}
