//! The list of completions below the line.

use std::sync::mpsc::{RecvTimeoutError, TryRecvError};

use unicode_width::UnicodeWidthStr;

use crate::complete::{Completions, Item};

use super::drawing::{cut, size_now};
use super::{Editor, Helper, LIST_ROWS, PATIENCE};

impl Editor<'_> {
    pub(super) fn complete(&mut self, helper: &mut dyn Helper) {
        let answer = helper.complete(&self.line[..self.at]);
        match answer.recv_timeout(PATIENCE) {
            Ok(found) => self.show(found),
            Err(RecvTimeoutError::Timeout) => self.pending = Some(answer),
            Err(RecvTimeoutError::Disconnected) => {}
        }
    }

    /// Returns whether there is something new to draw.
    pub(super) fn finish_completing(&mut self) -> bool {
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

    pub(super) fn choose(&mut self, by: isize) {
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
    pub(super) fn close_list(&mut self) {
        let Some(list) = self.list.take() else { return };
        let chosen = list.chosen.map(|at| &list.items[at]);
        if chosen.is_some_and(|item| !item.open) && !self.line[self.at..].starts_with(' ') {
            self.insert(" ");
        }
    }

    /// Columns of the list: one if there are descriptions.
    pub(super) fn columns(&self) -> usize {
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

    pub(super) fn list_rows(&self, width: usize, room: usize) -> Vec<String> {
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

pub(super) struct List {
    items: Vec<Item>,
    pub(super) chosen: Option<usize>,
    /// The line before anything was chosen, and the part to replace.
    pub(super) before: String,
    start: usize,
    pub(super) end: usize,
}
