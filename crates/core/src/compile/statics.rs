//! `static` items: a value for the whole file.

use std::collections::HashMap;

use crate::ast::Static;
use crate::bytecode::{self, Code, Op};
use crate::diag::{Diag, Span};
use crate::types::Type;

use super::modules::Key;
use super::{Compiler, Frame};

#[derive(Clone)]
pub(super) struct Item {
    pub index: u16,
    pub ty: Type,
    pub public: bool,
    span: Span,
}

impl<'s> Compiler<'s> {
    /// Their types, so that functions can use them.
    pub(super) fn static_type(&mut self, index: u16, def: &Static<'s>) {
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
        let key = (self.module, name);
        let item = Item {
            index,
            ty,
            public: def.public,
            span,
        };
        let known = self.functions.contains_key(&key);
        if self.statics.insert(key, item).is_some() || known {
            self.error(span, format!("`{name}` is already defined"));
        }
    }

    /// Makes a function that computes the value.
    pub(super) fn static_value(&mut self, def: &Static<'s>) {
        let ty = self.statics[&(self.module, def.name.text)].ty.clone();
        let ret = Type::result(ty.clone());
        self.frames.push(Frame::new(ret.clone()));
        self.body(&ret, def.value.span, |c, dst| {
            let got = c.expr(&def.value, Some(&ty), dst);
            c.expect(def.value.span, &ty, &got);
            Type::result(ty)
        });
        self.static_funcs.push(bytecode::Static {
            name: self.full_name(self.module, def.name.text),
            func: self.funcs.len() as u16,
        });
        let func = self.end_function();
        self.funcs.push(func);
    }
}

/// Those that need themselves, and so could never be computed.
pub(super) fn circles(code: &Code, statics: &HashMap<Key, Item>) -> Vec<Diag> {
    let mut found = Vec::new();
    for ((_, name), Item { index, span, .. }) in statics {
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
