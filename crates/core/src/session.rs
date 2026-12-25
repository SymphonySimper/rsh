//! Runs lines one by one, keeping what they define. This is the language side
//! of the interactive shell.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::ast::{Block, Expr, ExprKind, Script};
use crate::bytecode::{Program, Variable};
use crate::commands::Host;
use crate::compile::compile_line;
use crate::diag::{Diag, Span};
use crate::entry::Entry;
use crate::map::{Key, Keyed};
use crate::parser::{Link, parse, parse_line};
use crate::prompt::{Canvas, Painters, Shell};
use crate::reference;
use crate::systems::Systems;
use crate::tasks::Task;
use crate::types::Type;
use crate::value::Value;
use crate::vm::{Halt, Vm};
use crate::{Outcome, check_config, outcome};

/// A function or type that an earlier line defined.
struct Item {
    name: String,
    text: String,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    /// Or a module, which can have types.
    Type,
    Static,
    /// Where it exists.
    Function(Systems),
}

impl Kind {
    /// Whether this stands for something else of the same name from now on.
    /// Types cannot change, as there may be values of them.
    fn replaces(self, old: Self) -> bool {
        match (self, old) {
            (Self::Static, Self::Static) => true,
            (Self::Function(new), Self::Function(old)) => !new.and(old).is_empty(),
            _ => false,
        }
    }
}

#[derive(Default)]
pub struct Session {
    items: Vec<Item>,
    variables: Vec<Variable>,
    values: Vec<Value>,
    /// The `static` items that something has used.
    statics: HashMap<String, Value>,
    env: BTreeMap<String, String>,
    /// Still going when the line that started them ended.
    tasks: Vec<Arc<Task>>,
    /// For the functions in `shell`.
    pub shell: Option<Shell>,
    painters: Painters,
}

/// A line that did not pass its checks.
#[derive(Debug)]
pub struct Rejected {
    pub diags: Vec<Diag>,
    /// More input could fix it, so the shell should let the user go on.
    pub incomplete: bool,
}

impl From<Diag> for Rejected {
    fn from(diag: Diag) -> Self {
        Self {
            incomplete: diag.incomplete,
            diags: vec![diag],
        }
    }
}

impl Session {
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Starts to draw the prompt, if a function for it was set. If it `follows`
    /// the output of a line, the footer comes first.
    pub fn paint(&self, follows: bool) -> Option<Arc<Canvas>> {
        self.painters.paint(self.shell?, &self.env, follows)
    }

    /// Failures of tasks that have ended, and that nobody waited for.
    pub fn failed_tasks(&mut self) -> Vec<String> {
        let mut failed = Vec::new();
        self.tasks.retain(|task| {
            if task.is_done() && !task.is_seen() {
                match task.wait(&AtomicBool::new(false)) {
                    Ok(Value::Err(e)) => failed.push(e.message.clone()),
                    Err(Halt::Panic(e)) => failed.push(e.message),
                    _ => {}
                }
            }
            !task.is_done()
        });
        failed
    }

