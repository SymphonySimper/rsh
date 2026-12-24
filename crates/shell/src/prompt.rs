//! The prompt: where you are on one row, and `>` on the next.
//!
//! It is drawn at once. The git branch comes from another thread, because on a
//! network drive even one small file can take long. It is last on its row, so
//! nothing moves when it arrives late.
//!
//! Colours are the terminal's own, so the prompt follows its theme.

use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How long the first drawing waits for the branch. Nobody can notice this,
/// and it nearly always avoids drawing twice.
const PATIENCE: Duration = Duration::from_millis(3);

const PATH: &str = "1;34";
const JOBS: &str = "33";
const STATUS: &str = "31";
const BRANCH: &str = "35";

#[derive(Default)]
pub struct Prompt {
    path: String,
    notes: Vec<(&'static str, String)>,
    branch: Option<String>,
    waiting: Option<Receiver<Option<String>>>,
}

/// What `>` looks like, and the columns it takes.
pub const MARK: &str = "\x1b[1;34m>\x1b[0m ";
pub const MARK_WIDTH: usize = 2;

impl Prompt {
    pub fn new(jobs: usize, status: i32) -> Self {
        let here = std::env::current_dir().unwrap_or_default();
        let mut notes = Vec::new();
        if jobs > 0 {
            notes.push((JOBS, format!("[{jobs}]")));
        }
        if status != 0 {
            notes.push((STATUS, status.to_string()));
        }
        let mut prompt = Self {
            path: shorten_home(&here).replace(char::is_control, "?"),
            notes,
            branch: None,
            waiting: ask_branch(here),
        };
        if let Some(waiting) = &prompt.waiting
            && let Ok(branch) = waiting.recv_timeout(PATIENCE)
        {
            prompt.branch = branch;
            prompt.waiting = None;
        }
        prompt
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Whether something has arrived that is not drawn yet.
    pub fn update(&mut self) -> bool {
        let Some(waiting) = &self.waiting else {
            return false;
        };
        match waiting.try_recv() {
            Ok(branch) => {
                self.branch = branch;
                self.waiting = None;
                self.branch.is_some()
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.waiting = None;
                false
            }
        }
    }

    /// The first row, in at most `width` columns.
    pub fn title(&self, width: usize) -> String {
        let notes: usize = self.notes.iter().map(|(_, text)| text.width() + 1).sum();
        let path = cut_start(&self.path, width.saturating_sub(notes));
        let mut left = width.saturating_sub(notes + path.width());
        let mut title = format!("\x1b[{PATH}m{path}\x1b[0m");
        for (colour, text) in &self.notes {
            title += &format!(" \x1b[{colour}m{text}\x1b[0m");
        }
        if let Some(branch) = &self.branch {
            left = left.saturating_sub(1);
            if branch.width() <= left {
                title += &format!(" \x1b[{BRANCH}m{branch}\x1b[0m");
            }
        }
        title
    }
}

pub fn shorten_home(path: &Path) -> String {
    let rest = std::env::home_dir().and_then(|home| {
        let rest = path.strip_prefix(home).ok()?.display().to_string();
        let slash = if rest.is_empty() {
            ""
        } else {
            MAIN_SEPARATOR_STR
        };
        Some(format!("~{slash}{rest}"))
    });
    rest.unwrap_or_else(|| path.display().to_string())
}

/// Keeps the end, which says the most about a path.
fn cut_start(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut used = 1;
    let mut start = text.len();
    for (at, c) in text.char_indices().rev() {
        used += c.width().unwrap_or(0);
        if used > width {
            break;
        }
        start = at;
    }
    format!("…{}", &text[start..])
}

/// Whether a lookup is still going, so that a drive that hangs does not
/// collect a thread for every prompt.
static BUSY: AtomicBool = AtomicBool::new(false);

fn ask_branch(dir: PathBuf) -> Option<Receiver<Option<String>>> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let branch = branch(&dir);
        BUSY.store(false, Ordering::Release);
        // The prompt may be gone by now.
        let _ = sender.send(branch);
    });
    Some(receiver)
}

/// The current branch, or the start of the commit's name.
///
/// This reads one small file, however large the repository is.
fn branch(dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir(dir)?.join("HEAD")).ok()?;
    let head = head.trim();
    let name = head.strip_prefix("ref: refs/heads/").or(head.get(..8))?;
    Some(name.replace(char::is_control, "?"))
}

/// The `.git` directory of the repository around a directory.
pub fn git_dir(dir: &Path) -> Option<PathBuf> {
    let mut places = dir.ancestors().map(|dir| dir.join(".git"));
    let found = places.find(|git| git.exists())?;
    if found.is_dir() {
        return Some(found);
    }
    // In a worktree, it is a file that says where the real one is.
    let text = std::fs::read_to_string(&found).ok()?;
    let real = Path::new(text.strip_prefix("gitdir:")?.trim());
    Some(found.parent()?.join(real))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_the_row() {
        assert_eq!(cut_start("~/projects/alpha", 16), "~/projects/alpha");
        assert_eq!(cut_start("~/projects/alpha", 7), "…/alpha");
        let mut prompt = Prompt {
            path: "~/src".to_owned(),
            notes: vec![(STATUS, "1".to_owned())],
            branch: None,
            waiting: None,
        };
        let before = prompt.title(20);
        prompt.branch = Some("main".to_owned());
        // A late branch only adds to the end.
        assert!(prompt.title(20).starts_with(&before));
        assert_eq!(prompt.title(10), before);
    }
}
