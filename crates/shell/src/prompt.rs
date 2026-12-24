//! The prompt: by default where you are on one row, and `>` on the next.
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

/// The variable that says what the prompt looks like.
pub const VARIABLE: &str = "RSH_PROMPT";
const USUAL: &str = "path branch newline >";

const COLOURS: [(&str, &str); 8] = [
    ("red", "31"),
    ("green", "32"),
    ("yellow", "33"),
    ("blue", "34"),
    ("purple", "35"),
    ("cyan", "36"),
    ("grey", "90"),
    ("plain", "0"),
];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Path,
    Branch,
    Other,
}

struct Part {
    kind: Kind,
    colour: &'static str,
    text: String,
}

#[derive(Default)]
pub struct Prompt {
    /// The row above the one to type on, if there is one.
    title: Option<Vec<Part>>,
    /// What comes before the text, and the columns it takes.
    mark: String,
    mark_width: usize,
    waiting: Option<Receiver<Option<String>>>,
}

impl Prompt {
    /// Words in the format stand for parts of the prompt, and anything else is
    /// shown as it is.
    pub fn new(format: Option<&str>, status: i32) -> Self {
        let format = format.unwrap_or(USUAL);
        let here = std::env::current_dir().unwrap_or_default();
        let mut words = format.split_whitespace();
        let title = format.split_whitespace().any(|word| word == "newline");
        let title = title.then(|| {
            let above = words.by_ref().take_while(|word| *word != "newline");
            above.filter_map(|word| part(word, &here, status)).collect()
        });
        let row = words.filter(|word| *word != "newline");
        let row: Vec<Part> = row.filter_map(|word| part(word, &here, status)).collect();

        let parts = title.iter().flatten().chain(&row);
        let has_branch = parts.map(|part| part.kind).any(|kind| kind == Kind::Branch);
        let mut prompt = Self {
            title,
            waiting: has_branch.then(|| ask_branch(here)).flatten(),
            ..Self::default()
        };
        let mut branch = None;
        if let Some(waiting) = &prompt.waiting
            && let Ok(found) = waiting.recv_timeout(PATIENCE)
        {
            branch = found;
            prompt.waiting = None;
        }
        prompt.set_mark(row, branch.as_deref(), status);
        prompt.set_branch(branch);
        prompt
    }

    /// The last part turns red after a failure.
    fn set_mark(&mut self, mut row: Vec<Part>, branch: Option<&str>, status: i32) {
        if let Some(last) = row.last_mut().filter(|part| part.kind == Kind::Other) {
            last.colour = if status == 0 { last.colour } else { "31" };
        }
        for part in &mut row {
            if part.kind == Kind::Branch {
                part.text = branch.unwrap_or_default().to_owned();
            }
            if !part.text.is_empty() {
                self.mark += &format!("\x1b[{}m{}\x1b[0m ", bold(part), part.text);
                self.mark_width += part.text.width() + 1;
            }
        }
    }

    fn set_branch(&mut self, branch: Option<String>) -> bool {
        // On the row with the text, a late one would push the text away.
        let mut parts = self.title.iter_mut().flatten();
        let place = parts.find(|part| part.kind == Kind::Branch);
        match (place, branch) {
            (Some(place), Some(branch)) => {
                place.text = branch;
                true
            }
            _ => false,
        }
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
                self.waiting = None;
                self.set_branch(branch)
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.waiting = None;
                false
            }
        }
    }

    pub fn has_title(&self) -> bool {
        self.title.is_some()
    }

    /// What comes before the text, and how many columns that takes.
    pub fn mark(&self) -> (&str, usize) {
        (&self.mark, self.mark_width)
    }

    /// The first row, in at most `width` columns.
    pub fn title(&self, width: usize) -> String {
        let parts = self.title.iter().flatten();
        let parts: Vec<&Part> = parts.filter(|part| !part.text.is_empty()).collect();
        // The path gets what the others leave, except for the branch, which
        // must not change it by arriving late.
        let fixed = parts.iter().filter(|part| part.kind == Kind::Other);
        let fixed: usize = fixed.map(|part| part.text.width() + 1).sum();
        let mut left = width;
        let mut title = String::new();
        for part in parts {
            let text = match part.kind {
                Kind::Path => cut_start(&part.text, width.saturating_sub(fixed)),
                _ => part.text.clone(),
            };
            let space = usize::from(!title.is_empty());
            if text.width() + space > left {
                continue;
            }
            left -= text.width() + space;
            title += &" ".repeat(space);
            title += &format!("\x1b[{}m{text}\x1b[0m", bold(part));
        }
        title
    }
}

/// The path and the mark stand out.
fn bold(part: &Part) -> String {
    let bold = part.kind == Kind::Path || part.colour == MARK_COLOUR || part.colour == "31";
    let bold = if bold { "1;" } else { "" };
    format!("{bold}{}", part.colour)
}

const MARK_COLOUR: &str = "34";

/// `None` for a part that has nothing to show.
fn part(word: &str, here: &Path, status: i32) -> Option<Part> {
    let coloured = word.rsplit_once(':').and_then(|(word, colour)| {
        let known = COLOURS.iter().find(|(name, _)| *name == colour)?;
        Some((word, known.1)).filter(|(word, _)| !word.is_empty())
    });
    let (name, colour) = coloured.map_or((word, None), |(word, colour)| (word, Some(colour)));
    let set = |name: &str| std::env::var(name).ok();
    let (kind, usual, text) = match name {
        "path" => (Kind::Path, MARK_COLOUR, shorten_home(here)),
        "branch" => (Kind::Branch, "35", String::new()),
        "status" if status == 0 => return None,
        "status" => (Kind::Other, "31", status.to_string()),
        "user" => (Kind::Other, "32", set("USER").or_else(|| set("USERNAME"))?),
        _ => (Kind::Other, MARK_COLOUR, name.to_owned()),
    };
    Some(Part {
        kind,
        colour: colour.unwrap_or(usual),
        text: text.replace(char::is_control, "?"),
    })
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
        let mut prompt = Prompt::new(Some("path status branch newline >"), 1);
        prompt.waiting = None;
        let title = prompt.title.as_mut().expect("a title");
        title[0].text = "~/src".to_owned();
        title[2].text = String::new();
        let before = prompt.title(20);
        assert!(prompt.set_branch(Some("main".to_owned())));
        // A late branch only adds to the end.
        assert!(prompt.title(20).starts_with(&before));
        assert_eq!(prompt.title(10), before);
    }

    #[test]
    fn follows_the_format() {
        let mark = |format, status| {
            let prompt = Prompt::new(Some(format), status);
            assert!(!prompt.has_title());
            (prompt.mark.replace('\x1b', ""), prompt.mark_width)
        };
        assert_eq!(mark("$", 0), ("[1;34m$[0m ".to_owned(), 2));
        assert_eq!(mark("$:green", 0), ("[32m$[0m ".to_owned(), 2));
        // Red after a failure, whatever it usually is.
        assert_eq!(mark("$:green", 7), ("[1;31m$[0m ".to_owned(), 2));
        assert_eq!(mark("status a:b", 7).1, 6);
        assert!(Prompt::new(None, 0).has_title());
    }
}