    /// Runs code, such as `let x = 1;`, and shows the value of its last part.
    pub fn code(
        &mut self,
        line: &str,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<Outcome, Rejected> {
        // Parse it alone first, so that errors point into the line.
        let script = parse(line)?;
        let text = |span: Span| line[span.start as usize..span.end as usize].to_owned();
        let comments = script
            .functions
            .iter()
            .map(|f| (f.span.start, comment(&f.about)));
        let comments: BTreeMap<u32, String> = comments.collect();
        let functions = script
            .functions
            .iter()
            .map(|f| (f.name, f.span, Kind::Function(f.systems)));
        let structs = script.structs.iter().map(|s| (s.name, s.span, Kind::Type));
        let statics = script.statics.iter();
        let statics = statics.map(|s| (s.name, s.span, Kind::Static));
        let enums = script.enums.iter().map(|e| (e.name, e.span, Kind::Type));
        let mods = script.mods.iter().map(|m| (m.name, m.span, Kind::Type));
        let mut new: Vec<_> = functions
            .chain(statics)
            .chain(structs)
            .chain(enums)
            .chain(mods)
            .collect();
        // Types keep their number, which values refer to, so they stay in order.
        new.sort_by_key(|(_, span, _)| span.start);

        let replaced = |item: &Item| {
            new.iter()
                .any(|(name, _, kind)| name.text == item.name && kind.replaces(item.kind))
        };
        let mut before = String::new();
        for item in self.items.iter().filter(|item| !replaced(item)) {
            before.push_str(&item.text);
            before.push('\n');
        }
        let offset = before.len() as u32;
        let full = before + line;
        let script = parse(&full)?;
        // A new version is computed again, if it is accepted.
        let new_statics = script.statics.iter().filter(|s| s.span.start >= offset);
        let old = new_statics.filter_map(|s| self.statics.remove_entry(s.name.text));
        let old: Vec<_> = old.collect();
        let result = self.run(&script, offset, out, host, interrupt);
        if result.is_err() {
            self.statics.extend(old);
        }
        let result = result?;

        let kept: Vec<Item> = new
            .iter()
            .map(|(name, span, kind)| Item {
                name: name.text.to_owned(),
                text: comments.get(&span.start).cloned().unwrap_or_default() + &text(*span),
                kind: *kind,
            })
            .collect();
        self.items.retain(|item| {
            let mut new = kept.iter();
            !new.any(|new| new.name == item.name && new.kind.replaces(item.kind))
        });
        self.items.extend(kept);
        Ok(result)
    }

    /// Keeps what the configuration defines, and runs its `main`.
    pub fn config(
        &mut self,
        text: &str,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<Outcome, Rejected> {
        let program = check_config(text).map_err(|diags| Rejected {
            diags,
            incomplete: false,
        })?;
        let start = if program.main.is_some() { "main()" } else { "" };
        let outcome = self.code(&format!("{text}\n{start}"), out, host, interrupt)?;
        // It has done its work, and another file may have one.
        let is_main = |item: &mut Item| item.name == "main";
        let main: Vec<Item> = self.items.extract_if(.., is_main).collect();
        if self.check_code("").is_err() {
            // Something else calls it.
            self.items.extend(main);
        }
        Ok(outcome)
    }

    /// Runs one command from `start` in the line. Returns how it is joined to
    /// the next one, and where that starts.
    pub fn command(
        &mut self,
        line: &str,
        start: usize,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<(Outcome, Option<(Link, usize)>), Rejected> {
        let before = self.definitions();
        let (script, next) = command_script(&before, line, start)?;
        let outcome = self.run(&script, 0, out, host, interrupt)?;
        Ok((outcome, next))
    }

    /// The functions and types so far.
    fn definitions(&self) -> String {
        let items = self.items.iter();
        items.map(|item| format!("{}\n", item.text)).collect()
    }

    /// Checks code without running it.
    pub fn check_code(&self, code: &str) -> Result<(), Rejected> {
        let before = self.definitions();
        self.compile(&parse(&(before.clone() + code))?, before.len() as u32)?;
        Ok(())
    }

    /// Checks all commands of a line without running any.
    pub fn check(&self, line: &str) -> Result<(), Rejected> {
        let before = self.definitions();
        for (_, start) in Self::split(line)? {
            let (script, _) = command_script(&before, line, start)?;
            self.compile(&script, 0)?;
        }
        Ok(())
    }

    /// Code that defines what a line may use, for another shell to run it.
    /// Fails with the name of a variable that cannot be written as code.
    pub fn source(&self, line: &str) -> Result<String, String> {
        let is_name = |c: char| c.is_alphanumeric() || c == '_';
        let words: Vec<&str> = line.split(|c| !is_name(c)).collect();
        let mut source = self.definitions();
        for (variable, value) in self.variables.iter().zip(&self.values) {
            let name = &variable.name;
            if !words.contains(&name.as_str()) {
                continue;
            }
            let code = literal(value, &variable.ty).zip(type_name(&variable.ty));
            let (value, ty) = code.ok_or_else(|| name.clone())?;
            source += &format!("let {name}: {ty} = {value};\n");
        }
        Ok(source)
    }

    /// Finds the commands of a line: where each starts, and how it depends on
    /// the one before it. Fails if any of them has a syntax error.
    pub fn split(line: &str) -> Result<Vec<(Link, usize)>, Rejected> {
        let mut found = vec![(Link::Always, 0)];
        let mut start = 0;
        while let (_, Some(next)) = parse_line(line, start)? {
            found.push(next);
            start = next.1;
        }
        Ok(found)
    }

    /// Whether more input could complete this code.
    pub fn is_incomplete(line: &str) -> bool {
        parse(line).is_err_and(|diag| diag.incomplete)
    }

    fn compile(&self, script: &Script, offset: u32) -> Result<Program, Rejected> {
        compile_line(script, &self.variables).map_err(|mut diags| {
            // Mistakes in the line itself can cause others in what came before.
            if diags.iter().any(|d| d.span.start >= offset) {
                diags.retain(|d| d.span.start >= offset);
            }
            for diag in &mut diags {
                if diag.span.start < offset {
                    // A new version of a function no longer fits an old use.
                    diag.message = format!("in an earlier definition: {}", diag.message);
                }
                diag.span.start = diag.span.start.saturating_sub(offset);
                diag.span.end = diag.span.end.saturating_sub(offset);
            }
            Rejected {
                diags,
                incomplete: false,
            }
        })
    }

    fn run(
        &mut self,
        script: &Script,
        offset: u32,
        out: Box<dyn Write + Send>,
        host: &mut dyn Host,
        interrupt: &Arc<AtomicBool>,
    ) -> Result<Outcome, Rejected> {
        let program = self.compile(script, offset)?;
        let mut vm = Vm::new(&program, Vec::new(), Arc::new(Mutex::new(out)), true);
        vm.env = std::mem::take(&mut self.env);
        vm.interrupt = Arc::clone(interrupt);
        vm.shell = self.shell;
        vm.host = Some(host);
        let statics = &program.code.statics;
        for (value, item) in vm.statics.values.iter_mut().zip(statics) {
            *value = self.statics.get(&item.name).cloned();
        }
        vm.load(self.values.clone());
        let result = vm.run();
        self.env = std::mem::take(&mut vm.env);
        for (value, item) in vm.statics.values.drain(..).zip(statics) {
            if let Some(value) = value {
                self.statics.insert(item.name.clone(), value);
            }
        }
        self.tasks.append(&mut vm.tasks);
        self.painters.update(std::mem::take(&mut vm.painters));

        // After an early end some variables were never set, so keep the old.
        if matches!(result, Ok(ref value) if !matches!(value, Value::Err(_))) {
            let regs = program.variables.iter().map(|v| v.reg as usize);
            self.values = regs.map(|reg| vm.take(reg)).collect();
            drop(vm);
            self.variables = program.variables;
        }
        let mut outcome = outcome(result);
        if let Outcome::Failed(diag, _) = &mut outcome {
            diag.span.start = diag.span.start.saturating_sub(offset);
            diag.span.end = diag.span.start;
        }
        Ok(outcome)
    }

    // For completion

    /// The functions that are commands.
    pub fn commands(&self) -> Vec<Entry> {
        let before = self.definitions();
        let script = parse(&before);
        let program = script.ok().and_then(|script| self.compile(&script, 0).ok());
        program.map(|program| program.entries).unwrap_or_default()
    }

    pub fn is_variable(&self, name: &str) -> bool {
        let is_static = |item: &Item| matches!(item.kind, Kind::Static) && item.name == name;
        self.variables.iter().any(|v| v.name == name) || self.items.iter().any(is_static)
    }

    pub fn variables(&self) -> impl Iterator<Item = &str> {
        let statics = self.items.iter();
        let statics = statics.filter(|item| matches!(item.kind, Kind::Static));
        let variables = self.variables.iter().map(|v| v.name.as_str());
        variables.chain(statics.map(|item| item.name.as_str()))
    }

    /// Functions, both built in and defined earlier, and what they do.
    pub fn functions(&self) -> impl Iterator<Item = (&str, &str)> {
        let own = self.items.iter();
        let own =
            own.filter(|item| matches!(item.kind, Kind::Function(systems) if systems.is_here()));
        let own = own.map(|item| (item.name.as_str(), "your function"));
        let built_in = reference::members("");
        built_in
            .map(|(name, about)| -> (&str, &str) { (name, about) })
            .chain(own)
    }

    /// The methods of a variable, and what they do.
    pub fn methods(&self, variable: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
        let found = self.variables.iter().find(|v| v.name == variable);
        reference::methods(found.map_or(&Type::Unknown, |v| &v.ty))
    }
}

/// A script that runs one command of a line, after some definitions.
fn command_script<'s>(
    before: &'s str,
    line: &'s str,
    start: usize,
) -> Result<(Script<'s>, Option<(Link, usize)>), Diag> {
    let (command, next) = parse_line(line, start)?;
    let span = Span::new(start, line.len());
    // `{f(x)}` in a command can use the session's functions.
    let mut script = parse(before)?;
    script.body = Block {
        span,
        stmts: Vec::new(),
        tail: Some(Box::new(Expr {
            span,
            kind: ExprKind::Line(command),
        })),
    };
    Ok((script, next))
}

/// A value as code. `None` for those that code cannot say, or that belong to
/// this process.
fn literal(value: &Value, ty: &Type) -> Option<String> {
    Some(match (value, ty) {
        (Value::None, _) => "None".to_owned(),
        // Stored without the `Some`, so this comes before what is in it.
        (value, Type::Option(inner)) => format!("Some({})", literal(value, inner)?),
        (Value::Bool(v), _) => v.to_string(),
        // Its positive part would be too large to read back.
        (Value::Int(i64::MIN), _) => return None,
        (Value::Int(v), _) => v.to_string(),
        (Value::Float(v), _) if v.is_finite() => format!("{v:?}"),
        (Value::Str(v), Type::Path) if !v.is_empty() => format!("path({})", quote(v)),
        (Value::Str(v), Type::Str) => quote(v),
        (Value::List(items), Type::List(inner)) => {
            let items = items.iter().map(|item| literal(item, inner));
            format!("[{}]", items.collect::<Option<Vec<_>>>()?.join(", "))
        }
        (Value::Keyed(keyed), ty) => keys(keyed, ty)?,
        _ => return None,
    })
}

/// The same for a map or a set.
fn keys(keyed: &Keyed, ty: &Type) -> Option<String> {
    let all = |items: Option<Vec<String>>| Some(items?.join(", "));
    match (keyed, ty) {
        (Keyed::Map(map), Type::Map(of)) => {
            let pair = |(key, value): (&Key, &Value)| {
                let key = literal(&key.into(), &of.0)?;
                Some(format!("({key}, {})", literal(value, &of.1)?))
            };
            let pairs = all(map.iter().map(pair).collect())?;
            Some(format!("HashMap::from([{pairs}])"))
        }
        (Keyed::Set(set), Type::Set(inner)) => {
            let items = set.iter().map(|key| literal(&key.into(), inner));
            Some(format!("HashSet::from([{}])", all(items.collect())?))
        }
        _ => None,
    }
}

/// Written again before the function, which is kept as text.
fn comment(about: &str) -> String {
    let lines = about.lines();
    lines.map(|line| format!("/// {line}\n")).collect()
}

fn quote(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            '\\' | '"' | '{' | '}' => out.extend(['\\', c]),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn type_name(ty: &Type) -> Option<String> {
    Some(match ty {
        Type::Bool => "bool".to_owned(),
        Type::Int => "int".to_owned(),
        Type::Float => "float".to_owned(),
        Type::Str => "str".to_owned(),
        Type::Path => "path".to_owned(),
        Type::List(inner) => format!("List<{}>", type_name(inner)?),
        Type::Option(inner) => format!("Option<{}>", type_name(inner)?),
        Type::Map(of) => format!("HashMap<{}, {}>", type_name(&of.0)?, type_name(&of.1)?),
        Type::Set(inner) => format!("HashSet<{}>", type_name(inner)?),
        _ => return None,
    })
}
