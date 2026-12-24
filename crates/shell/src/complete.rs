//! What could come next on a line.

#![expect(clippy::disallowed_methods, reason = "lookups run in threads")]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use rsh_core::{SCRIPT, Session, next_words, reference};

use crate::commands::{COMMANDS, FILES};
use crate::dirs::{Dirs, matching};
use crate::files;
use crate::git::{refs, takes_branch};
use crate::later::Later;
use crate::line::{self, Partial};
use crate::man::{self, Flag};
use crate::project;
use crate::state::{State, page_name};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// What to put in the line.
    pub text: String,
    /// What to show in the list.
    pub label: String,
    pub help: String,
    /// More can follow directly, as after a directory.
    pub open: bool,
}

impl Item {
    pub fn new(text: &str, help: &str) -> Self {
        Self {
            text: text.to_owned(),
            label: text.to_owned(),
            help: help.to_owned(),
            open: false,
        }
    }

    /// A function or method, which goes on with its arguments.
    fn call((name, help): (&str, &str)) -> Self {
        Self {
            text: format!("{name}("),
            open: true,
            ..Self::new(name, help)
        }
    }
}

/// Items to replace the text from `start` to the cursor with.
#[derive(Debug, Default)]
pub struct Completions {
    pub start: usize,
    pub items: Vec<Item>,
}

#[derive(Default)]
pub struct Completer {
    /// Shared with threads that fill it while the user types. Looking waits
    /// for one that is still busy, which is never slower than starting over.
    cache: Arc<Mutex<Cache>>,
    /// What those threads have been asked for.
    asked: HashSet<String>,
}

/// Remembers what is slow to find.
#[derive(Default)]
struct Cache {
    /// The programs in each directory of `PATH`, and when it last changed.
    programs: HashMap<PathBuf, (Option<SystemTime>, Vec<String>)>,
    pages: HashMap<String, Vec<Flag>>,
    commands: HashMap<String, Vec<Flag>>,
}

/// How many threads may look for something at the same time.
const LOOKUPS: usize = 16;
/// Programs that run the one named after them.
const WRAPPERS: [&str; 7] = ["sudo", "doas", "env", "time", "nohup", "nice", "exec"];
const KEYWORDS: [&str; 21] = [
    "use", "pub", "mod", "static", "let", "mut", "fn", "struct", "enum", "if", "else", "match",
    "for", "in", "while", "loop", "break", "continue", "return", "true", "false",
];

impl Completer {
    /// Forgets options, which `learn` may have changed.
    pub fn forget(&mut self) {
        // A new one, as a thread may be holding on to the old one.
        *self = Self::default();
    }

    /// Gets ready for Tab, given what has been typed so far.
    pub fn prepare(&mut self, line: &str, state: &State) {
        let now = line::partial(line);
        let first = now.words.is_empty();
        if first && now.word.chars().count() == 1 && self.asked.insert(String::new()) {
            let cache = Arc::clone(&self.cache);
            std::thread::spawn(move || lock(&cache).programs());
        }
        if first || !line.ends_with(' ') || now.words.len() > 3 {
            return;
        }
        let page = page_name(&now.words);
        let built_in = !now.external && files::parse(&page, &[]).is_some();
        if !built_in && self.asked.insert(page.clone()) {
            let (cache, dir) = (Arc::clone(&self.cache), state.options_dir());
            std::thread::spawn(move || {
                lock(&cache).commands(&page, &dir);
                lock(&cache).flags(&page, &dir);
            });
        }
    }

