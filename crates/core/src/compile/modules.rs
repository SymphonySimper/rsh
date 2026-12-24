//! Modules of a script: what is in them, and who can see it.

use crate::ast::{Expr, Name, Path, Script, Use};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::names::closest;
use super::{Compiler, DISCARD};

/// The script itself.
pub(super) const ROOT: u16 = 0;
/// Where types that are built in have their names.
pub(super) const STD: u16 = u16::MAX;

/// An item: the module that it is in, and its name.
pub(super) type Key<'s> = (u16, &'s str);

pub(super) struct Module<'s> {
    name: &'s str,
    parent: Option<u16>,
    public: bool,
    /// What it uses of `std`.
    pub uses: Vec<&'s str>,
    pub uses_all: bool,
}

impl<'s> Compiler<'s> {
    /// Numbers a script and the modules in it, each after what it is in.
    pub(super) fn modules<'a>(&mut self, script: &'a Script<'s>) -> Vec<(u16, &'a Script<'s>)> {
        let root = Module {
            name: "",
            parent: None,
            public: true,
            uses: Vec::new(),
            uses_all: self.given.is_some(),
        };
        self.modules.push(root);
        let mut all = vec![(ROOT, script)];
        let mut at = 0;
        while let Some((parent, script)) = all.get(at).copied() {
            at += 1;
            self.module = parent;
            self.uses(&script.uses);
            for def in &script.mods {
                let (name, span) = (def.name.text, def.name.span);
                if signatures::functions(name).is_some() {
                    let diag = Diag::new(span, format!("`{name}` is a module of `std`"));
                    self.diags.push(diag.help("choose another name"));
                }
                if self.child(parent, name).is_some() {
                    self.error(span, format!("module `{name}` is already defined"));
                }
                let Some(script) = &def.script else {
                    let diag = Diag::new(span, "only a file can have modules in other files");
                    self.diags
                        .push(diag.help(format!("write it here: `mod {name} {{ ... }}`")));
                    continue;
                };
                all.push((self.modules.len() as u16, script));
                self.modules.push(Module {
                    name,
                    parent: Some(parent),
                    public: def.public,
                    uses: Vec::new(),
                    uses_all: false,
                });
            }
        }
        self.module = ROOT;
        all
    }

    fn uses(&mut self, uses: &[Use<'s>]) {
        for name in uses {
            match name {
                Use::All => self.this_module().uses_all = true,
                Use::Module(name) if signatures::is_type(name.text) => {
                    let diag = Diag::new(name.span, format!("`{}` is a type", name.text));
                    self.diags
                        .push(diag.help("it is always there: remove it here"));
                }
                Use::Module(name) if signatures::functions(name.text).is_some() => {
                    self.this_module().uses.push(name.text);
                }
                Use::Module(name) => {
                    let diag = self.unknown_module(*name, "module");
                    self.diags.push(diag);
                }
            }
        }
    }

    /// The module of the code that is being checked.
    pub(super) fn this_module(&mut self) -> &mut Module<'s> {
        &mut self.modules[self.module as usize]
    }

    pub(super) fn child(&self, parent: u16, name: &str) -> Option<u16> {
        let found = |module: &Module| module.parent == Some(parent) && module.name == name;
        self.modules
            .iter()
            .position(found)
            .map(|index| index as u16)
    }

    pub(super) fn children(&self, parent: u16) -> impl Iterator<Item = &'s str> {
        let modules = self.modules.iter();
        let children = modules.filter(move |module| module.parent == Some(parent));
        children.map(|module| module.name)
    }

    /// As in `web::build`, for something in the module.
    pub(super) fn full_name(&self, module: u16, name: &str) -> String {
        let mut full = name.to_owned();
        let mut at = &self.modules[module as usize];
        while let Some(parent) = at.parent {
            full = format!("{}::{full}", at.name);
            at = &self.modules[parent as usize];
        }
        full
    }

    /// Whether the code here can use what is in `module`. As in Rust, that is
    /// so if it is `pub`, or if this is the same module or one inside it.
    fn sees(&self, module: u16, public: bool) -> bool {
        let mut at = Some(self.module);
        while let Some(index) = at {
            if index == module {
                return true;
            }
            at = self.modules[index as usize].parent;
        }
        public
    }

    fn private(&self, module: u16, name: Name<'s>) -> Diag {
        let full = self.full_name(module, name.text);
        let diag = Diag::new(name.span, format!("`{full}` is private"));
        diag.help("write `pub` before it to use it outside of its module")
    }

    /// Finds the module that these names lead to, from here.
    pub(super) fn find_module(&self, path: &[Name<'s>]) -> Result<u16, Diag> {
        let mut at = self.module;
        for (i, name) in path.iter().enumerate() {
            let above = path[..i].iter().all(|name| name.text == "super");
            at = match name.text {
                "crate" if i == 0 => ROOT,
                "self" if i == 0 => at,
                "super" if above => self.modules[at as usize]
                    .parent
                    .ok_or_else(|| Diag::new(name.span, "there is no module around this one"))?,
                text => {
                    let child = self.child(at, text);
                    let child =
                        child.ok_or_else(|| self.unknown_module(*name, "enum or module"))?;
                    if !self.sees(at, self.modules[child as usize].public) {
                        return Err(self.private(at, *name));
                    }
                    child
                }
            };
        }
        Ok(at)
    }

    /// Finds a struct or an enum, which can be in another module.
    pub(super) fn find_type(&self, outer: &[Name<'s>], name: Name<'s>) -> Result<Type, Diag> {
        let module = self.find_module(outer)?;
        let own = self.named.get(&(module, name.text));
        let found = own.or_else(|| {
            self.named
                .get(&(STD, name.text))
                .filter(|_| outer.is_empty())
        });
        let Some((ty, public)) = found else {
            return Err(Diag::new(
                name.span,
                format!("unknown type `{}`", name.text),
            ));
        };
        if !self.sees(module, *public) {
            return Err(self.private(module, name));
        }
        Ok(ty.clone())
    }

    /// `Enum::Variant` or `module::name`, with the arguments if it is called.
    pub(super) fn path(
        &mut self,
        path: &Path<'s>,
        args: Option<&[Expr<'s>]>,
        dst: Reg,
        span: Span,
    ) -> Type {
        let name = path.name;
        if let Some((last, outer)) = path.outer.split_last() {
            if let Ok(Type::Enum(index)) = self.find_type(outer, *last) {
                return self.make_variant(index, name, args.unwrap_or_default(), dst, span);
            }
            // The compiler refuses a module with a name from `std`.
            if outer.is_empty() && signatures::functions(last.text).is_some() {
                return self.module_call(*last, name, args, dst, span);
            }
        }
        let missing = match self.find_module(&path.outer) {
            Ok(module) => match self.item(module, name, args, dst, span) {
                Some(ty) => return ty,
                None => self.no_item(module, name),
            },
            Err(diag) => diag,
        };
        self.diags.push(missing);
        for arg in args.unwrap_or_default() {
            self.expr(arg, None, DISCARD);
        }
        Type::Unknown
    }

    fn no_item(&self, module: u16, name: Name<'s>) -> Diag {
        let items = self.functions.keys().chain(self.statics.keys());
        let items = items.filter(|(at, _)| *at == module).map(|(_, item)| *item);
        let place = self.full_name(module, "");
        let place = place.trim_end_matches("::");
        let message = match place {
            "" => format!("the script has no `{}`", name.text),
            _ => format!("`{place}` has no `{}`", name.text),
        };
        let diag = Diag::new(name.span, message);
        match closest(name.text, items) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None => diag,
        }
    }

    /// Uses or calls a function or a `static`. `None` if there is none.
    pub(super) fn item(
        &mut self,
        module: u16,
        name: Name<'s>,
        args: Option<&[Expr<'s>]>,
        dst: Reg,
        span: Span,
    ) -> Option<Type> {
        let text = name.text;
        if let Some(item) = self.statics.get(&(module, text)).cloned() {
            if !self.sees(module, item.public) {
                self.diags.push(self.private(module, name));
            }
            let index = item.index;
            let Some(args) = args else {
                self.emit(Op::Static { dst, index }, span);
                return Some(item.ty);
            };
            let reg = self.alloc(span);
            self.emit(Op::Static { dst: reg, index }, span);
            return Some(self.call_value(reg, &item.ty, text, args, dst, span));
        }
        let function = self.function(module, name)?;
        if !self.sees(module, function.public) {
            self.diags.push(self.private(module, name));
        }
        let func = function.index;
        let Some(args) = args else {
            self.emit(Op::Closure { dst, base: 0, func }, span);
            return Some(Type::func(function.params, function.ret));
        };
        let base = self.args(span, text, &function.params, args);
        self.emit(Op::Call { dst, base, func }, span);
        Some(function.ret)
    }
}
