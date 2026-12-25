//! Moving through the line and changing it.

use std::io;
use std::io::Write;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

use super::{Done, Editor, Helper};

impl Editor<'_> {
    pub(super) fn edit(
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
                self.prompt.stand_alone();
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

    pub(super) fn insert(&mut self, text: &str) {
        self.line.insert_str(self.at, text);
        self.at += text.len();
    }

    fn kill(&mut self, from: usize, to: usize) {
        self.killed = self.line.drain(from..to).collect();
        self.at = from;
    }

    pub(super) fn left(&self) -> usize {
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

    pub(super) fn suggestion(&self) -> &str {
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
}

/// The end of the first word.
fn word_end(text: &str) -> usize {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let start = text.find(is_word).unwrap_or(text.len());
    let end = text[start..].find(|c| !is_word(c));
    end.map_or(text.len(), |end| start + end)
}
