//! Shows the prompt: rows that a function has made, which never makes anyone
//! wait. See `core/src/prompt.rs`.
//!
//! What is late is filled in above the row that the user types on. That row
//! stays as it is, so nothing they type ever moves.

use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rsh_core::facts;
use rsh_core::prompt::{Canvas, Part, Shell};
use unicode_width::UnicodeWidthChar;

use crate::clock;

/// The usual prompt.
pub const USUAL: &str = include_str!("prompt.rsh");
/// How long to wait for the function, and for the slow parts. Nobody can
/// notice this, and it nearly always avoids drawing twice.
const WHOLE: Duration = Duration::from_millis(50);
const SLOW: Duration = Duration::from_millis(3);

/// What the functions in `shell` tell.
pub fn facts(status: i32, duration: Duration) -> Shell {
    Shell {
        status,
        duration,
        path: || shorten_home(&std::env::current_dir().unwrap_or_default()),
        branch,
    }
}

#[derive(Default)]
pub struct Prompt {
    canvas: Arc<Canvas>,
    parts: Vec<Part>,
    /// How many rows are above the one to type on.
    above: usize,
    /// What comes before the text, and the columns it takes.
    mark: String,
    mark_width: usize,
    waiting: bool,
    /// Whether the footer is shown.
    follows: bool,
    /// When it was drawn, and how clocks showed that.
    time: u64,
    clock: Option<String>,
}

impl Prompt {
    /// If the function is late, `expected` rows are kept free above the text.
    /// It `follows` something if there is a footer.
    pub fn new(canvas: Arc<Canvas>, expected: usize, follows: bool) -> Self {
        canvas.wait(WHOLE, SLOW);
        let mut prompt = Self {
            canvas,
            follows,
            time: clock::now(),
            ..Self::default()
        };
        prompt.update();
        let rows: Vec<&[Part]> = prompt.rows().collect();
        // Without a last row, there must still be something to type after.
        let (above, last) = match rows.split_last() {
            Some((last, above)) if prompt.canvas.has_ended() => {
                (above.len(), prompt.row(last, None))
            }
            _ => {
                let known = rows.iter().filter(|row| !row.is_empty()).count();
                (known.max(expected), String::new())
            }
        };
        let mark = if last.is_empty() { ">" } else { &last };
        (prompt.mark, prompt.mark_width) = (format!("{mark} "), width(mark) + 1);
        prompt.above = above;
        prompt
    }

    /// A question on the row to type on.
    pub fn asking(question: &str) -> Self {
        let mark = clean(question);
        Self {
            mark_width: width(&mark) + 1,
            mark: mark + "\x1b[0m ",
            ..Self::default()
        }
    }

    fn rows(&self) -> impl Iterator<Item = &[Part]> {
        let start = self.parts.iter().position(|part| *part == Part::Start);
        let hidden = start.filter(|_| !self.follows).unwrap_or(0);
        self.parts[hidden..].split(|part| *part == Part::NewLine)
    }

    /// The screen is empty now, so there is nothing left to follow.
    pub fn stand_alone(&mut self) {
        let before = self.rows().count();
        self.follows = false;
        self.above -= before - self.rows().count();
    }

    pub fn follows(&self) -> bool {
        self.follows
    }