    /// Looks for what could come at the end of a line. Only what is in memory
    /// is found here. The rest has a thread, as any drive can be slow.
    pub fn complete(
        &mut self,
        line: &str,
        session: &Session,
        state: &State,
    ) -> Receiver<Completions> {
        let (sender, receiver) = channel();
        let mut from = 0;
        if line::is_code(line, |name| session.is_variable(name)) {
            // A command inside code.
            const START: &str = "cmd!(\"";
            let start = line.rfind(START).map(|at| at + START.len());
            let Some(start) = start.filter(|at| !line[*at..].contains('"')) else {
                let _ = sender.send(code(line, session));
                return receiver;
            };
            from = start;
        }
        let mut now = line::partial(&line[from..]);
        // Those are programs, and not commands of the shell.
        now.external |= from > 0;
        if let Some(at) = now.code {
            let _ = sender.send(shift(code(&line[from + at..], session), from + at));
            return receiver;
        }
        let first = now.words.first().filter(|_| !now.external);
        if let Some(name) = first {
            // These are in memory.
            let commands = session.commands();
            let own = next_words(&commands, &[]);
            if own.iter().any(|(own, _)| own == name)
                && let Some(items) = project::arguments(&commands, &now.words, &now.word)
            {
                let found = Completions {
                    start: now.start,
                    items: escaped(select(items, &now.word), "", now.quote),
                };
                let _ = sender.send(shift(found, from));
                return receiver;
            }
        }
        // Each lookup holds on to the cache. With this many, a drive hangs.
        if Arc::strong_count(&self.cache) > LOOKUPS {
            return receiver;
        }
        let mut lookup = Lookup {
            cache: Arc::clone(&self.cache),
            options: state.options_dir(),
            dirs: state.dirs.clone(),
            later: state.later.clone(),
            tasks: state.tasks.ids().collect(),
            functions: Vec::new(),
            variables: Vec::new(),
            commands: Vec::new(),
            disabled: state.disabled.clone(),
        };
        if now
            .words
            .iter()
            .all(|word| WRAPPERS.contains(&word.as_str()))
        {
            lookup.functions = functions(session);
            lookup.variables = variables(session);
            lookup.commands = commands(session);
            // Not twice.
            lookup.functions.retain(|function| {
                let name = function.label.replace('_', "-");
                !lookup.commands.iter().any(|command| command.label == name)
            });
        }
        std::thread::spawn(move || sender.send(shift(lookup.command(now), from)));
        receiver
    }
}

/// Everything a thread needs to find completions.
struct Lookup {
    cache: Arc<Mutex<Cache>>,
    options: PathBuf,
    dirs: Dirs,
    later: Later,
    tasks: Vec<(String, String)>,
    functions: Vec<Item>,
    variables: Vec<Item>,
    /// Functions that are commands.
    commands: Vec<Item>,
    disabled: Vec<String>,
}

impl Lookup {
    fn command(&self, mut now: Partial) -> Completions {
        while now
            .words
            .first()
            .is_some_and(|word| WRAPPERS.contains(&word.as_str()))
        {
            now.words.remove(0);
        }
        let first = now.words.first();
        now.external |= first.is_some_and(|name| self.disabled.contains(name));
        let items = if now.redirect {
            paths(&now.word, false)
        } else {
            self.argument(&now)
        };
        // `--file=pa`: complete what comes after the `=`.
        let value = now
            .word
            .split_once('=')
            .filter(|(name, _)| name.starts_with('-'));
        let (prefix, items) = match value {
            Some((name, value)) if items.is_empty() => (format!("{name}="), paths(value, false)),
            _ => (String::new(), items),
        };
        Completions {
            start: now.start,
            items: escaped(items, &prefix, now.quote),
        }
    }

    fn argument(&self, now: &Partial) -> Vec<Item> {
        let word = now.word.as_str();
        let Some((program, args)) = now.words.split_first() else {
            if word.contains(std::path::is_separator) || word.starts_with('~') {
                return paths(word, false);
            }
            return if now.external {
                select(self.programs().collect(), word)
            } else {
                self.first_word(word)
            };
        };
        if program == "run" && !now.external {
            let found = project::complete(args, word);
            return found.map_or_else(|| paths(word, false), |items| select(items, word));
        }
        let mut own = COMMANDS.iter().chain(&FILES);
        let own = !now.external && own.any(|(name, ..)| name == program);
        if !own && let Some(items) = project::complete_script(&now.words, word) {
            return select(items, word);
        }
        if word.starts_with('-') {
            return select(self.flags(now), word);
        }
        match program.as_str() {
            _ if now.external => {}
            "cd" => return paths(word, true),
            "z" => {
                let terms: Vec<String> = args
                    .iter()
                    .filter(|arg| !arg.starts_with('-'))
                    .cloned()
                    .chain([word.to_owned()])
                    .collect();
                self.later.finish();
                let known = matching(self.dirs.load().unwrap_or_default(), &terms);
                let known = known.iter().take(20).map(|dir| Item::new(dir, ""));
                let mut items = if args.is_empty() {
                    paths(word, true)
                } else {
                    Vec::new()
                };
                items.extend(known);
                return items;
            }
            "tasks" => {
                let tasks = self.tasks.iter().map(|(id, line)| Item::new(id, line));
                return select(tasks.collect(), word);
            }
            "which" | "learn" | "man" if args.is_empty() => {
                return select(self.programs().collect(), word);
            }
            _ => {}
        }
        if !now.external && files::parse(program, &[]).is_some() {
            return paths(word, false);
        }
        let mut items = Vec::new();
        let plain = args.iter().all(|arg| !arg.starts_with('-'));
        if plain && args.len() < 3 {
            // `git com`, or `gh pr cre` for programs with two levels.
            let page = page_name(&now.words);
            let mut known = lock(&self.cache);
            let commands = known.commands(&page, &self.options);
            items = select(
                commands
                    .iter()
                    .map(|c| Item::new(&c.name, &c.help))
                    .collect(),
                word,
            );
        }
        if program == "git" && takes_branch(args) {
            items = select(refs(), word);
        }
        if items.is_empty() || !args.is_empty() {
            items.extend(paths(word, false));
        }
        items
    }

