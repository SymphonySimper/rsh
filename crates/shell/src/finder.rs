//! A fuzzy finder: type a few letters, and the best matches come first.
//!
//! It has a fixed number of rows, so nothing moves while results arrive. Keys
//! always come before matching: with many items, that is done in pieces, and
//! starts over as soon as something is typed.

use std::io::{self, BufRead, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use crossterm::cursor::{MoveRight, MoveToColumn, MoveUp};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::queue;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, is_raw_mode_enabled, size};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Rows for items, on a screen of the usual height.
const ROWS: usize = 12;
/// Items to match before looking for keys again. Takes about a millisecond.
const PIECE: usize = 4000;
/// How often to look for new items while nothing is typed.
const TICK: Duration = Duration::from_millis(4);

/// How often to draw while a long list is being matched.
const FRAME: Duration = Duration::from_millis(30);
/// How long keys wait after Enter for something to match.
const PATIENCE: Duration = Duration::from_secs(1);

const PLAIN: &str = "\x1b[0m";
const GREY: &str = "\x1b[90m";
/// The old Windows console has fonts without round corners.
const CORNERS: [&str; 4] = if cfg!(windows) {
    ["┌", "┐", "└", "┘"]
} else {
    ["╭", "╮", "╰", "╯"]
};

/// Items that arrive in groups.
pub type Items = Receiver<Vec<String>>;

/// Lets the user choose one item. `None` if they press Escape.
pub fn choose(title: &'static str, items: Items, query: &str) -> io::Result<Option<String>> {
    let mut finder = Finder::new(title, items, query);
    // The line editor is already in this mode, and goes on in it.
    let nested = is_raw_mode_enabled()?;
    if !nested {
        enable_raw_mode()?;
    }
    let result = finder.run();
    let cleared = finder.clear();
    if !nested {
        disable_raw_mode()?;
    }
    cleared?;
    result
}

/// Items that a program writes, one on each line.
pub fn lines(input: impl io::Read + Send + 'static) -> Items {
    let (sender, receiver) = sync_channel(64);
    std::thread::spawn(move || {
        let mut input = io::BufReader::with_capacity(1 << 16, input);
        let mut group = Vec::new();
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line).is_ok_and(|len| len > 0) {
            let text = String::from_utf8_lossy(&line);
            group.push(text.trim_end_matches(['\n', '\r']).to_owned());
            line.clear();
            // Do not hold lines back when the next one is not here yet.
            let waits = !input.buffer().contains(&b'\n');
            if (waits || group.len() == 256) && sender.send(std::mem::take(&mut group)).is_err() {
                return;
            }
        }
    });
    receiver
}

pub fn from_list(items: Vec<String>) -> Items {
    let (sender, receiver) = sync_channel(1);
    // There is room for one, and nobody has dropped the other end.
    let _ = sender.send(items);
    receiver
}

/// Finds files or directories below here, leaving out what git ignores.
pub fn files(only_dirs: bool) -> Items {
    // With a limit, a huge tree cannot fill the memory ahead of the screen.
    let (sender, receiver) = sync_channel(64);
    std::thread::spawn(move || walk(only_dirs, &sender));
    receiver
}

fn walk(only_dirs: bool, sender: &SyncSender<Vec<String>>) {
    let mut group = Vec::new();
    for entry in ignore::Walk::new(".").flatten() {
        let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
        if entry.depth() == 0 || is_dir != only_dirs {
            continue;
        }
        let path = entry.path().strip_prefix(".").unwrap_or(entry.path());
        let Some(path) = Path::to_str(path) else {
            continue;
        };
        group.push(path.to_owned());
        if group.len() == 256 && sender.send(std::mem::take(&mut group)).is_err() {
            // The finder is closed.
            return;
        }
    }
    let _ = sender.send(group);
}

