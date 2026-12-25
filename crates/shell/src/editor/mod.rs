//! Reads a line from the terminal, with editing, suggestions and completion.

mod drawing;
mod editing;
mod listing;

use std::io::{self, Write};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use crossterm::cursor::{MoveToColumn, MoveUp};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use crossterm::queue;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};

use crate::complete::Completions;
use crate::highlight::Change;
use crate::history::History;
use crate::prompt::Prompt;
use crate::{finder, items, line};
use listing::List;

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
    /// The colours of a line. `ended` if nothing more will be typed.
    fn colours(&self, line: &str, ended: bool) -> Vec<Change>;
    /// Lets the user change the line in their editor.
    fn edit(&mut self, line: &str) -> Result<String, String>;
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
    /// The widths of the rows above it, as they were drawn.
    titles: Vec<usize>,
    /// Whether the terminal has moved the text since then.
    moved: bool,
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
        titles: Vec::new(),
        moved: false,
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
        self.draw(helper)?;
        let mut changed = false;
        loop {
            // Draw once for keys that arrive together.
            if changed && !event::poll(Duration::ZERO)? {
                self.draw(helper)?;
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
                    self.find_row();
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
            self.prompt.accept();
            self.draw(helper)?;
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
                if let Some(path) = finder::choose("Files", items::files(false), "")? {
                    let quote = line::partial(&self.line[..self.at]).quote;
                    let path = line::escape(&path, quote);
                    self.insert(path.trim_start_matches(['"', '\'']));
                    self.insert(" ");
                }
            }
            KeyCode::Char('c') if alt => {
                self.close_list();
                if let Some(dir) = finder::choose("Directories", items::files(true), "")? {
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

    fn enter(&mut self, helper: &mut dyn Helper) -> Done {
        // Without a line there is nothing to continue: give a new prompt.
        if !self.line.trim().is_empty() && helper.is_incomplete(&self.line) {
            self.at = self.line.len();
            self.insert("\n");
            return Done::No;
        }
        Done::Accept
    }

    // History

    fn find_line(&mut self) -> io::Result<()> {
        let recent = self.history.entries().iter().rev().cloned();
        let items = items::from_list(recent.collect());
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

    // Drawing
}
