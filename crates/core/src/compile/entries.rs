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
        let functions = self.commands_in(script, "");
        if let Some(span) = script.body.first()
            && (functions || self.form != Form::Loose)
        {
            let main = script.functions.iter().any(|def| def.name.text == "main");
            let diag = Diag::new(span, "code belongs in a function");
            self.diags.push(diag.help(match main {
                true => "move this into `main`, or into another function",
                false => "put it in `fn main() { ... }`, which runs when the script starts",
            }));
        }
        functions || self.form != Form::Loose
    }

    /// Finds the commands of a module, which have `prefix` before their name.
    /// Returns whether there is something to start.
    pub(super) fn commands_in(&mut self, script: &Script<'s>, prefix: &str) -> bool {
        let module = self.module;
        let mut commands = false;
        let mut main = None;
        for def in &script.functions {
            let is_main = def.name.text == "main";
            let runs_main = !prefix.is_empty() || self.given.is_none();
            if is_main && runs_main {
                main = Some(def);
            } else if is_main || !def.command {
                continue;
            }
            commands |= !is_main;
            self.check_result(def);
            let mut entry = self.entry(def);
            entry.name = match is_main {
                true => prefix.trim_end().to_owned(),
                false => format!("{prefix}{}", entry.name),
            };
            if !def.systems.is_here() {
                self.elsewhere.push((entry.name, def.systems));
            } else if entry.name.is_empty() {
                self.main = Some(entry);
            } else {
                self.entries.push(entry);
            }
        }
        for def in script.mods.iter().filter(|def| def.command) {
            let (Some(inner), Some(child)) = (&def.script, self.child(module, def.name.text))
            else {
                continue;
            };
            let name = typed(def.name.text);
            let mut own = script.functions.iter().filter(|f| f.command);
            if own.any(|f| typed(f.name.text) == name) {
                let message = format!("`{name}` is both a command and a module with commands");
                self.error(def.name.span, message);
            }
            self.module = child;
            commands |= self.commands_in(inner, &format!("{prefix}{name} "));
            self.module = module;
        }
        let param = main.and_then(|main| main.params.first());
        if let (Some(param), true) = (param, commands) {
            let message = "`main` takes nothing in a script with commands";
            let diag = Diag::new(param.name.span, message);
            self.diags
                .push(diag.help("it runs when no command is given, so there are no arguments"));
        }
        commands || main.is_some()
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
                "nothing can use the result of a command: write `-> Result<()>` or none, or `pub(crate) fn {name}` if it is for other modules"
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
            at: def.name.span.start,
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
