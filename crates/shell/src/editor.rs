//! Reads a line from the terminal, with editing, suggestions and completion.

use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use crossterm::cursor::{MoveRight, MoveToColumn, MoveUp};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use crossterm::queue;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, size};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::complete::{Completions, Item};
use crate::history::History;
use crate::prompt::Prompt;
use crate::{finder, line};

/// The most rows of a list to show at once.
const LIST_ROWS: usize = 10;
/// For text that was not typed: the usual colour, but faint and in italics.
/// How well the terminal's grey can be read differs too much between themes.
const HINT: &str = "\x1b[2;3m";
/// How often to look whether something has arrived that is found elsewhere.
const TICK: Duration = Duration::from_millis(5);
/// How long Tab waits before the user can go on typing without its answer.
/// Shorter than anyone can notice, and nearly always enough.
const PATIENCE: Duration = Duration::from_millis(50);

pub enum Read {
    Line(String),
    /// Ctrl+C.
    Cancelled,
    /// Ctrl+D on an empty line.
    End,
    /// Alt+C: go to a directory, and keep the line.
    Go(String, String),
}

/// What the editor asks the rest of the shell.
pub trait Helper {
    /// Looks for completions of a line that ends at the cursor, elsewhere.
    fn complete(&mut self, line: &str) -> Receiver<Completions>;
    fn is_incomplete(&self, line: &str) -> bool;
    /// Called for each character typed, to get ready for what comes next.
    fn typed(&mut self, line: &str);
    /// Lets the user change the line in their editor.
    fn edit(&mut self, line: &str) -> Result<String, String>;
}

struct List {
    items: Vec<Item>,
    chosen: Option<usize>,
    /// The line before anything was chosen, and the part to replace.
    before: String,
    start: usize,
    end: usize,
}

pub struct Editor<'a> {
    prompt: &'a mut Prompt,
    history: &'a mut History,
    line: String,
    /// The cursor, as a byte position.
    at: usize,
    list: Option<List>,
    /// Completions for the line as it is, on a drive that is slow.
    pending: Option<Receiver<Completions>>,
    /// Position in the history, and the text it was entered with.
    past: Option<(usize, String)>,
    killed: String,
    /// The cursor's row on screen, counted from the title.
    row: usize,
    /// Off for the last drawing, which stays on screen.
    suggest: bool,
}

/// `line` is what to start with.
pub fn read(
    prompt: &mut Prompt,
    history: &mut History,
    helper: &mut dyn Helper,
    line: String,
) -> io::Result<Read> {
    let mut editor = Editor {
        prompt,
        history,
        at: line.len(),
        line,
        list: None,
        pending: None,
        past: None,
        killed: String::new(),
        row: 0,
        suggest: true,
    };
    enable_raw_mode()?;
    let mut out = io::stdout();
    queue!(out, EnableBracketedPaste)?;
    let result = editor.run(helper);
    queue!(out, DisableBracketedPaste)?;
    out.flush()?;
    disable_raw_mode()?;
    result
}

enum Done {
    No,
    Accept,
    Cancel,
    End,
    Go(String),
}