    /// The line starts now, which is what the clock then shows.
    pub fn accept(&mut self) {
        self.time = clock::now();
        self.update();
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// Whether something has arrived that is not drawn yet.
    pub fn update(&mut self) -> bool {
        // In this order, or the last part could be missed.
        self.waiting = !self.canvas.is_done();
        let parts = self.canvas.parts();
        let mut changed = parts != self.parts;
        self.parts = parts;
        if self.parts.contains(&Part::Clock) {
            self.waiting |= clock::is_coming();
            let clock = clock::show(self.time);
            changed |= clock != self.clock;
            self.clock = clock;
            // The first time, only this call has asked.
            self.waiting |= clock::is_coming();
        }
        changed
    }

    pub fn failure(&self) -> Option<String> {
        self.canvas.failure()
    }

    /// Nobody looks at this prompt any more.
    pub fn stop(&self) {
        self.canvas.stop();
    }

    /// What comes before the text, and how many columns that takes.
    pub fn mark(&self) -> (&str, usize) {
        (&self.mark, self.mark_width)
    }

    pub fn above(&self) -> usize {
        self.above
    }

    /// The rows above the text, in at most `width` columns.
    pub fn titles(&self, width: usize) -> impl Iterator<Item = String> {
        // The last row is the one to type on, however late it is.
        let last = self.rows().count() - 1;
        let known = if self.canvas.has_ended() {
            last
        } else {
            last + 1
        };
        let rows = self.rows().take(known).chain(std::iter::repeat(&[][..]));
        rows.take(self.above)
            .map(move |parts| self.row(parts, Some(width)))
    }

    /// One row, with its right side if there is room for it.
    fn row(&self, parts: &[Part], limit: Option<usize>) -> String {
        let clock = match &self.clock {
            Some(clock) if facts::wants_colour() => format!("\x1b[90m{clock}"),
            Some(clock) => clock.clone(),
            // Nothing may move when it is known.
            None => " ".repeat(5),
        };
        let with_clock = parts.iter().map(|part| match part {
            Part::Clock => Part::Text(clock.clone()),
            other => other.clone(),
        });
        let parts: Vec<Part> = with_clock.collect();
        let mut sides = parts.split(|part| *part == Part::AlignRight);
        let mut out = side(sides.next().unwrap_or_default(), limit);
        let right = side(sides.next().unwrap_or_default(), None);
        // On the row that the user types on, there is no limit.
        let free = limit.and_then(|limit| limit.checked_sub(width(&out) + width(&right)));
        if let Some(free @ 2..) = free
            && !right.is_empty()
        {
            out += &(" ".repeat(free) + &right);
        }
        out
    }
}

/// Puts a space between the parts. If they do not fit, the longest loses its
/// start, as the end of a path says the most. A slow part that does not fit is
/// left out, so that nothing changes for it.
fn side(parts: &[Part], limit: Option<usize>) -> String {
    let sure = parts.iter().filter_map(|part| match part {
        Part::Text(text) => Some(width(text)).filter(|width| *width > 0),
        _ => None,
    });
    let (count, total, longest) = sure.fold((0, 0, 0), |(count, total, longest), width| {
        (count + 1, total + width + 1, width.max(longest))
    });
    let limit = limit.unwrap_or(usize::MAX);
    let total = if count > 0 { total - 1 } else { 0 };
    let mut left = limit.saturating_sub(total);
    let mut over = total.saturating_sub(limit);
    let mut out = String::new();
    for part in parts {
        let text = match part {
            Part::Text(text) if over > 0 && width(text) == longest => {
                cut_start(text, longest.saturating_sub(std::mem::take(&mut over)))
            }
            Part::Text(text) => clean(text),
            Part::Slow(Some(text)) if width(text) < left => {
                left -= width(text) + 1;
                clean(text)
            }
            _ => continue,
        };
        if width(&text) > 0 {
            let space = if out.is_empty() { "" } else { " " };
            out += &format!("{space}{text}\x1b[0m");
        }
    }
    out
}

/// Text that is safe to show. Codes for colours stay, and take no columns.
/// Others could move the cursor, so they are shown as `?`.
fn pieces(text: &str) -> impl Iterator<Item = (&str, usize)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let c = rest.chars().next()?;
        let code = rest.strip_prefix("\x1b[").and_then(|code| {
            let len = code.find(|c: char| !c.is_ascii_digit() && c != ';')?;
            code[len..].starts_with('m').then_some(len + 3)
        });
        let (piece, after) = rest.split_at(code.unwrap_or(c.len_utf8()));
        rest = after;
        Some(match (code, c.width()) {
            (Some(_), _) => (piece, 0),
            (None, Some(width)) => (piece, width),
            (None, None) => ("?", 1),
        })
    })
}

fn clean(text: &str) -> String {
    pieces(text).map(|(piece, _)| piece).collect()
}

pub fn width(text: &str) -> usize {
    pieces(text).map(|(_, width)| width).sum()
}

