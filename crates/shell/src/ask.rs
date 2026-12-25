//! Asks what a script wants to know, with the editor of the prompt and the
//! finder.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use rsh_core::Failed;
use unicode_width::UnicodeWidthStr;

use crate::complete::Completions;
use crate::editor::{self, Read};
use crate::finder::{self, Choice};
use crate::highlight::Change;
use crate::history::History;
use crate::items;
use crate::prompt::Prompt;

/// A question that is wider has rows of its own.
const WIDE: usize = 40;

/// An answer is only text: there is nothing to complete or to go on with.
struct Text;

impl editor::Helper for Text {
    fn complete(&mut self, _line: &str) -> Receiver<Completions> {
        channel().1
    }

    fn is_incomplete(&self, _line: &str) -> bool {
        false
    }

    fn typed(&mut self, _line: &str) {}

    fn colours(&self, _line: &str, _ended: bool) -> Vec<Change> {
        Vec::new()
    }

    fn edit(&mut self, _line: &str) -> Result<String, String> {
        Err("an answer has only one line".to_owned())
    }
}

/// Shows a question that has no place in a title. Returns the title.
fn title(question: &str) -> &str {
    if question.width() > WIDE || question.contains(char::is_control) {
        println!("{question}");
        return "";
    }
    question
}

/// Reads one line. `None` if there is none.
pub fn line(question: &str, interrupt: &AtomicBool) -> Result<Option<String>, Failed> {
    let mut prompt = Prompt::asking(match title(question) {
        "" => ">",
        short => short,
    });
    let mut history = History::empty(PathBuf::new());
    let mut start = String::new();
    loop {
        match editor::read(&mut prompt, &mut history, &mut Text, start).map_err(failed)? {
            Read::Line(line) => return Ok(Some(line)),
            Read::End => return Ok(None),
            Read::Cancelled => {
                interrupt.store(true, Ordering::SeqCst);
                return Ok(None);
            }
            // Alt+C goes to a directory, which is no answer.
            Read::Go(_, line) => start = line,
        }
    }
}

/// Lets the user choose one of these, or none.
pub fn choose(
    question: &str,
    items: Vec<String>,
    interrupt: &AtomicBool,
) -> Result<Option<String>, Failed> {
    match finder::ask(title(question), items::from_list(items), "").map_err(failed)? {
        Choice::Item(item) => Ok(Some(item)),
        Choice::Nothing => Ok(None),
        Choice::Interrupted => {
            interrupt.store(true, Ordering::SeqCst);
            Ok(None)
        }
    }
}

fn failed(e: io::Error) -> Failed {
    (format!("cannot use the terminal: {e}"), 1)
}