impl Editor<'_> {
    fn run(&mut self, helper: &mut dyn Helper) -> io::Result<Read> {
        self.draw()?;
        let mut changed = false;
        loop {
            // Draw once for keys that arrive together.
            if changed && !event::poll(Duration::ZERO)? {
                self.draw()?;
                changed = false;
            }
            // Only look for these while there is one to wait for.
            let coming = self.history.is_coming() && self.past.is_none();
            let waiting = self.prompt.is_waiting() || self.pending.is_some() || coming;
            if waiting && !event::poll(TICK)? {
                changed = self.prompt.update();
                if coming {
                    self.history.receive(Duration::ZERO);
                    changed |= !self.history.is_coming() && !self.line.is_empty();
                }
                changed |= self.finish_completing();
                continue;
            }
            let done = match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key, helper)?,
                Event::Paste(text) => {
                    self.pending = None;
                    self.close_list();
                    // Terminals send new lines as carriage returns.
                    self.insert(&text.replace("\r\n", "\n").replace('\r', "\n"));
                    Done::No
                }
                Event::Resize(..) => {
                    // The terminal has moved the text, so find the cursor.
                    self.row = self.layout(size_now().0).cursor.0;
                    Done::No
                }
                // Windows also reports when a key is let go.
                _ => continue,
            };
            let read = match done {
                Done::No => {
                    changed = true;
                    continue;
                }
                Done::Accept => Read::Line(self.line.clone()),
                Done::Cancel => Read::Cancelled,
                Done::End => Read::End,
                Done::Go(dir) => {
                    // The next prompt takes the place of this one.
                    let mut out = io::stdout();
                    queue!(out, MoveUp(self.row as u16), MoveToColumn(0))?;
                    out.write_all(b"\x1b[J")?;
                    return Ok(Read::Go(dir, self.line.clone()));
                }
            };
            self.list = None;
            self.suggest = false;
            self.at = self.line.len();
            self.draw()?;
            let mut out = io::stdout();
            if matches!(read, Read::Cancelled) {
                out.write_all(b"^C")?;
            }
            out.write_all(b"\r\n")?;
            return Ok(read);
        }
    }

    fn key(&mut self, key: KeyEvent, helper: &mut dyn Helper) -> io::Result<Done> {
        let mods = key.modifiers;
        let alt = mods.contains(KeyModifiers::ALT);
        // AltGr arrives as Ctrl+Alt on Windows, and types a character.
        let ctrl = mods.contains(KeyModifiers::CONTROL) && !alt;
        let word = ctrl || alt;
        let listed = self.list.is_some();
        // The line is about to change, so the answer would no longer fit.
        if key.code != KeyCode::Tab {
            self.pending = None;
        }
        // Keys that look at earlier lines, just after the start.
        if self.past.is_none() && (matches!(key.code, KeyCode::Up | KeyCode::Down) || ctrl) {
            self.history.receive(PATIENCE);
        }
        match key.code {
            KeyCode::Char('c') if ctrl => return Ok(Done::Cancel),
            KeyCode::Char('d') if ctrl && self.line.is_empty() => return Ok(Done::End),
            KeyCode::Tab => {
                match &self.list {
                    Some(_) => self.choose(1),
                    // Pressed again out of impatience.
                    None if self.pending.is_some() => {}
                    None => self.complete(helper),
                }
                return Ok(Done::No);
            }
            KeyCode::BackTab if listed => self.choose(-1),
            KeyCode::Up if listed => self.choose(-(self.columns() as isize)),
            KeyCode::Down if listed => self.choose(self.columns() as isize),
            KeyCode::Left if listed && self.columns() > 1 => self.choose(-1),
            KeyCode::Right if listed && self.columns() > 1 => self.choose(1),
            KeyCode::Char('p') if ctrl && listed => self.choose(-1),
            KeyCode::Char('n') if ctrl && listed => self.choose(1),
            KeyCode::Char('r') if ctrl => {
                self.close_list();
                self.find_line()?;
            }
            KeyCode::Char('t') if ctrl => {
                self.close_list();
                if let Some(path) = finder::choose("Files", finder::files(false), "")? {
                    let quote = line::partial(&self.line[..self.at]).quote;
                    let path = line::escape(&path, quote);
                    self.insert(path.trim_start_matches(['"', '\'']));
                    self.insert(" ");
                }
            }
            KeyCode::Char('c') if alt => {
                self.close_list();
                if let Some(dir) = finder::choose("Directories", finder::files(true), "")? {
                    return Ok(Done::Go(dir));
                }
            }
            KeyCode::Char('e' | 'v') if alt => {
                self.close_list();
                self.open_editor(helper)?;
            }
            KeyCode::Esc if listed => {
                if let Some(list) = self.list.take() {
                    self.line = list.before;
                    self.at = list.end;
                }
            }
            KeyCode::Enter if listed => {
                let chosen = self.list.as_ref().is_some_and(|list| list.chosen.is_some());
                self.close_list();
                if !chosen {
                    return Ok(self.enter(helper));
                }
            }
            _ => {
                self.close_list();
                let before = self.line.len();
                let done = self.edit(key, ctrl, alt, word, helper);
                if self.line.len() > before {
                    helper.typed(&self.line[..self.at]);
                }
                return Ok(done);
            }
        }
        Ok(Done::No)
    }

    fn edit(
        &mut self,
        key: KeyEvent,
        ctrl: bool,
        alt: bool,
        word: bool,
        helper: &mut dyn Helper,
    ) -> Done {
        let past = self.past.take();
        match key.code {
            KeyCode::Enter if alt => self.insert("\n"),
            KeyCode::Enter => return self.enter(helper),
            KeyCode::Char('j' | 'm') if ctrl => return self.enter(helper),
            KeyCode::Up => self.older(past),
            KeyCode::Char('p') if ctrl => self.older(past),
            KeyCode::Down => self.newer(past),
            KeyCode::Char('n') if ctrl => self.newer(past),
            KeyCode::Right | KeyCode::Char('f') if word && (alt || key.code == KeyCode::Right) => {
                if self.at == self.line.len() {
                    self.take_suggestion(true);
                } else {
                    self.at = self.word_right();
                }
            }
            KeyCode::Right | KeyCode::End if self.at == self.line.len() => {
                self.take_suggestion(false)
            }
            KeyCode::Char('e' | 'f') if ctrl && self.at == self.line.len() => {
                self.take_suggestion(false)
            }
            KeyCode::Left if word => self.at = self.word_left(),
            KeyCode::Char('b') if alt => self.at = self.word_left(),
            KeyCode::Left => self.at = self.left(),
            KeyCode::Char('b') if ctrl => self.at = self.left(),
            KeyCode::Right => self.at = self.right(),
            KeyCode::Char('f') if ctrl => self.at = self.right(),
            KeyCode::Home => self.at = 0,
            KeyCode::Char('a') if ctrl => self.at = 0,
            KeyCode::End => self.at = self.line.len(),
            KeyCode::Char('e') if ctrl => self.at = self.line.len(),
            KeyCode::Backspace if word => self.kill(self.word_left(), self.at),
            KeyCode::Char('w' | 'h') if ctrl => self.kill(self.word_left(), self.at),
            KeyCode::Backspace => {
                let from = self.left();
                self.line.drain(from..self.at);
                self.at = from;
            }
            KeyCode::Delete if word => self.kill(self.at, self.word_right()),
            KeyCode::Char('d') if alt => self.kill(self.at, self.word_right()),
            KeyCode::Delete => drop(self.line.drain(self.at..self.right())),
            KeyCode::Char('d') if ctrl => drop(self.line.drain(self.at..self.right())),
            KeyCode::Char('u') if ctrl => self.kill(0, self.at),
            KeyCode::Char('k') if ctrl => self.kill(self.at, self.line.len()),
            KeyCode::Char('y') if ctrl => self.insert(&self.killed.clone()),
            KeyCode::Char('l') if ctrl => {
                let _ = io::stdout().write_all(b"\x1b[H\x1b[2J");
                self.row = 0;
            }
            KeyCode::Char(c)
                if !ctrl && (!alt || key.modifiers.contains(KeyModifiers::CONTROL)) =>
            {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Done::No
    }

    fn enter(&mut self, helper: &mut dyn Helper) -> Done {
        // Without a line there is nothing to continue: give a new prompt.
        if !self.line.trim().is_empty() && helper.is_incomplete(&self.line) {
            self.at = self.line.len();
            self.insert("\n");
            return Done::No;
        }
        Done::Accept
    }

    fn insert(&mut self, text: &str) {
        self.line.insert_str(self.at, text);
        self.at += text.len();
    }

    fn kill(&mut self, from: usize, to: usize) {
        self.killed = self.line.drain(from..to).collect();
        self.at = from;
    }

    fn left(&self) -> usize {
        let before = self.line[..self.at].char_indices();
        // Skip marks that combine with the character before them.
        let mut found = before.rev().skip_while(|(_, c)| c.width() == Some(0));
        found.next().map_or(0, |(at, _)| at)
    }

    fn right(&self) -> usize {
        let mut after = self.line[self.at..].char_indices().skip(1);
        let next = after.find(|(_, c)| c.width() != Some(0));
        next.map_or(self.line.len(), |(at, _)| self.at + at)
    }

    fn word_left(&self) -> usize {
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let before = self.line[..self.at].trim_end_matches(|c| !is_word(c));
        before.trim_end_matches(is_word).len()
    }

    fn word_right(&self) -> usize {
        self.at + word_end(&self.line[self.at..])
    }

    // History

    fn suggestion(&self) -> &str {
        let usable = self.suggest
            && self.at == self.line.len()
            && self.list.is_none()
            && self.past.is_none();
        let found = self.history.suggest(&self.line).filter(|_| usable);
        found.map_or("", |entry| &entry[self.line.len()..])
    }

    fn take_suggestion(&mut self, one_word: bool) {
        let more = self.suggestion();
        let end = if one_word { word_end(more) } else { more.len() };
        let more = more[..end].to_owned();
        self.insert(&more);
    }

    fn older(&mut self, past: Option<(usize, String)>) {
        let entries = self.history.entries();
        let (at, text) = past.unwrap_or_else(|| (entries.len(), self.line.clone()));
        let found = entries[..at]
            .iter()
            .rposition(|entry| entry.starts_with(&text) && *entry != text);
        if let Some(found) = found {
            self.line.clone_from(&entries[found]);
        }
        self.past = Some((found.unwrap_or(at), text));
        self.at = self.line.len();
    }

    fn newer(&mut self, past: Option<(usize, String)>) {
        let Some((at, text)) = past else { return };
        let entries = self.history.entries();
        let after = entries.iter().enumerate().skip(at + 1);
        let found = after
            .into_iter()
            .find(|(_, entry)| entry.starts_with(&text) && **entry != text);
        match found {
            Some((found, entry)) => {
                self.line.clone_from(entry);
                self.past = Some((found, text));
            }
            None => self.line = text,
        }
        self.at = self.line.len();
    }

    fn find_line(&mut self) -> io::Result<()> {
        let recent = self.history.entries().iter().rev().cloned();
        let items = finder::from_list(recent.collect());
        if let Some(line) = finder::choose("History", items, &self.line)? {
            self.line = line;
            self.at = self.line.len();
        }
        Ok(())
    }

    fn open_editor(&mut self, helper: &mut dyn Helper) -> io::Result<()> {
        let mut out = io::stdout();
        queue!(out, DisableBracketedPaste)?;
        out.flush()?;
        disable_raw_mode()?;
        let changed = helper.edit(&self.line);
        enable_raw_mode()?;
        queue!(out, EnableBracketedPaste)?;
        match changed {
            Ok(line) => {
                self.line = line;
                self.at = self.line.len();
            }
            Err(message) => {
                // Below the line, which is then drawn again after it.
                write!(out, "\r\n\x1b[Jerror: {message}\r\n")?;
                self.row = 0;
            }
        }
        out.flush()
    }

    // Completion

    fn complete(&mut self, helper: &mut dyn Helper) {
        let answer = helper.complete(&self.line[..self.at]);
        match answer.recv_timeout(PATIENCE) {
            Ok(found) => self.show(found),
            Err(RecvTimeoutError::Timeout) => self.pending = Some(answer),
            Err(RecvTimeoutError::Disconnected) => {}
        }
    }

    /// Returns whether there is something new to draw.
    fn finish_completing(&mut self) -> bool {
        let Some(pending) = &self.pending else {
            return false;
        };
        let answer = pending.try_recv();
        if matches!(answer, Err(TryRecvError::Empty)) {
            return false;
        }
        self.pending = None;
        answer.map(|found| self.show(found)).is_ok()
    }

    fn show(&mut self, found: Completions) {
        let Completions { start, items } = found;
        if let [item] = items.as_slice() {
            let space = if item.open { "" } else { " " };
            let text = format!("{}{space}", item.text);
            // Do not add a second space.
            let end = self.at + usize::from(self.line[self.at..].starts_with(' ') && !item.open);
            self.line.replace_range(start..end, &text);
            self.at = start + text.len();
            return;
        }
        let Some(first) = items.first() else { return };
        // Type what all of them have in common.
        let common = items.iter().fold(first.text.as_str(), |common, item| {
            let same = common
                .chars()
                .zip(item.text.chars())
                .take_while(|(a, b)| a == b);
            &common[..same.map(|(a, _)| a.len_utf8()).sum()]
        });
        let typed = &self.line[start..self.at];
        if common.len() > typed.len() && common.to_lowercase().starts_with(&typed.to_lowercase()) {
            let end = start + common.len();
            let common = common.to_owned();
            self.line.replace_range(start..self.at, &common);
            self.at = end;
        }
        self.list = Some(List {
            items,
            chosen: None,
            before: self.line.clone(),
            start,
            end: self.at,
        });
    }

    fn choose(&mut self, by: isize) {
        let Some(list) = &mut self.list else { return };
        if list.items.is_empty() {
            return;
        }
        let len = list.items.len() as isize;
        let next = match list.chosen {
            None if by > 0 => 0,
            None => len - 1,
            Some(at) if by.abs() == 1 => (at as isize + by).rem_euclid(len),
            // Moving by rows stops at the edges.
            Some(at) => {
                let next = at as isize + by;
                if (0..len).contains(&next) {
                    next
                } else {
                    at as isize
                }
            }
        } as usize;
        list.chosen = Some(next);
        let text = &list.items[next].text;
        self.line = [&list.before[..list.start], text, &list.before[list.end..]].concat();
        self.at = list.start + text.len();
    }

    /// Keeps what was chosen.
    fn close_list(&mut self) {
        let Some(list) = self.list.take() else { return };
        let chosen = list.chosen.map(|at| &list.items[at]);
        if chosen.is_some_and(|item| !item.open) && !self.line[self.at..].starts_with(' ') {
            self.insert(" ");
        }
    }

    /// Columns of the list: one if there are descriptions.
    fn columns(&self) -> usize {
        let Some(list) = &self.list else { return 1 };
        if list.items.iter().any(|item| !item.help.is_empty()) {
            return 1;
        }
        (size_now().0 / (self.label_width() + 2)).max(1)
    }

    fn label_width(&self) -> usize {
        let items = self.list.iter().flat_map(|list| &list.items);
        items.map(|item| item.label.width()).max().unwrap_or(0)
    }

    // Drawing

    fn layout(&self, width: usize) -> Layout {
        let mut layout = Layout {
            text: String::new(),
            row: usize::from(self.prompt.has_title()),
            col: self.prompt.mark().1,
            cursor: (0, 0),
            width,
        };
        layout.push(&self.line[..self.at]);
        layout.cursor = (layout.row, layout.col);
        layout.push(&self.line[self.at..]);
        layout
    }

    fn draw(&mut self) -> io::Result<()> {
        let (width, height) = size_now();
        let mut layout = self.layout(width);
        let suggestion = self.suggestion();
        if !suggestion.is_empty() {
            layout.text.push_str(HINT);
            // More than one row of it would push the prompt around.
            let room = width.saturating_sub(layout.col + 1);
            let first = suggestion.lines().next().unwrap_or_default();
            layout.push(&cut(first, room));
            layout.text.push_str("\x1b[0m");
        }
        // Rows are written over and not cleared first, so nothing flickers.
        // Terminals that know 2026 also show it all in one go.
        let mut out = Vec::new();
        write!(out, "\x1b[?2026h\x1b[?25l")?;
        if self.row > 0 {
            queue!(out, MoveUp(self.row as u16))?;
        }
        write!(out, "\r")?;
        if self.prompt.has_title() {
            write!(out, "{}\x1b[K\r\n", self.prompt.title(width))?;
        }
        write!(out, "{}{}", self.prompt.mark().0, layout.text)?;
        let mut end = layout.row;
        for row in self.list_rows(width, height.saturating_sub(layout.row + 2)) {
            write!(out, "\x1b[K\r\n{row}")?;
            end += 1;
        }
        write!(out, "\x1b[J")?;
        let (row, col) = layout.cursor;
        if end > row {
            queue!(out, MoveUp((end - row) as u16))?;
        }
        queue!(out, MoveToColumn(0))?;
        if col > 0 {
            queue!(out, MoveRight(col as u16))?;
        }
        write!(out, "\x1b[?25h\x1b[?2026l")?;
        self.row = row;
        let mut terminal = io::stdout();
        terminal.write_all(&out)?;
        terminal.flush()
    }

    fn list_rows(&self, width: usize, room: usize) -> Vec<String> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        if list.items.is_empty() {
            return vec!["\x1b[90mnothing found\x1b[0m".to_owned()];
        }
        let columns = self.columns();
        let label = self.label_width();
        let total = list.items.len().div_ceil(columns);
        let shown = total.min(LIST_ROWS).min(room.saturating_sub(1).max(1));
        // Scroll so that the chosen item is in view.
        let chosen = list.chosen.unwrap_or(0) / columns;
        let first = chosen.saturating_sub(shown - 1);
        let mut rows = Vec::new();
        for row in first..first + shown {
            let mut text = String::new();
            for at in (row * columns..list.items.len()).take(columns) {
                let item = &list.items[at];
                let (on, off) = if list.chosen == Some(at) {
                    ("\x1b[7m", "\x1b[0m")
                } else {
                    ("", "")
                };
                // The last column stays free, so that rows never wrap.
                let name = cut(&item.label, width.saturating_sub(1));
                let used = name.width();
                text += &format!("{on}{name}{off}");
                let left = width.saturating_sub(label.max(used) + 3);
                if columns > 1 {
                    text += &" ".repeat(label + 2 - used);
                } else if !item.help.is_empty() && left > 10 {
                    let pad = " ".repeat(label + 2 - used.min(label));
                    text += &format!("{pad}\x1b[90m{}\x1b[0m", cut(&item.help, left));
                }
            }
            rows.push(text.trim_end().to_owned());
        }
        if total > shown {
            rows.push(format!("\x1b[90m{} in total\x1b[0m", list.items.len()));
        }
        rows
    }
}

