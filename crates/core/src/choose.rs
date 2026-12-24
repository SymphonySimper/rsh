//! Finds the command of a script that somebody asks for.
//!
//! Commands of a module have a name of several words, as in `web build`.

use crate::bytecode::Program;
use crate::compile::{closest, list};
use crate::entry::{Entry, suggest, table, wants_help};

pub enum Choice<'p> {
    /// Something to start: what was typed for it, and how many of the words
    /// that was.
    Run(&'p Entry, String, usize),
    /// There are no functions to choose from.
    Loose,
    Help(String),
}

/// How many words of `args` are the start of the name.
fn shared(entry: &Entry, args: &[String]) -> usize {
    let words = entry.words().zip(args);
    words.take_while(|(word, arg)| word == arg).count()
}

/// The command that these words start with, and how many are its name.
pub fn find<'e>(commands: &'e [Entry], args: &[String]) -> Option<(&'e Entry, usize)> {
    let found = commands.iter().filter_map(|entry| {
        let count = entry.words().count();
        (shared(entry, args) == count).then_some((entry, count))
    });
    found.max_by_key(|(_, count)| *count)
}

/// What can follow these words, and what it does, if they are the start of
/// the name of a command.
pub fn next_words<'e>(commands: &'e [Entry], args: &[String]) -> Vec<(&'e str, &'e str)> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    for entry in commands.iter().filter(|e| shared(e, args) == args.len()) {
        let mut words = entry.words().skip(args.len());
        let Some(word) = words.next() else { continue };
        let about = if words.next().is_none() {
            entry.summary()
        } else {
            ""
        };
        match found.iter_mut().find(|(known, _)| *known == word) {
            Some((_, known)) if known.is_empty() => *known = about,
            Some(_) => {}
            None => found.push((word, about)),
        }
    }
    found
}

/// `typed` is what comes before the arguments.
pub fn choose<'p>(
    program: &'p Program,
    typed: &str,
    args: &[String],
) -> Result<Choice<'p>, String> {
    let commands = &program.entries;
    let called = |count: usize| {
        let words = std::iter::once(typed).chain(args[..count].iter().map(String::as_str));
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        words.join(" ")
    };
    let run = |entry, count| Ok(Choice::Run(entry, called(count), count));

    // How many words name a module that has commands.
    let inside = |entry: &Entry| shared(entry, args).min(entry.words().count() - 1);
    let module = commands.iter().map(inside).max().unwrap_or(0);
    let found = find(commands, args);
    if let Some((entry, count)) = found.filter(|(_, count)| *count > module) {
        return run(entry, count);
    }
    let main = match module {
        0 => program.main.as_ref(),
        _ => found
            .filter(|(_, count)| *count == module)
            .map(|(entry, _)| entry),
    };
    match (args.get(module), main) {
        (_, Some(main)) if commands.is_empty() => run(main, 0),
        (None, Some(main)) => run(main, module),
        (_, None) if commands.is_empty() && program.elsewhere.is_empty() => Ok(Choice::Loose),
        (Some(word), _) if !wants_help(word) => Err(unknown(program, &args[..module], word)),
        _ => Ok(Choice::Help(program.overview(&args[..module], main))),
    }
}

fn unknown(program: &Program, module: &[String], word: &str) -> String {
    let name = [module, &[word.to_owned()]].concat().join(" ");
    let mut elsewhere = program.elsewhere.iter();
    if let Some((_, systems)) = elsewhere.find(|(other, _)| *other == name) {
        return format!("`{name}` is only for {}", list(&systems.names()));
    }
    let mut message = format!("unknown command `{name}`");
    let known = next_words(&program.entries, module);
    let known = known.into_iter().map(|(word, _)| word);
    suggest(&mut message, "", closest(word, known));
    message
}

impl Program {
    /// The commands in it: each `pub fn`.
    pub fn commands(&self) -> &[Entry] {
        &self.entries
    }

    /// The commands of a module, and what happens without one.
    fn overview(&self, module: &[String], main: Option<&Entry>) -> String {
        let inside = self.entries.iter().filter(|entry| {
            shared(entry, module) == module.len() && entry.words().count() > module.len()
        });
        let rows: Vec<_> = inside.map(|e| (e.usage(), e)).collect();
        let mut out = table(rows.iter().map(|(usage, e)| (&**usage, e.summary())));
        if let Some(main) = main {
            let about = match main.summary() {
                "" => "it runs `main`",
                about => about,
            };
            out += &format!("\nWithout a command: {about}\n");
        }
        out
    }
}