fn cut_start(text: &str, limit: usize) -> String {
    let mut left = width(text);
    let mut cut = false;
    let mut out = String::new();
    for (piece, width) in pieces(text) {
        if width > 0 && left >= limit {
            left -= width;
            cut = true;
            continue;
        }
        if width > 0 && std::mem::take(&mut cut) {
            out.push('…');
        }
        out += piece;
    }
    out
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

/// The current branch, or the start of the commit's name.
///
/// This reads one small file, however large the repository is.
#[expect(
    clippy::disallowed_methods,
    reason = "a slow part of the prompt, which has a thread"
)]
fn branch() -> Option<String> {
    let dir = std::env::current_dir().ok()?;
    let head = std::fs::read_to_string(git_dir(&dir)?.join("HEAD")).ok()?;
    let head = head.trim();
    let name = head.strip_prefix("ref: refs/heads/").or(head.get(..8))?;
    Some(name.to_owned())
}

/// The `.git` directory of the repository around a directory.
#[expect(clippy::disallowed_methods, reason = "only called in threads")]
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

    fn text(text: &str) -> Part {
        Part::Text(text.to_owned())
    }

    #[test]
    fn fits_the_row() {
        let plain = |parts: &[Part], width| side(parts, Some(width)).replace("\x1b[0m", "");
        let mut parts = vec![
            text("~/projects/alpha"),
            text(""),
            Part::Slow(None),
            text("x"),
        ];
        assert_eq!(plain(&parts, 18), "~/projects/alpha x");
        assert_eq!(plain(&parts, 9), "…/alpha x");
        // One that arrives late does not change the others.
        parts[2] = Part::Slow(Some("main".to_owned()));
        assert_eq!(plain(&parts, 23), "~/projects/alpha main x");
        assert_eq!(plain(&parts, 22), "~/projects/alpha x");
        assert_eq!(plain(&parts, 9), "…/alpha x");
    }

    #[test]
    fn has_a_right_side() {
        let parts = [
            text("~/a"),
            Part::AlignRight,
            text("took 2.5s"),
            Part::Clock,
        ];
        let mut prompt = Prompt::default();
        let plain = |prompt: &Prompt, width| {
            let row = prompt.row(&parts, width);
            pieces(&row)
                .filter(|(_, width)| *width > 0)
                .map(|(piece, _)| piece)
                .collect()
        };
        let show = |prompt: &Prompt, width| -> String { plain(prompt, width) };
        assert_eq!(show(&prompt, Some(22)), "~/a    took 2.5s      ");
        prompt.clock = Some("09:05".to_owned());
        assert_eq!(show(&prompt, Some(22)), "~/a    took 2.5s 09:05");
        assert_eq!(show(&prompt, Some(20)), "~/a  took 2.5s 09:05");
        assert_eq!(show(&prompt, Some(19)), "~/a");
        assert_eq!(show(&prompt, None), "~/a");
    }

    #[test]
    fn hides_the_footer() {
        let parts = vec![
            Part::NewLine,
            Part::Start,
            text("~"),
            Part::NewLine,
            text(">"),
        ];
        let mut prompt = Prompt {
            parts,
            above: 2,
            follows: true,
            ..Prompt::default()
        };
        assert_eq!(prompt.rows().count(), 3);
        prompt.stand_alone();
        assert_eq!((prompt.rows().count(), prompt.above), (2, 1));
        prompt.stand_alone();
        assert_eq!(prompt.above, 1);
    }

    #[test]
    fn keeps_colours_only() {
        let coloured = "\x1b[1m\x1b[34mpath\x1b[0m\x1b[0m";
        assert_eq!((width(coloured), clean(coloured)), (4, coloured.to_owned()));
        assert_eq!(cut_start(coloured, 3), "\x1b[1m\x1b[34m…th\x1b[0m\x1b[0m");
        assert_eq!(clean("a\x1b[2Jb\n\x1b"), "a?[2Jb??");
    }

    #[test]
    fn the_usual_one_is_documented() {
        assert!(include_str!("../../../docs/src/shell.md").contains(USUAL));
    }
}