/// Text broken into rows the way the terminal shows it.
struct Layout {
    text: String,
    row: usize,
    col: usize,
    cursor: (usize, usize),
    width: usize,
}

impl Layout {
    fn push(&mut self, text: &str) {
        for c in text.chars() {
            if c == '\n' {
                self.text.push_str("\x1b[K\r\n  ");
                self.row += 1;
                self.col = 2;
                continue;
            }
            // Show what cannot be typed as one safe character.
            let c = if c.is_control() { '?' } else { c };
            let width = c.width().unwrap_or(0);
            if self.col + width > self.width {
                self.wrap();
            }
            self.text.push(c);
            self.col += width;
            if self.col >= self.width {
                self.wrap();
            }
        }
    }

    fn wrap(&mut self) {
        self.text.push_str("\x1b[K\r\n");
        self.row += 1;
        self.col = 0;
    }
}

fn size_now() -> (usize, usize) {
    let (cols, rows) = size().unwrap_or((80, 24));
    // The last column stays free: some Windows consoles go to the next row as
    // soon as it is used, and other terminals only with the next character.
    let cols = usize::from(cols).saturating_sub(1);
    (cols.max(4), usize::from(rows).max(3))
}

/// Shortens text to fit in some columns, without control characters.
fn cut(text: &str, width: usize) -> String {
    let safe = |c: char| if c.is_control() { ' ' } else { c };
    if text.width() <= width {
        return text.chars().map(safe).collect();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars().map(safe) {
        used += c.width().unwrap_or(0);
        if used + 1 > width {
            break;
        }
        out.push(c);
    }
    out + if width > 0 { "…" } else { "" }
}

/// The end of the first word.
fn word_end(text: &str) -> usize {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = text.find(is_word).unwrap_or(text.len());
    let end = text[start..].find(|c| !is_word(c));
    end.map_or(text.len(), |end| start + end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_rows_like_a_terminal() {
        let mut layout = Layout {
            text: String::new(),
            row: 0,
            col: 2,
            cursor: (0, 0),
            width: 5,
        };
        layout.push("abc");
        assert_eq!((layout.row, layout.col), (1, 0));
        layout.push("abcd漢");
        assert_eq!((layout.row, layout.col), (2, 2));
        layout.push("\nx");
        assert_eq!((layout.row, layout.col), (3, 3));
    }

    #[test]
    fn cuts_to_width() {
        assert_eq!(cut("hello", 5), "hello");
        assert_eq!(cut("hello!", 5), "hell…");
        assert_eq!(cut("漢字漢", 4), "漢…");
    }
}
