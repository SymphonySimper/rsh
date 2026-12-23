//! What sits between a program's virtual screen and the real one.

use std::io::{self, Write};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard};

/// Puts the real terminal back to normal after a program changed it: no mouse,
/// paste marks, scroll region or colours, and a visible cursor. Resetting the
/// scroll region moves the cursor, so that is saved and restored around it.
const RESET: &str = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>\x1b[0m\x1b7\x1b[r\x1b8\x1b[?25h";

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
}

impl Size {
    /// The size of the real terminal.
    pub fn current() -> Self {
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        Self {
            rows: rows.max(1),
            cols: cols.max(1),
        }
    }

    fn split(self) -> (NonZeroU16, NonZeroU16) {
        let at_least_one = |n| NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN);
        (at_least_one(self.rows), at_least_one(self.cols))
    }
}

/// A program's screen, kept up to date whether or not anyone is looking.
pub struct Screen {
    parser: vt100::Parser,
    queries: Queries,
    /// Whether output also goes to the real terminal.
    pub attached: bool,
}

/// The screen, shared by the thread that reads output and the one that types.
pub type Shared = Arc<Mutex<Screen>>;

pub fn lock(screen: &Shared) -> MutexGuard<'_, Screen> {
    // A panic elsewhere leaves the screen usable, if a little out of date.
    screen
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Screen {
    pub fn new(size: Size, cursor: (u16, u16)) -> Self {
        let (rows, cols) = size.split();
        let mut parser = vt100::Parser::new(rows, cols, 0);
        parser.process(format!("\x1b[{};{}H", cursor.0 + 1, cursor.1 + 1).as_bytes());
        Self {
            parser,
            queries: Queries::default(),
            attached: true,
        }
    }

    /// Handles output from the program. Returns what to send back to it.
    pub fn output(&mut self, bytes: &[u8]) -> io::Result<Vec<u8>> {
        let mut show = Vec::with_capacity(bytes.len());
        let mut reply = Vec::new();
        for &byte in bytes {
            match self.queries.next(byte, &mut show) {
                Some(Query::Cursor) => {
                    self.parser.process(&show);
                    self.show(&show)?;
                    show.clear();
                    let (row, col) = self.parser.screen().cursor_position();
                    write!(reply, "\x1b[{};{}R", row + 1, col + 1)?;
                }
                Some(Query::Status) => reply.extend(b"\x1b[0n"),
                Some(Query::Device) => reply.extend(b"\x1b[?62;22c"),
                None => {}
            }
        }
        self.parser.process(&show);
        self.show(&show)?;
        Ok(reply)
    }

    fn show(&self, bytes: &[u8]) -> io::Result<()> {
        if !self.attached || bytes.is_empty() {
            return Ok(());
        }
        let mut out = io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    pub fn resize(&mut self, size: Size) {
        let (rows, cols) = size.split();
        self.parser.set_size(rows, cols);
    }

    pub fn application_cursor(&self) -> bool {
        self.parser.screen().application_cursor()
    }

    pub fn bracketed_paste(&self) -> bool {
        self.parser.screen().bracketed_paste()
    }

    pub fn attach(&mut self) -> io::Result<()> {
        self.attached = true;
        let screen = self.parser.screen();
        let mut out = io::stdout().lock();
        if screen.alternate_screen() {
            out.write_all(b"\x1b[?1049h")?;
        } else {
            // Scroll what is there out of sight instead of erasing it.
            let rows = screen.size().0.get();
            out.write_all("\n".repeat(rows.into()).as_bytes())?;
        }
        out.write_all(screen.state_formatted().as_bytes())?;
        out.flush()
    }

    pub fn detach(&mut self) -> io::Result<()> {
        self.attached = false;
        let mut out = io::stdout().lock();
        out.write_all(RESET.as_bytes())?;
        // Leaving it when not in it would move the cursor.
        if self.parser.screen().alternate_screen() {
            out.write_all(b"\x1b[?1049l")?;
        }
        out.flush()
    }
}

/// Questions that a program asks its terminal.
#[derive(Debug, PartialEq, Eq)]
enum Query {
    Cursor,
    Status,
    Device,
}

/// Removes questions from output, so that the real terminal does not answer
/// them as if someone had typed. Also hides Windows' own input mode, as keys
/// are sent to programs in the ordinary way.
#[derive(Default)]
struct Queries {
    held: Vec<u8>,
}

impl Queries {
    fn next(&mut self, byte: u8, show: &mut Vec<u8>) -> Option<Query> {
        match (self.held.as_slice(), byte) {
            ([], 0x1b) => self.held.push(byte),
            ([], _) => show.push(byte),
            ([0x1b], b'[') => self.held.push(byte),
            // Parameters of a sequence, up to a length no question reaches.
            ([0x1b, b'[', ..], b'0'..=b'?') if self.held.len() < 16 => self.held.push(byte),
            _ => {
                self.held.push(byte);
                let query = match self.held.as_slice() {
                    b"\x1b[6n" => Some(Query::Cursor),
                    b"\x1b[5n" => Some(Query::Status),
                    b"\x1b[c" | b"\x1b[0c" => Some(Query::Device),
                    b"\x1b[?9001h" | b"\x1b[?9001l" => None,
                    _ => {
                        // A new sequence can start in the middle of another.
                        let again = byte == 0x1b;
                        if again {
                            self.held.pop();
                        }
                        show.append(&mut self.held);
                        if again {
                            self.held.push(byte);
                        }
                        return None;
                    }
                };
                self.held.clear();
                return query;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(text: &str) -> (String, Vec<Query>) {
        let mut queries = Queries::default();
        let mut show = Vec::new();
        let found = text.bytes().filter_map(|b| queries.next(b, &mut show));
        let found = found.collect();
        (String::from_utf8(show).expect("text"), found)
    }

    #[test]
    fn removes_questions_only() {
        assert_eq!(filter("a\x1b[6nb"), ("ab".into(), vec![Query::Cursor]));
        assert_eq!(
            filter("\x1b[c\x1b[1;2H"),
            ("\x1b[1;2H".into(), vec![Query::Device])
        );
        assert_eq!(filter("\x1b[?9001hx").0, "x");
        assert_eq!(
            filter("\x1b\x1b[31mé\x1b]0;t\x07").0,
            "\x1b\x1b[31mé\x1b]0;t\x07"
        );
    }

    #[test]
    fn answers_with_the_cursor_position() {
        let mut screen = Screen::new(Size { rows: 10, cols: 20 }, (4, 0));
        screen.attached = false;
        let reply = screen.output(b"abc\x1b[6n").expect("no output");
        assert_eq!(reply, b"\x1b[5;4R");
    }
}
