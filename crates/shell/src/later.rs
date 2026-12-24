//! Work that nobody has to wait for, such as saving history.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// How long to wait for a drive that may never answer.
const PATIENCE: Duration = Duration::from_secs(2);

type Work = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// Does things one after another in a thread of its own.
#[derive(Clone, Default)]
pub struct Later {
    sender: Arc<OnceLock<Sender<Work>>>,
    problem: Arc<Mutex<Option<String>>>,
}

impl Later {
    pub fn run(&self, work: impl FnOnce() -> Result<(), String> + Send + 'static) {
        // The thread starts with the first piece of work.
        let sender = self.sender.get_or_init(|| {
            let (sender, receiver) = channel::<Work>();
            let problem = Arc::clone(&self.problem);
            std::thread::spawn(move || {
                for work in receiver {
                    if let (Err(e), Ok(mut problem)) = (work(), problem.lock()) {
                        *problem = Some(e);
                    }
                }
            });
            sender
        });
        // Fails only if the thread is gone, and then so is the shell.
        let _ = sender.send(Box::new(work));
    }

    /// Waits until everything so far is done, or takes too long.
    pub fn finish(&self) {
        if self.sender.get().is_none() {
            return;
        }
        let (done, wait) = channel();
        self.run(move || {
            let _ = done.send(());
            Ok(())
        });
        let _ = wait.recv_timeout(PATIENCE);
    }

    /// What went wrong since the last time, to show before the next prompt.
    pub fn problem(&self) -> Option<String> {
        self.problem.lock().ok()?.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn works_in_order_and_reports() {
        let later = Later::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        for i in 0..100 {
            let seen = Arc::clone(&seen);
            later.run(move || {
                seen.lock().expect("lock").push(i);
                if i == 7 {
                    Err("seven".to_owned())
                } else {
                    Ok(())
                }
            });
        }
        later.finish();
        assert_eq!(*seen.lock().expect("lock"), (0..100).collect::<Vec<_>>());
        assert_eq!(later.problem(), Some("seven".to_owned()));
        assert_eq!(later.problem(), None);
    }
}