struct Finder {
    title: &'static str,
    source: Option<Items>,
    items: Vec<String>,
    query: String,
    pattern: Pattern,
    matcher: Matcher,
    /// Scores and positions of what matches, best first once `sorted`.
    found: Vec<(u32, u32)>,
    /// How many items have been matched.
    matched: usize,
    sorted: bool,
    chosen: usize,
    /// The first item in view.
    first: usize,
    /// When the box was last drawn, and how wide it is inside.
    drawn: Option<(Instant, usize)>,
    /// Enter came before there was anything to choose.
    accept: Option<Instant>,
    /// Rows for items, once drawn.
    rows: usize,
}

enum Done {
    No,
    Accept,
    Cancel,
}

impl Finder {
    fn new(title: &'static str, source: Items, query: &str) -> Self {
        Self {
            title,
            source: Some(source),
            items: Vec::new(),
            query: query.to_owned(),
            pattern: parse(query),
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            found: Vec::new(),
            matched: 0,
            sorted: true,
            chosen: 0,
            first: 0,
            drawn: None,
            accept: None,
            rows: 0,
        }
    }

    fn run(&mut self) -> io::Result<Option<String>> {
        let mut changed = true;
        loop {
            changed |= self.receive();
            let more = self.match_some();
            changed |= !self.sorted;
            // What was typed may not be matched yet, or have nothing to match.
            if self.accept.is_some() && !more && (self.source.is_none() || !self.found.is_empty()) {
                self.sort();
                let found = self.found.get(self.chosen);
                return Ok(found.map(|(_, at)| self.items[*at as usize].clone()));
            }
            // Sorting a long list takes time, so not after every piece.
            let due = !more || self.drawn.is_none_or(|(at, _)| at.elapsed() > FRAME);
            if changed && due && !event::poll(Duration::ZERO)? {
                self.sort();
                self.draw()?;
                changed = false;
            }
            // Keys after Enter are for what comes next, unless this takes long.
            if self.accept.is_some_and(|at| at.elapsed() < PATIENCE) {
                if !more {
                    std::thread::sleep(TICK);
                }
                continue;
            }
            let wait = match (more, &self.source) {
                (true, _) => Duration::ZERO,
                (false, Some(_)) => TICK,
                (false, None) => Duration::from_secs(3600),
            };
            if !event::poll(wait)? {
                continue;
            }
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => match self.key(key) {
                    Done::No => {}
                    Done::Cancel => return Ok(None),
                    Done::Accept => self.accept = Some(Instant::now()),
                },
                Event::Paste(text) => {
                    self.query.push_str(text.lines().next().unwrap_or_default());
                    self.restart();
                }
                Event::Resize(..) => self.resized()?,
                _ => continue,
            }
            changed = true;
        }
    }

    /// Takes the items that have arrived. Returns whether there were any.
    fn receive(&mut self) -> bool {
        let before = self.items.len();
        while let Some(source) = &self.source {
            match source.try_recv() {
                Ok(group) => self.items.extend(group),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.source = None;
                    return true;
                }
            }
            if self.items.len() - before > PIECE {
                break;
            }
        }
        self.items.len() > before
    }

    /// Matches the next piece. Returns whether there is more to do.
    fn match_some(&mut self) -> bool {
        let end = self.items.len().min(self.matched + PIECE);
        let mut buffer = Vec::new();
        for at in self.matched..end {
            let text = Utf32Str::new(&self.items[at], &mut buffer);
            if let Some(score) = self.pattern.score(text, &mut self.matcher) {
                self.found.push((score, at as u32));
                self.sorted = false;
            }
        }
        self.matched = end;
        end < self.items.len()
    }

    fn sort(&mut self) {
        if !self.sorted {
            // Items that match equally well keep their order.
            self.found
                .sort_unstable_by_key(|(score, at)| (std::cmp::Reverse(*score), *at));
            self.sorted = true;
        }
    }

    fn restart(&mut self) {
        self.pattern = parse(&self.query);
        self.found.clear();
        self.matched = 0;
        self.sorted = true;
        self.chosen = 0;
        self.accept = None;
    }

    fn key(&mut self, key: KeyEvent) -> Done {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL) && !alt;
        match key.code {
            KeyCode::Enter => return Done::Accept,
            KeyCode::Esc => return Done::Cancel,
            KeyCode::Char('c' | 'g' | 'd') if ctrl => return Done::Cancel,
            KeyCode::Down | KeyCode::Tab => self.chosen += 1,
            KeyCode::Char('n' | 'j') if ctrl => self.chosen += 1,
            KeyCode::Up | KeyCode::BackTab => self.chosen = self.chosen.saturating_sub(1),
            // Again for an older line.
            KeyCode::Char('r') if ctrl => self.chosen += 1,
            KeyCode::Char('p' | 'k') if ctrl => self.chosen = self.chosen.saturating_sub(1),
            KeyCode::PageDown => self.chosen = self.chosen.saturating_add(self.rows),
            KeyCode::PageUp => self.chosen = self.chosen.saturating_sub(self.rows),
            KeyCode::Home => self.chosen = 0,
            KeyCode::End => self.chosen = usize::MAX,
            KeyCode::Backspace if !ctrl && !alt => {
                self.query.pop();
                self.restart();
            }
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.restart();
            }
            KeyCode::Char('w' | 'h') if ctrl => self.drop_word(),
            KeyCode::Backspace => self.drop_word(),
            KeyCode::Char(c) if !ctrl && !alt => {
                self.query.push(c);
                self.restart();
            }
            _ => {}
        }
        // While items still arrive, the end of the list can move away.
        self.chosen = self.chosen.min(self.found.len().saturating_sub(1));
        Done::No
    }

    fn drop_word(&mut self) {
        let end = self.query.trim_end();
        let start = end.rfind(' ').map_or(0, |at| at + 1);
        self.query.truncate(start);
        self.restart();
    }

    /// Draws a box with the text typed so far, and a part of the list.
    fn draw(&mut self) -> io::Result<()> {
        let (cols, height) = size().unwrap_or((80, 24));
        let height = usize::from(height);
        // Without the last column, as some consoles go to the next row there.
        let width = usize::from(cols).saturating_sub(3).max(8);
        let mut out = Vec::new();
        write!(out, "\x1b[?25l")?;
        if self.rows == 0 {
            // More rows on a tall screen, but a short list gets a small box.
            let most = ROWS.max(height * 2 / 5).min(height.saturating_sub(7));
            let all = if self.source.is_none() {
                self.items.len()
            } else {
                most
            };
            self.rows = all.clamp(3, most.max(3));
            // Make room once, which scrolls if this is the bottom.
            for _ in 0..self.rows + 4 {
                write!(out, "\r\n")?;
            }
            queue!(out, MoveUp(self.rows as u16 + 2))?;
        }
        self.drawn = Some((Instant::now(), width));
        let rows = self.rows;
        self.first = self
            .first
            .min(self.chosen)
            .max((self.chosen + 1).saturating_sub(rows));

        queue!(out, MoveUp(1))?;
        let count = format!("{}/{}", self.found.len(), self.items.len());
        let top = edge(CORNERS[0], CORNERS[1], self.title, &count, width);
        let query = end_of(&self.query, width.saturating_sub(4));
        let used = query.width();
        let hint = if self.query.is_empty() {
            "type to search"
        } else {
            ""
        };
        let hint = &hint[..hint.len().min(width - 4)];
        let gap = width - 2 - used - hint.len();
        write!(
            out,
            "\r{top}\r\n{GREY}│{PLAIN}  {query}{GREY}{hint}{:gap$}│",
            ""
        )?;
        write!(out, "\r\n{}", edge("├", "┤", "", "", width))?;
        let bar = thumb(self.first, rows, self.found.len());
        for row in 0..rows {
            write!(out, "\r\n{GREY}│{PLAIN}")?;
            match self.found.get(self.first + row).copied() {
                Some((_, at)) => {
                    let on = self.first + row == self.chosen;
                    out.extend(self.row(at as usize, on, width).as_bytes());
                }
                None if row == 0 && self.source.is_none() && self.matched == self.items.len() => {
                    let none = &"  nothing matches"[..width.min(17)];
                    write!(out, "{GREY}{none:width$}{PLAIN}")?;
                }
                None => write!(out, "{:width$}", "")?,
            }
            if bar.contains(&row) {
                write!(out, "\x1b[34m┃{PLAIN}\x1b[K")?;
            } else {
                write!(out, "{GREY}│{PLAIN}\x1b[K")?;
            }
        }
        let keys = "↑↓ move   Enter choose   Esc close";
        let bottom = edge(CORNERS[2], CORNERS[3], "", keys, width);
        write!(out, "\r\n{bottom}")?;
        queue!(
            out,
            MoveUp(rows as u16 + 2),
            MoveToColumn(0),
            MoveRight(3 + used as u16)
        )?;
        write!(out, "\x1b[?25h")?;
        let mut terminal = io::stdout();
        terminal.write_all(&out)?;
        terminal.flush()
    }

    /// One item over the whole width, with the letters that match standing
    /// out. The chosen one has its colours the other way round, which can be
    /// seen with any colours the terminal has.
    fn row(&mut self, at: usize, chosen: bool, width: usize) -> String {
        let text = &self.items[at];
        let mut buffer = Vec::new();
        let mut hits = Vec::new();
        let chars = Utf32Str::new(text, &mut buffer);
        self.pattern.indices(chars, &mut self.matcher, &mut hits);
        hits.sort_unstable();
        // The matcher counts whole characters as people see them, which only
        // differs from ours for combined ones. Leave those without colour.
        let simple = chars.len() == text.chars().count();
        let (mark, base, hit) = if chosen {
            ("> ", "\x1b[0;1;34;7m", "\x1b[4m")
        } else {
            ("  ", PLAIN, "\x1b[1;32m")
        };
        let mut out = format!("{base}{mark}");
        let mut used = 2;
        let mut chars = text.chars().enumerate().peekable();
        while let Some((i, c)) = chars.next() {
            let c = if c.is_control() { ' ' } else { c };
            let wide = c.width().unwrap_or(0);
            // The last column is for `…`, unless this is the end.
            let room = width - usize::from(chars.peek().is_some());
            if used + wide > room {
                out.push('…');
                used += 1;
                break;
            }
            used += wide;
            if simple && hits.binary_search(&(i as u32)).is_ok() {
                out += &format!("{hit}{c}{base}");
            } else {
                out.push(c);
            }
        }
        out + &" ".repeat(width.saturating_sub(used)) + PLAIN
    }

    /// The terminal has another size: draw a new box where the old one was.
    fn resized(&mut self) -> io::Result<()> {
        let Some((_, width)) = self.drawn else {
            return Ok(());
        };
        let cols = usize::from(size().unwrap_or((80, 24)).0).max(1);
        // Rows that have become too long now take several.
        let above = (width + 2).div_ceil(cols) + (3 + self.query.width()) / cols;
        let mut out = io::stdout();
        queue!(out, MoveToColumn(0), MoveUp(above as u16))?;
        write!(out, "\x1b[J")?;
        queue!(out, MoveUp(1))?;
        self.rows = 0;
        out.flush()
    }

    /// Leaves the screen as it was, with the cursor where the finder began.
    fn clear(&self) -> io::Result<()> {
        let mut out = io::stdout();
        if self.rows > 0 {
            queue!(out, MoveToColumn(0), MoveUp(1))?;
            write!(out, "\x1b[J")?;
            queue!(out, MoveUp(1))?;
        }
        out.flush()
    }
}

