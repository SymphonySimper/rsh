//! Asks the user something. An answer is never guessed: without a keyboard,
//! and without an answer, this fails.

#![expect(
    clippy::disallowed_methods,
    reason = "without the shell, which reads the keyboard itself, Ctrl+C ends the whole script"
)]

use std::io::{self, IsTerminal, Write};
use std::sync::atomic::Ordering;

use crate::commands::{Failed, reason};
use crate::vm::{Halt, Vm};

type Answer<T> = Result<Result<T, Failed>, Halt>;

/// `?` for the two kinds of failure: those that stop the script, and those
/// that it can handle.
macro_rules! answer {
    ($result:expr) => {
        match $result? {
            Ok(answer) => answer,
            Err(failed) => return Ok(Err(failed)),
        }
    };
}

/// Asks until the answer is yes or no.
pub fn confirm(vm: &mut Vm, question: &str) -> Answer<bool> {
    loop {
        let text = answer!(input(vm, &format!("{question} [y/n]")));
        match text.trim().to_lowercase().as_str() {
            "y" | "yes" => return Ok(Ok(true)),
            "n" | "no" => return Ok(Ok(false)),
            _ => {}
        }
    }
}

/// One line that the user types.
pub fn input(vm: &mut Vm, question: &str) -> Answer<String> {
    prepare(vm)?;
    let answer = match &mut vm.host {
        _ if vm.in_task => return Ok(in_task()),
        Some(host) => host.ask(question),
        None => plain_line(question),
    };
    finish(vm)?;
    Ok(
        answer
            .and_then(|line| line.ok_or_else(|| (format!("nobody has answered `{question}`"), 1))),
    )
}

/// Lets the user choose one of these. Returns its position, or `None` if they
/// want none.
pub fn choose(vm: &mut Vm, question: &str, items: Vec<String>) -> Answer<Option<usize>> {
    prepare(vm)?;
    if items.is_empty() {
        return Ok(Err((format!("nothing to choose from for `{question}`"), 1)));
    }
    let answer = match &mut vm.host {
        _ if vm.in_task => return Ok(in_task()),
        Some(host) => {
            let chosen = host.choose(question, items.clone());
            chosen.map(|chosen| items.iter().position(|item| Some(item) == chosen.as_ref()))
        }
        None => plain_choice(question, &items),
    };
    finish(vm)?;
    Ok(answer)
}

/// What comes before the question must be on the screen before it.
fn prepare(vm: &mut Vm) -> Result<(), Halt> {
    vm.flush()
}

/// Ctrl+C is meant for the whole script, and is no answer.
fn finish(vm: &Vm) -> Result<(), Halt> {
    match vm.interrupt.load(Ordering::Relaxed) {
        true => Err(Halt::Exit(130)),
        false => Ok(()),
    }
}

fn in_task<T>() -> Result<T, Failed> {
    let message = "a task cannot use the keyboard, as several could do so at once";
    Err((message.to_owned(), 1))
}

/// Asks without the shell. `None` at the end of the input.
fn plain_line(question: &str) -> Result<Option<String>, Failed> {
    if !io::stdin().is_terminal() {
        let message = format!("cannot ask `{question}`: there is no keyboard");
        return Err((message, 1));
    }
    // Not to the output, which may go to a file.
    let mut screen = io::stderr();
    let shown = write!(screen, "{question} ").and_then(|()| screen.flush());
    shown.map_err(|e| (format!("cannot ask `{question}`: {}", reason(&e)), 1))?;
    next_line()
}

/// The next line of the input. `None` at its end.
pub fn read_line(vm: &mut Vm) -> Answer<Option<String>> {
    prepare(vm)?;
    let line = match &mut vm.host {
        _ if vm.in_task => return Ok(in_task()),
        // The shell reads the keyboard itself, so that Ctrl+C works.
        Some(host) if io::stdin().is_terminal() => host.ask(""),
        _ => next_line(),
    };
    finish(vm)?;
    Ok(line)
}

fn next_line() -> Result<Option<String>, Failed> {
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) => Ok(None),
        Ok(_) => {
            line.truncate(line.trim_end_matches(['\n', '\r']).len());
            Ok(Some(line))
        }
        Err(e) => Err((format!("cannot read the input: {}", reason(&e)), 1)),
    }
}

/// Shows a list with numbers.
fn plain_choice(question: &str, items: &[String]) -> Result<Option<usize>, Failed> {
    let list = items.iter().enumerate();
    let list: String = list
        .map(|(at, item)| format!("{:>4}  {item}\n", at + 1))
        .collect();
    let question = format!("{question} [1-{}]", items.len());
    let mut before = list;
    loop {
        // Only once, and only if there is somebody to read it.
        if io::stdin().is_terminal() {
            eprint!("{}", std::mem::take(&mut before));
        }
        let Some(answer) = plain_line(&question)? else {
            return Ok(None);
        };
        let answer = answer.trim();
        if answer.is_empty() {
            return Ok(None);
        }
        match which(items, answer) {
            Some(at) => return Ok(Some(at)),
            None => before = format!("`{answer}` is not one of them\n"),
        }
    }
}

/// The item that is meant: by its number, or by a part that no other has.
fn which(items: &[String], answer: &str) -> Option<usize> {
    let number = answer.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
    if let Some(at) = number.filter(|at| *at < items.len()) {
        return Some(at);
    }
    if let Some(at) = items.iter().position(|item| item == answer) {
        return Some(at);
    }
    let answer = answer.to_lowercase();
    let items = items.iter().enumerate();
    let mut found = items.filter(|(_, item)| item.to_lowercase().contains(&answer));
    match (found.next(), found.next()) {
        (Some((at, _)), None) => Some(at),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_meant() {
        let items = ["Alpha", "beta", "alphabet", "7"].map(str::to_owned);
        let which = |answer| which(&items, answer);
        assert_eq!(which("2"), Some(1));
        assert_eq!(which("BET"), None);
        assert_eq!(which("bet"), None);
        assert_eq!(which("beta"), Some(1));
        assert_eq!(which("phab"), Some(2));
        assert_eq!(which("7"), Some(3));
        assert_eq!((which("0"), which("5"), which("x")), (None, None, None));
    }
}
