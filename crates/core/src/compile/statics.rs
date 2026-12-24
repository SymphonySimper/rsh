//! `static` items: a value for the whole file.

use std::collections::HashMap;

use crate::ast::Script;
use crate::bytecode::{Code, Op, Reg, Static};
use crate::diag::{Diag, Span};
use crate::types::Type;

use super::{Compiler, Frame};

impl<'s> Compiler<'s> {
    /// Their types, so that functions can use them.
    pub(super) fn static_types(&mut self, script: &Script<'s>) {
        for (index, def) in script.statics.iter().enumerate() {
            let (name, span) = (def.name.text, def.name.span);
            let ty = self.type_expr(&def.ty);
            if matches!(ty, Type::Result(_)) {
                let diag = Diag::new(def.ty.span, "a `static` cannot be a `Result`");
                let help = "use `?` in the value: if it fails, the script stops with that error";
                self.diags.push(diag.help(help));
            }
            if self.given.is_some() && self.contains_fn(&ty, 0) {
                let diag = Diag::new(def.ty.span, format!("`{name}` holds a function"));
                self.diags
                    .push(diag.help("values with functions do not last at the prompt: use `fn`"));
            }
            let known = self.functions.contains_key(name);
            let old = self.statics.insert(name, (index as u16, ty, span));
            if known || old.is_some() {
                self.error(span, format!("`{name}` is already defined"));
            }
        }
    }

    /// A function for each, which computes the value.
    pub(super) fn static_values(&mut self, script: &Script<'s>) {
        for def in &script.statics {
            let ty = self.statics[def.name.text].1.clone();
            let ret = Type::result(ty.clone());
            self.frames.push(Frame::new(ret.clone()));
            self.body(&ret, def.value.span, |c, dst| {
                let got = c.expr(&def.value, Some(&ty), dst);
                c.expect(def.value.span, &ty, &got);
                Type::result(ty)
            });
            self.static_funcs.push(Static {
                name: def.name.text.to_owned(),
                func: self.funcs.len() as u16,
            });
            let func = self.end_function();
            self.funcs.push(func);
        }
    }

    pub(super) fn static_name(&mut self, name: &str, dst: Reg, span: Span) -> Option<Type> {
        let (index, ty, _) = self.statics.get(name)?.clone();
        self.emit(Op::Static { dst, index }, span);
        Some(ty)
    }
}

/// Those that need themselves, and so could never be computed.
pub(super) fn circles(code: &Code, statics: &HashMap<&str, (u16, Type, Span)>) -> Vec<Diag> {
    let mut found = Vec::new();
    for (name, (index, _, span)) in statics {
        let func = code.statics[*index as usize].func;
        let uses = |f: &u16| {
            let mut ops = code.funcs[*f as usize].code.iter();
            ops.any(|op| matches!(op, Op::Static { index: used, .. } if used == index))
        };
        if code.reach(vec![func]).iter().any(uses) {
            found.push(Diag::new(*span, format!("`{name}` needs itself")));
        }
    }
    found.sort_by_key(|diag| diag.span.start);
    found
}
