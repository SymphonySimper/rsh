//! Gives the terminal to the programs of a line, and takes it back.
//!
//! On Unix they are a process group, and the terminal belongs to one group at
//! a time. That way Ctrl+C reaches them and not the shell.

#[cfg(unix)]
pub use unix::{Job, pass_on_interrupt, protect_shell};

#[cfg(unix)]
#[expect(
    clippy::disallowed_methods,
    reason = "this hands the terminal to programs and takes it back"
)]
mod unix {
    use std::io;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

    use nix::errno::Errno;
    use nix::sys::signal::{SigSet, Signal, killpg};
    use nix::sys::termios::{SetArg, tcgetattr, tcsetattr};
    use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
    use nix::unistd::{Pid, getpgrp, tcsetpgrp};
    use rsh_core::{End, Exit};

    /// The group that has the terminal, or 0 while that is the shell.
    static IN_FRONT: AtomicI32 = AtomicI32::new(0);

    /// The shell got Ctrl+C, so the programs did not: it still had the
    /// terminal while they started.
    pub fn pass_on_interrupt() {
        let group = IN_FRONT.load(Ordering::SeqCst);
        if group != 0 {
            let _ = killpg(Pid::from_raw(group), Signal::SIGINT);
        }
    }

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

    struct Program {
        pid: Pid,
        name: String,
        running: bool,
        failed: Option<Exit>,
    }

    pub struct Job {
        group: Pid,
        programs: Vec<Program>,
    }

    impl Job {
        /// Starts programs, which the caller has joined by pipes. The first error
        /// stops the rest, and so does an interrupt.
        pub fn start(
            commands: Vec<Command>,
            interrupt: &AtomicBool,
        ) -> Result<Self, (usize, io::Error)> {
            let mut job: Option<Self> = None;
            for (i, mut command) in commands.into_iter().enumerate() {
                let name = command.get_program().to_string_lossy().into_owned();
                command.process_group(job.as_ref().map_or(0, |job| job.group.as_raw()));
                let child = match spawn(&mut command) {
                    Ok(child) => child,
                    Err(e) => {
                        if let Some(job) = job {
                            // Without the rest, what did start has no purpose.
                            let _ = killpg(job.group, Signal::SIGKILL);
                            for program in job.programs {
                                let _ = waitpid(program.pid, None);
                            }
                        }
                        let _ = give_terminal(getpgrp());
                        return Err((i, e));
                    }
                };
                let pid = Pid::from_raw(child.id() as i32);
                let job = job.get_or_insert_with(|| Self {
                    group: pid,
                    programs: Vec::new(),
                });
                job.programs.push(Program {
                    pid,
                    name,
                    running: true,
                    failed: None,
                });
                if i == 0 {
                    let _ = give_terminal(pid);
                }
            }
            let job = job.ok_or_else(|| (0, io::Error::other("there is nothing to run")))?;
            // Whoever comes second, this or the handler, sees the other.
            IN_FRONT.store(job.group.as_raw(), Ordering::SeqCst);
            if interrupt.load(Ordering::SeqCst) {
                pass_on_interrupt();
            }
            Ok(job)
        }

        /// Waits until all programs have ended, then takes the terminal back.
        /// Returns the program that failed, if any.
        pub fn wait(mut self) -> io::Result<Option<Exit>> {
            let modes = tcgetattr(io::stdin());
            let ended = self.wait_all();
            IN_FRONT.store(0, Ordering::SeqCst);
            give_terminal(getpgrp())?;
            ended?;
            let failed = self.failed();
            // A program that crashed may have left the terminal unusable.
            if let (true, Ok(modes)) = (failed.is_some(), modes) {
                tcsetattr(io::stdin(), SetArg::TCSADRAIN, &modes)?;
            }
            Ok(failed)
        }

        fn wait_all(&mut self) -> io::Result<()> {
            while self.programs.iter().any(|program| program.running) {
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
            let (pid, end) = match status {
                WaitStatus::Exited(pid, code) => (pid, End::Code(code)),
                WaitStatus::Signaled(pid, signal, _) => (pid, End::Signal(signal as i32)),
                _ => return,
            };
            let ended = self.programs.iter_mut().find(|program| program.pid == pid);
            if let Some(ended) = ended {
                ended.running = false;
                let program = std::mem::take(&mut ended.name);
                ended.failed = (end != End::Code(0)).then_some(Exit { program, end });
            }
        }

        /// The last that failed, except those cut short by the one after them.
        fn failed(self) -> Option<Exit> {
            let last = self.programs.len() - 1;
            let failed = self.programs.into_iter().enumerate();
            let mut failed = failed.filter_map(|(i, program)| {
                program.failed.filter(|exit| i == last || !exit.by_pipe())
            });
            failed.next_back()
        }
    }

    fn give_terminal(group: Pid) -> io::Result<()> {
        tcsetpgrp(io::stdin(), group)?;
        Ok(())
    }
}