    fn programs(&self) -> impl Iterator<Item = Item> + use<> {
        let names = lock(&self.cache).programs();
        names.into_iter().map(|name| Item::new(&name, ""))
    }

    fn first_word(&self, word: &str) -> Vec<Item> {
        let own = COMMANDS.iter().chain(&FILES);
        let own = own.filter(|(name, ..)| !self.disabled.iter().any(|off| off == name));
        let own = own.map(|(name, _, about)| Item::new(name, about));
        let own: Vec<Item> = self.commands.iter().cloned().chain(own).collect();
        let names: BTreeSet<&str> = own.iter().map(|item| item.text.as_str()).collect();
        let programs = self.programs();
        let programs: Vec<Item> = programs
            .filter(|item| !names.contains(item.text.as_str()))
            .collect();
        let mut items = own.clone();
        items.extend(self.variables.iter().cloned());
        items.extend(programs);
        items = select(items, word);
        // Functions only on request: `read(` is rarely meant by `re`.
        if items.is_empty() || !word.is_empty() {
            let functions = self.functions.iter();
            let functions =
                functions.filter(|item| !word.is_empty() && item.label.starts_with(word));
            items.extend(functions.cloned());
        }
        items.extend(paths(word, true).into_iter().filter(|_| !word.is_empty()));
        items
    }

    fn flags(&self, now: &Partial) -> Vec<Item> {
        let words = &now.words;
        if let Some(own) = own_flags(&words[0]).filter(|_| !now.external) {
            return own;
        }
        let commands: Vec<String> = words
            .iter()
            .filter(|w| !w.starts_with('-'))
            .take(3)
            .cloned()
            .collect();
        for len in (1..=commands.len()).rev() {
            let page = page_name(&commands[..len]);
            let mut known = lock(&self.cache);
            let flags = known.flags(&page, &self.options);
            if !flags.is_empty() {
                return flags
                    .iter()
                    .map(|flag| Item::new(&flag.name, &flag.help))
                    .collect();
            }
        }
        Vec::new()
    }
}

/// The options of a command of the shell.
fn own_flags(command: &str) -> Option<Vec<Item>> {
    if COMMANDS.iter().any(|(name, ..)| *name == command) {
        let mut items = vec![Item::new("--help", "Show how to use it")];
        if command == "z" {
            items.push(Item::new("--list", "List the directories, shortest first"));
            items.push(Item::new("--delete", "Choose a directory to forget"));
        }
        if command == "tasks" {
            items.push(Item::new("--kill", "Stop one"));
        }
        if command == "history" {
            items.push(Item::new("--list", "Show every run, with when and where"));
        }
        return Some(items);
    }
    let (_, known, about) = FILES.iter().find(|(name, ..)| *name == command)?;
    let letters = known.chars().map(|c| {
        // The description explains each, as in "-a: hidden too".
        let help = about
            .split_once(&format!("-{c}: "))
            .map_or("", |(_, help)| help);
        Item::new(&format!("-{c}"), help.split(", -").next().unwrap_or(help))
    });
    Some(letters.collect())
}

impl Cache {
    fn commands(&mut self, page: &str, dir: &Path) -> &[Flag] {
        let known = self.commands.entry(page.to_owned());
        known.or_insert_with(|| man::commands(page, dir))
    }

    fn flags(&mut self, page: &str, dir: &Path) -> &[Flag] {
        let known = self.pages.entry(page.to_owned());
        known.or_insert_with(|| man::flags(page, dir))
    }

    fn programs(&mut self) -> BTreeSet<String> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let extensions = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE".to_owned())
            .to_lowercase();
        let mut all = BTreeSet::new();
        for dir in std::env::split_paths(&path) {
            let changed = dir.metadata().and_then(|m| m.modified()).ok();
            let known = self.programs.entry(dir.clone()).or_default();
            if known.0 != changed || changed.is_none() {
                let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
                let names = entries.filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    let parts = name.rsplit_once('.');
                    if let Some((stem, SCRIPT)) = parts {
                        return Some(stem.to_owned());
                    }
                    if !cfg!(windows) {
                        return Some(name);
                    }
                    let (stem, extension) = parts?;
                    let extension = format!(".{}", extension.to_lowercase());
                    let runs = extensions.split(';').any(|known| known == extension);
                    runs.then(|| stem.to_owned())
                });
                *known = (changed, names.collect());
            }
            all.extend(known.1.iter().cloned());
        }
        all
    }
}