/// The top or bottom of the box, with text in it if there is room.
fn edge(left: &str, right: &str, title: &str, note: &str, width: usize) -> String {
    let pad = |text: &str| match text {
        "" => String::new(),
        _ => format!(" {text} "),
    };
    let (mut title, mut note) = (pad(title), pad(note));
    if title.width() + note.width() + 3 > width {
        note.clear();
    }
    if title.width() + 2 > width {
        title.clear();
    }
    let gap = "─".repeat(width - 2 - title.width() - note.width());
    format!("{GREY}{left}─{PLAIN}\x1b[1m{title}{PLAIN}{GREY}{gap}{note}─{right}{PLAIN}\x1b[K")
}

/// Rows of the scroll bar that show which part of the list is in view.
fn thumb(first: usize, rows: usize, len: usize) -> Range<usize> {
    if len <= rows {
        return 0..0;
    }
    let size = (rows * rows / len).max(1);
    // Rounded, but at the ends only when the list is.
    let (last, free) = (len - rows, rows - size);
    let mut at = (first * free + last / 2) / last;
    if free > 1 && first > 0 && first < last {
        at = at.clamp(1, free - 1);
    }
    at..at + size
}

fn parse(query: &str) -> Pattern {
    Pattern::parse(query, CaseMatching::Smart, Normalization::Smart)
}

