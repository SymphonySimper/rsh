//! Finding what a name stands for, and suggesting one that is close.

use crate::ast::{Name, Use};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::{Compiler, Form, Found, Signature};

impl<'s> Compiler<'s> {
    /// Finds a variable in the function `level`, or captures it from outside.
    pub(super) fn find(&mut self, level: usize, name: &str) -> Option<Found> {
        let frame = &self.frames[level];
        if let Some(local) = frame.locals.iter().rev().find(|l| l.name == name) {
            return Some(Found::Local(local.reg, local.ty.clone(), local.mutable));
        }
        if let Some(i) = frame.captures.iter().position(|(n, _)| *n == name) {
            return Some(Found::Capture(i as u16, frame.captures[i].1.clone()));
        }
        let outer = level.checked_sub(1)?;
        // The name must live as long as the script, so take it from its owner.
        let (Found::Local(_, ty, _) | Found::Capture(_, ty)) = self.find(outer, name)?;
        let owned = self.frames[..level].iter().rev().find_map(|frame| {
            let local = frame.locals.iter().rev().find(|l| l.name == name);
            local.map(|l| l.name)
        })?;
        let frame = &mut self.frames[level];
        frame.captures.push((owned, ty.clone()));
        Some(Found::Capture(frame.captures.len() as u16 - 1, ty))
    }

    pub(super) fn lookup(&mut self, name: &str) -> Option<Found> {
        self.find(self.frames.len() - 1, name)
    }

    /// Finds a function, which must exist wherever its caller does.
    pub(super) fn function(&mut self, name: &str, span: Span) -> Option<Signature> {
        let function = self.functions.get(name)?.clone();
        let missing = self.systems.without(function.systems);
        if !missing.is_empty() {
            let message = format!("`{name}` does not exist on {}", list(&missing.names()));
            self.diags.push(Diag::new(span, message).help(format!(
                "write a `{name}` for it too, or only call it in a function for {}",
                list(&function.systems.names())
            )));
        }
        Some(function)
    }

    pub(super) fn unknown_name(&mut self, span: Span, name: &str, called: bool) -> Type {
        let mut known: Vec<&str> = self.functions.keys().copied().collect();
        if called {
            known.extend(signatures::functions("").unwrap_or_default());
        }
        known.extend(self.statics.keys());
        for frame in &self.frames {
            known.extend(frame.locals.iter().map(|l| l.name));
        }
        let what = if called { "function" } else { "variable" };
        let diag = Diag::new(span, format!("unknown {what} `{name}`"));
        self.diags.push(match closest(name, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None if called && let Some(module) = signatures::module_with(name) => {
                diag.help(match self.has_module(module) {
                    true => format!("it is `{module}::{name}`"),
                    false => format!("it is `{module}::{name}`, after `use std::{module};`"),
                })
            }
            None if signatures::functions(name).is_some() => diag.help(format!(
                "`{name}` is a module: use what is in it, as in `{name}::...`"
            )),
            None if name == "println" => diag.help("use `print`"),
            None if name == "eprintln" => diag.help("use `eprint`"),
            None => diag,
        });
        Type::Unknown
    }

    pub(super) fn name(&mut self, name: &str, dst: Reg, span: Span) -> Type {
        match self.lookup(name) {
            Some(Found::Local(src, ty, _)) => {
                if src != dst {
                    self.emit(Op::Copy { dst, src }, span);
                }
                return ty;
            }
            Some(Found::Capture(index, ty)) => {
                let closure = self.frame().params;
                let op = Op::Capture {
                    dst,
                    closure,
                    index,
                };
                self.emit(op, span);
                return ty;
            }
            None => {}
        }
        if name == "None" {
            self.emit(Op::None { dst }, span);
            return Type::option(self.types.fresh());
        }
        if let Some(ty) = self.static_name(name, dst, span) {
            return ty;
        }
        if let Some(function) = self.function(name, span) {
            let op = Op::Closure {
                dst,
                base: 0,
                func: function.index,
            };
            self.emit(op, span);
            return Type::func(function.params, function.ret);
        }
        if signatures::is_function("", name) {
            self.diags.push(
                Diag::new(span, format!("`{name}` is a built-in and must be called"))
                    .help(format!("to pass it along, wrap it: `|x| {name}(x)`")),
            );
            return Type::Unknown;
        }
        self.unknown_name(span, name, false)
    }
}

impl<'s> Compiler<'s> {
    pub(super) fn uses(&mut self, uses: &[Use<'s>]) {
        for name in uses {
            match name {
                Use::All => self.all_modules = true,
                Use::Module(name) if signatures::functions(name.text).is_some() => {
                    self.modules.push(name.text);
                }
                Use::Module(name) => {
                    self.unknown_module(*name, "module");
                }
            }
        }
    }

    fn has_module(&self, name: &str) -> bool {
        self.all_modules || self.modules.contains(&name)
    }

    /// Reports a module that is unknown, or that the script does not `use`.
    pub(super) fn check_module(&mut self, name: Name<'s>) -> bool {
        if signatures::functions(name.text).is_none() {
            self.unknown_module(name, "enum or module");
            return false;
        }
        if name.text == signatures::SHELL && self.given.is_none() && self.form != Form::Config {
            let diag = Diag::new(name.span, "the module `shell` is not for scripts");
            let help = "it is about the interactive shell: use it at the prompt or in `config.rsh`";
            self.diags.push(diag.help(help));
            return false;
        }
        if !self.has_module(name.text) {
            let text = name.text;
            // Once is enough: the rest of the script is right with it.
            self.modules.push(text);
            let diag = Diag::new(
                name.span,
                format!("the script does not use the module `{text}`"),
            );
            self.diags
                .push(diag.help(format!("add `use std::{text};` at the top")));
        }
        true
    }

    fn unknown_module(&mut self, name: Name<'s>, what: &str) {
        let diag = Diag::new(name.span, format!("unknown {what} `{}`", name.text));
        let modules = signatures::MODULES.iter().map(|(module, _)| *module);
        let enums = self.enums.iter().map(|e| e.name);
        self.diags
            .push(match closest(name.text, modules.chain(enums)) {
                Some(near) => diag.help(format!("did you mean `{near}`?")),
                None => diag,
            });
    }
}

/// `` `a`, `b` and `c` ``
pub(crate) fn list(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// The known name most like `name`, if any is close enough.
pub(crate) fn closest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (name.len() / 3).max(1);
    known
        .into_iter()
        .map(|other| (distance(name, other), other))
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, other)| other)
}

/// How many letters to add, remove, change or swap to get from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut before = vec![0; b.len() + 1];
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let change = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            row[j] = change.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                row[j] = row[j].min(before[j - 2] + 1);
            }
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}