fn lock(cache: &Mutex<Cache>) -> MutexGuard<'_, Cache> {
    // A panic elsewhere at worst left something out.
    cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// As they have to be typed.
fn escaped(mut items: Vec<Item>, prefix: &str, quote: Option<char>) -> Vec<Item> {
    for item in &mut items {
        item.text = line::escape(&format!("{prefix}{}", item.text), quote);
        if let (Some(quote), false) = (quote, item.open) {
            item.text.push(quote);
        }
    }
    items
}

fn shift(mut found: Completions, by: usize) -> Completions {
    found.start += by;
    found
}

/// Items that start with the word, or else those that contain it.
fn select(items: Vec<Item>, word: &str) -> Vec<Item> {
    let word = word.to_lowercase();
    let starts = |item: &&Item| item.text.to_lowercase().starts_with(&word);
    let found: Vec<Item> = items.iter().filter(starts).cloned().collect();
    if !found.is_empty() {
        return found;
    }
    // `--` alone starts many options, so this is only for a real word.
    let contains = |item: &Item| item.text.to_lowercase().contains(&word);
    items.into_iter().filter(contains).collect()
}

fn paths(word: &str, only_dirs: bool) -> Vec<Item> {
    let split = word.rfind(std::path::is_separator).map_or(0, |at| at + 1);
    let (dir, name) = word.split_at(split);
    if name == "~" {
        return vec![Item {
            open: true,
            ..Item::new("~/", "")
        }];
    }
    let read = match dir.strip_prefix('~') {
        Some(rest) => {
            let rest = rest.trim_start_matches(std::path::is_separator);
            std::env::home_dir().unwrap_or_default().join(rest)
        }
        None if dir.is_empty() => PathBuf::from("."),
        None => PathBuf::from(dir),
    };
    // Keep the kind of slash that is already there.
    let slash = dir.chars().next_back().unwrap_or(MAIN_SEPARATOR);
    let mut items = Vec::new();
    for entry in fs::read_dir(read).into_iter().flatten().flatten() {
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        if file.starts_with('.') && !name.starts_with('.') {
            continue;
        }
        let kind = entry.file_type();
        let is_dir = kind.is_ok_and(|k| k.is_dir() || k.is_symlink() && entry.path().is_dir());
        if only_dirs && !is_dir {
            continue;
        }
        let end = if is_dir {
            slash.to_string()
        } else {
            String::new()
        };
        items.push(Item {
            text: format!("{file}{end}"),
            label: format!("{file}{end}"),
            help: String::new(),
            open: is_dir,
        });
    }
    let mut items = select(items, name);
    items.sort_by_key(|item| item.text.to_lowercase());
    for item in &mut items {
        item.text.insert_str(0, dir);
    }
    items
}

fn code(line: &str, session: &Session) -> Completions {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let start = line.trim_end_matches(is_name).len();
    let word = &line[start..];
    if let Some(before) = line[..start].strip_suffix('.') {
        let variable = &before[before.trim_end_matches(is_name).len()..];
        let methods = session.methods(variable).map(Item::call).collect();
        let items = select(methods, word);
        return Completions { start, items };
    }
    if let Some(before) = line[..start].strip_suffix("::") {
        let module = &before[before.trim_end_matches(is_name).len()..];
        let items = if module == "std" {
            reference::modules()
                .map(|(name, help)| Item::new(name, help))
                .collect()
        } else {
            reference::functions(module).map(Item::call).collect()
        };
        let items = select(items, word);
        return Completions { start, items };
    }
    if word.is_empty() || word.starts_with(|c: char| c.is_ascii_digit()) {
        return Completions::default();
    }
    let mut items = variables(session);
    items.extend(functions(session));
    items.extend(KEYWORDS.iter().map(|name| Item::new(name, "")));
    items.retain(|item| item.text.starts_with(word));
    Completions { start, items }
}

fn functions(session: &Session) -> Vec<Item> {
    let modules = reference::modules().map(|(name, help)| Item {
        open: true,
        ..Item::new(&format!("{name}::"), help)
    });
    modules.chain(session.functions().map(Item::call)).collect()
}

fn commands(session: &Session) -> Vec<Item> {
    let commands = session.commands();
    let words = next_words(&commands, &[]).into_iter();
    words.map(|(name, about)| Item::new(name, about)).collect()
}

fn variables(session: &Session) -> Vec<Item> {
    let names = session.variables();
    names.map(|name| Item::new(name, "variable")).collect()
}
