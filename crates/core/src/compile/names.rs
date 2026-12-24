//! Finding what a name stands for, and suggesting one that is close.

use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::{Compiler, Found};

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

    pub(super) fn unknown_name(&mut self, span: Span, name: &str, called: bool) -> Type {
        let mut known: Vec<&str> = self.functions.keys().copied().collect();
        if called {
            known.extend(signatures::FUNCTIONS);
        }
        for frame in &self.frames {
            known.extend(frame.locals.iter().map(|l| l.name));
        }
        let what = if called { "function" } else { "variable" };
        let diag = Diag::new(span, format!("unknown {what} `{name}`"));
        self.diags.push(match closest(name, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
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
        if let Some(function) = self.functions.get(name).cloned() {
            let op = Op::Closure {
                dst,
                base: 0,
                func: function.index,
            };
            self.emit(op, span);
            return Type::func(function.params, function.ret);
        }
        if signatures::FUNCTIONS.contains(&name) {
            self.diags.push(
                Diag::new(span, format!("`{name}` is a built-in and must be called"))
                    .help(format!("to pass it along, wrap it: `|x| {name}(x)`")),
            );
            return Type::Unknown;
        }
        self.unknown_name(span, name, false)
    }
}

/// The known name most like `name`, if any is close enough.
pub(super) fn closest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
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