/// The end of a text that is too long, which is where the cursor is.
fn end_of(text: &str, width: usize) -> &str {
    let mut used = 0;
    for (at, c) in text.char_indices().rev() {
        used += c.width().unwrap_or(0);
        if used > width {
            return &text[at + c.len_utf8()..];
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best(items: &[&str], query: &str) -> Vec<String> {
        let items = items.iter().map(|item| (*item).to_owned()).collect();
        let mut finder = Finder::new("", from_list(items), query);
        finder.receive();
        while finder.match_some() {}
        finder.sort();
        let found = finder.found.iter();
        found
            .map(|(_, at)| finder.items[*at as usize].clone())
            .collect()
    }

    #[test]
    fn puts_the_best_first() {
        let files = ["src/remain.rs", "docs/man.md", "src/main.rs", "README.md"];
        assert_eq!(best(&files, "main")[0], "src/main.rs");
        assert_eq!(best(&files, "smrs")[0], "src/main.rs");
        assert_eq!(best(&files, "md !docs"), ["README.md"]);
        assert_eq!(best(&files, ""), files);
        assert!(best(&files, "xyz").is_empty());
    }

    #[test]
    fn keeps_up_with_many_items() {
        let items: Vec<String> = (0..20_000).map(|i| format!("dir/file{i}.txt")).collect();
        let mut finder = Finder::new("", from_list(items), "file19999");
        finder.receive();
        let mut pieces = 1;
        while finder.match_some() {
            pieces += 1;
        }
        assert_eq!((pieces, finder.found.len()), (5, 1));
    }

    #[test]
    fn shows_which_part_is_in_view() {
        assert_eq!(thumb(0, 10, 10), 0..0);
        assert_eq!(thumb(0, 10, 20), 0..5);
        assert_eq!(thumb(10, 10, 20), 5..10);
        assert_eq!(thumb(0, 10, 100_000), 0..1);
        assert_eq!(thumb(1, 10, 100_000), 1..2);
        assert_eq!(thumb(99_989, 10, 100_000), 8..9);
        assert_eq!(thumb(99_990, 10, 100_000), 9..10);
    }

    #[test]
    fn rows_fill_the_width() {
        let long = "x".repeat(50);
        let items = [
            "short",
            "exactly 18 columns",
            "wide 漢字漢字漢字漢字",
            &long,
        ];
        let items = items.map(str::to_owned).to_vec();
        let mut finder = Finder::new("", from_list(items), "");
        finder.receive();
        for (at, chosen) in [(0, true), (1, false), (2, true), (3, false)] {
            let row = finder.row(at, chosen, 20);
            let mut shown = String::new();
            for (i, part) in row.split('\x1b').enumerate() {
                shown += if i == 0 {
                    part
                } else {
                    part.split_once('m').expect("a colour").1
                };
            }
            assert_eq!(shown.width(), 20, "{shown}");
            assert_eq!(shown.contains('…'), at > 1, "{shown}");
        }
    }
}
