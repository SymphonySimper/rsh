//! Putting the line on the screen.

use std::io;
use std::io::Write;

use crossterm::cursor::{MoveRight, MoveToColumn, MoveUp};
use crossterm::queue;
use crossterm::terminal::size;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{Editor, HINT, Helper};
use crate::highlight::Change;
use crate::prompt;

impl Editor<'_> {
    pub(super) fn layout<'a>(&self, width: usize, colours: &'a [Change]) -> Layout<'a> {
        let mut layout = Layout {
            text: String::new(),
            row: self.prompt.above(),
            col: self.prompt.mark().1,
            cursor: (0, 0),
            width,
            colours,
            at: 0,
        };
        layout.push(&self.line[..self.at]);
        layout.cursor = (layout.row, layout.col);
        layout.push(&self.line[self.at..]);
        layout
    }

    /// Finds the cursor's row after the terminal has changed its width, and so
    /// moved the text.
    pub(super) fn find_row(&mut self) {
        let (width, _) = size_now();
        let titles = self.titles.iter();
        // A title that no longer fits goes on in further rows.
        let more: usize = titles
            .map(|title| title.saturating_sub(1) / (width + 1))
            .sum();
        self.row = self.layout(width, &[]).cursor.0 + more;
        self.moved = true;
    }

    pub(super) fn draw(&mut self, helper: &dyn Helper) -> io::Result<()> {
        let (width, height) = size_now();
        let colours = helper.colours(&self.line, !self.suggest);
        let mut layout = self.layout(width, &colours);
        if !colours.is_empty() {
            layout.text.push_str("\x1b[0m");
        }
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
        if std::mem::take(&mut self.moved) {
            // Or terminals remember that a row went on in the next one, and
            // join the two when the width changes again.
            write!(out, "\x1b[J")?;
        }
        self.titles.clear();
        for title in self.prompt.titles(width) {
            self.titles.push(prompt::width(&title));
            write!(out, "{title}\x1b[K\r\n")?;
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
}

/// Text broken into rows the way the terminal shows it.
pub(super) struct Layout<'a> {
    text: String,
    row: usize,
    col: usize,
    pub(super) cursor: (usize, usize),
    width: usize,
    /// Those that are still to come.
    colours: &'a [Change],
    /// How much of the line is in `text`.
    at: usize,
}

impl Layout<'_> {
    fn push(&mut self, text: &str) {
        for c in text.chars() {
            while let Some(((from, style), rest)) = self.colours.split_first()
                && *from <= self.at
            {
                self.text.push_str("\x1b[0m");
                self.text.push_str(style);
                self.colours = rest;
            }
            self.at += c.len_utf8();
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

pub(super) fn size_now() -> (usize, usize) {
    let (cols, rows) = size().unwrap_or((80, 24));
    // The last column stays free: some Windows consoles go to the next row as
    // soon as it is used, and other terminals only with the next character.
    let cols = usize::from(cols).saturating_sub(1);
    (cols.max(4), usize::from(rows).max(3))
}

/// Shortens text to fit in some columns, without control characters.
pub(super) fn cut(text: &str, width: usize) -> String {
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
            colours: &[(1, "\x1b[31m"), (3, "")],
            at: 0,
        };
        layout.push("abc");
        assert_eq!((layout.row, layout.col), (1, 0));
        assert_eq!(layout.text, "a\x1b[0m\x1b[31mbc\x1b[K\r\n");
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
