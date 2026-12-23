//! A fuzzy finder: type a few letters, and the best matches come first.
//!
//! It has a fixed number of rows, so nothing moves while results arrive. Keys
//! always come before matching: with many items, that is done in pieces, and
//! starts over as soon as something is typed.

use std::io::{self, BufRead, Write};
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

/// Rows for items, on a screen that has room.
const ROWS: usize = 12;
/// Items to match before looking for keys again. Takes about a millisecond.
const PIECE: usize = 4000;
/// How often to look for new items while nothing is typed.
const TICK: Duration = Duration::from_millis(4);

/// How long keys wait after Enter for something to match.
const PATIENCE: Duration = Duration::from_secs(1);

/// Items that arrive in groups.
pub type Items = Receiver<Vec<String>>;

/// Lets the user choose one item. `None` if they press Escape.
pub fn choose(items: Items, query: &str) -> io::Result<Option<String>> {
    let mut finder = Finder::new(items, query);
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
    /// Enter came before there was anything to choose.
    accept: Option<Instant>,
    /// Rows that are ours, once drawn.
    rows: usize,
}

enum Done {
    No,
    Accept,
    Cancel,
}

impl Finder {
    fn new(source: Items, query: &str) -> Self {
        Self {
            source: Some(source),
            items: Vec::new(),
            query: query.to_owned(),
            pattern: parse(query),
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            found: Vec::new(),
            matched: 0,
            sorted: true,
            chosen: 0,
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
            // Draw when everything is matched, or a first screen is.
            if changed && !event::poll(Duration::ZERO)? {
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
                Event::Resize(..) => {}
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
            KeyCode::PageDown => self.chosen += ROWS,
            KeyCode::PageUp => self.chosen = self.chosen.saturating_sub(ROWS),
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

    fn draw(&mut self) -> io::Result<()> {
        let (cols, height) = size().unwrap_or((80, 24));
        let width = usize::from(cols).saturating_sub(1).max(4);
        let mut out = Vec::new();
        write!(out, "\x1b[?25l")?;
        if self.rows == 0 {
            // Make room once, which scrolls if this is the bottom.
            self.rows = ROWS.min(usize::from(height).saturating_sub(3)).max(1);
            for _ in 0..=self.rows {
                write!(out, "\r\n")?;
            }
            queue!(out, MoveUp(self.rows as u16))?;
        }
        let count = format!("{}/{}", self.found.len(), self.items.len());
        let query = end_of(&self.query, width.saturating_sub(count.len() + 4));
        let used = 2 + query.width();
        let gap = width.saturating_sub(used + count.len());
        write!(
            out,
            "\r\x1b[1;34m>\x1b[0m {query}{:gap$}\x1b[90m{count}\x1b[0m\x1b[K",
            ""
        )?;
        let first = self.chosen.saturating_sub(self.rows - 1);
        for row in 0..self.rows {
            write!(out, "\r\n")?;
            if let Some((_, at)) = self.found.get(first + row).copied() {
                let on = first + row == self.chosen;
                out.extend(self.row(at as usize, on, width).as_bytes());
            }
            write!(out, "\x1b[K")?;
        }
        queue!(
            out,
            MoveUp(self.rows as u16),
            MoveToColumn(0),
            MoveRight(used as u16)
        )?;
        write!(out, "\x1b[?25h")?;
        let mut terminal = io::stdout();
        terminal.write_all(&out)?;
        terminal.flush()
    }

    /// One item, with the letters that match in colour.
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
        let (mark, base) = if chosen {
            ("\x1b[1;34m>\x1b[0m ", "1")
        } else {
            ("  ", "0")
        };
        let mut out = format!("{mark}\x1b[{base}m");
        let mut used = 2;
        for (i, c) in text.chars().enumerate() {
            let c = if c.is_control() { ' ' } else { c };
            used += c.width().unwrap_or(0);
            if used >= width {
                out.push('…');
                break;
            }
            if simple && hits.binary_search(&(i as u32)).is_ok() {
                out += &format!("\x1b[32m{c}\x1b[0;{base}m");
            } else {
                out.push(c);
            }
        }
        out + "\x1b[0m"
    }

    /// Leaves the screen as it was, with the cursor where the finder began.
    fn clear(&self) -> io::Result<()> {
        let mut out = io::stdout();
        if self.rows > 0 {
            queue!(out, MoveToColumn(0))?;
            write!(out, "\x1b[J")?;
            queue!(out, MoveUp(1))?;
        }
        out.flush()
    }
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
        let mut finder = Finder::new(from_list(items), query);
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
        let mut finder = Finder::new(from_list(items), "file19999");
        finder.receive();
        let mut pieces = 1;
        while finder.match_some() {
            pieces += 1;
        }
        assert_eq!((pieces, finder.found.len()), (5, 1));
    }
}
