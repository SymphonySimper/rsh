//! What can be started from outside: each `pub fn`, and `main`.

use crate::ast::{Function, Script};
use crate::diag::{Diag, Span};
use crate::entry::{Entry, Input, Kind, typed};
use crate::types::Type;

use super::{Compiler, Form};

impl<'s> Compiler<'s> {
    /// Fills in `main` and `entries`. Returns whether the script starts with
    /// one of its functions, and not with loose code.
    pub(super) fn entries(&mut self, script: &Script<'s>) -> bool {
        for def in &script.functions {
            let main = def.name.text == "main";
            if !main && !def.public {
                continue;
            }
            self.check_result(def);
            let entry = self.entry(def);
            if !def.systems.is_here() {
                self.elsewhere.push((entry.name, def.systems));
            } else if main {
                self.main = Some(entry);
            } else {
                self.entries.push(entry);
            }
        }
        let is_command = |def: &Function| def.public && def.name.text != "main";
        let commands = script.functions.iter().any(is_command);
        let main = script.functions.iter().find(|def| def.name.text == "main");
        let param = main.and_then(|main| main.params.first());
        if let (Some(param), true) = (param, commands) {
            let message = "`main` takes nothing in a script with commands";
            let diag = Diag::new(param.name.span, message);
            self.diags
                .push(diag.help("it runs when no command is given, so there are no arguments"));
        }
        let functions = main.is_some() || commands;
        if let Some(span) = script.body.first()
            && (functions || self.form != Form::Loose)
        {
            let diag = Diag::new(span, "code belongs in a function");
            self.diags.push(diag.help(match main {
                Some(_) => "move this into `main`, or into another function",
                None => "put it in `fn main() { ... }`, which runs when the script starts",
            }));
        }
        functions || self.form != Form::Loose
    }

    /// At the prompt, each `pub fn` is a command.
    pub(super) fn public_entries(&mut self, script: &Script<'s>) {
        for def in script.functions.iter().filter(|def| def.public) {
            self.check_result(def);
            let entry = self.entry(def);
            if def.systems.is_here() {
                self.entries.push(entry);
            }
        }
    }

    fn check_result(&mut self, def: &Function<'s>) {
        let name = def.name.text;
        let ret = self.functions[&(self.module, name)].ret.clone();
        let fits = match self.types.resolve(&ret) {
            Type::Unit | Type::Never | Type::Unknown => true,
            Type::Result(inner) => self.types.unify(&inner, &Type::Unit),
            _ => false,
        };
        if !fits {
            let diag = Diag::new(def.name.span, format!("`{name}` has the wrong type"));
            self.diags.push(diag.help(format!(
                "write `fn {name}(...)` or `fn {name}(...) -> Result<()>`, as nothing can use its result"
            )));
        }
    }

    fn entry(&mut self, def: &Function<'s>) -> Entry {
        let signature = self.functions[&(self.module, def.name.text)].clone();
        let mut params: Vec<Input> = Vec::new();
        for (param, ty) in def.params.iter().zip(&signature.params) {
            let span = param.ty.as_ref().map_or(param.name.span, |ty| ty.span);
            let name = typed(param.name.text);
            if name == "help" {
                let message = "`--help` already shows the help: choose another name";
                self.error(param.name.span, message.to_owned());
            }
            let input = Input {
                name,
                kind: self.kind(ty, span),
            };
            let list = params.iter().find(|p| matches!(p.kind, Kind::List(_)));
            if let Some(list) = list.filter(|_| input.is_required()) {
                let message = format!("nothing is left for `{}`", input.name);
                let help = format!("put it before `{}`, which takes the rest", list.name);
                self.diags
                    .push(Diag::new(param.name.span, message).help(help));
            }
            params.push(input);
        }
        Entry {
            name: typed(def.name.text),
            about: def.about.clone(),
            func: signature.index,
            params,
        }
    }

    /// How an argument becomes this type.
    fn kind(&mut self, ty: &Type, span: Span) -> Kind {
        let kind = match self.types.resolve(ty) {
            Type::Bool => Some(Kind::Bool),
            Type::Option(inner) => self.one(&inner).map(|kind| Kind::Option(Box::new(kind))),
            Type::List(inner) => self.one(&inner).map(|kind| Kind::List(Box::new(kind))),
            ty => self.one(&ty),
        };
        kind.unwrap_or_else(|| {
            let name = self.show(ty);
            let diag = Diag::new(span, format!("an argument cannot be `{name}`"));
            self.diags.push(diag.help(
                "it can be a `bool`, or text, a path, a number, an enum without fields, or an `Option` or a `List` of one of these",
            ));
            Kind::Str
        })
    }

    /// How a single value is read.
    fn one(&self, ty: &Type) -> Option<Kind> {
        Some(match self.types.resolve(ty) {
            Type::Int => Kind::Int,
            Type::Float => Kind::Float,
            Type::Str | Type::Unknown => Kind::Str,
            Type::Path => Kind::Path,
            Type::Enum(index) => {
                let variants = &self.enums[index as usize].variants;
                if variants.iter().any(|v| !v.payload.is_empty()) {
                    return None;
                }
                Kind::Choice(variants.iter().map(|v| (typed(v.name), v.shape)).collect())
            }
            _ => return None,
        })
    }
}
