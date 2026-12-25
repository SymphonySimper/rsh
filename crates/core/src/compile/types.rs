//! What types mean, and what to say when they do not fit.

use crate::ast::{Name, TypeExpr, TypeKind};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::Compiler;
use super::modules::STD;

impl<'s> Compiler<'s> {
    /// Replaces every inferred part of a type with what it turned out to be.
    /// `None` if nothing decided some part, as in `[]`.
    pub(super) fn settle(&self, ty: &Type) -> Option<Type> {
        Some(match self.types.resolve(ty) {
            Type::List(t) => Type::list(self.settle(&t)?),
            Type::Map(t) => Type::map(self.settle(&t.0)?, self.settle(&t.1)?),
            Type::Set(t) => Type::set(self.settle(&t)?),
            Type::Option(t) => Type::option(self.settle(&t)?),
            Type::Result(t) => Type::result(self.settle(&t)?),
            Type::Task(t) => Type::task(self.settle(&t)?),
            Type::Var(_) => return None,
            ty => ty,
        })
    }

    pub(super) fn name_type(&mut self, name: Name<'s>, ty: Type, public: bool) {
        const BUILT_IN: [&str; 11] = [
            "Command",
            "Duration",
            "Error",
            "ExitStatus",
            "HashMap",
            "HashSet",
            "Instant",
            "List",
            "Option",
            "Result",
            "Task",
        ];
        let key = (self.module, name.text);
        let built_in = BUILT_IN.contains(&name.text) || self.named.contains_key(&(STD, name.text));
        if built_in || self.named.insert(key, (ty, public)).is_some() {
            self.error(
                name.span,
                format!("type `{}` is already defined", name.text),
            );
        } else if !name.text.starts_with(|c: char| c.is_ascii_uppercase()) {
            self.error(
                name.span,
                "type names start with a capital letter".to_owned(),
            );
        }
    }

    pub(super) fn type_expr(&mut self, ty: &TypeExpr<'s>) -> Type {
        let (name, args) = match &ty.kind {
            TypeKind::Unit => return Type::Unit,
            TypeKind::Fn(params, ret) => {
                let params = params.iter().map(|p| self.type_expr(p)).collect();
                let ret = ret.as_ref().map_or(Type::Unit, |ret| self.type_expr(ret));
                return Type::func(params, ret);
            }
            TypeKind::Named(path, args) if path.outer.is_empty() => (path.name.text, args),
            TypeKind::Named(path, args) => {
                if !args.is_empty() {
                    self.error(ty.span, "this type does not take others".to_owned());
                }
                return self
                    .find_type(&path.outer, path.name)
                    .unwrap_or_else(|diag| {
                        self.diags.push(diag);
                        Type::Unknown
                    });
            }
        };
        let wrap: Option<fn(Type) -> Type> = match name {
            "HashSet" => Some(Type::set),
            "List" => Some(Type::list),
            "Option" => Some(Type::option),
            "Result" => Some(Type::result),
            "Task" => Some(Type::task),
            _ => None,
        };
        if name == "HashMap" {
            let [key, value] = args.as_slice() else {
                let message = "`HashMap` takes two types, as in `HashMap<str, int>`";
                self.error(ty.span, message.to_owned());
                return Type::Unknown;
            };
            let (key, value) = (self.type_expr(key), self.type_expr(value));
            self.key_later.push((ty.span, key.clone()));
            let full = Type::map(key, value);
            self.nest_later.push((ty.span, full.clone()));
            return full;
        }
        if let Some(wrap) = wrap {
            let [inner] = args.as_slice() else {
                self.error(
                    ty.span,
                    format!("`{name}` takes one type, such as `{name}<str>`"),
                );
                return Type::Unknown;
            };
            let full = wrap(self.type_expr(inner));
            if let Type::Set(key) = &full {
                self.key_later.push((ty.span, Type::clone(key)));
            }
            self.nest_later.push((ty.span, full.clone()));
            return full;
        }
        let found = match name {
            "int" => Type::Int,
            "float" => Type::Float,
            "bool" => Type::Bool,
            "str" => Type::Str,
            "path" => Type::Path,
            "Error" => Type::Error,
            "Command" => Type::Command,
            "ExitStatus" => Type::ExitStatus,
            "Duration" => Type::Duration,
            "Instant" => Type::Instant,
            _ => self
                .find_type(
                    &[],
                    Name {
                        text: name,
                        span: ty.span,
                    },
                )
                .unwrap_or_else(|diag| {
                    self.diags.push(match name {
                        "String" | "string" => diag.help("the text type is `str`"),
                        "i32" | "i64" | "u32" | "u64" | "usize" => diag.help("use `int`"),
                        "f32" | "f64" => diag.help("use `float`"),
                        "Vec" => diag.help("use `List`"),
                        "BTreeMap" => diag.help("use `HashMap`, and `.keys().sorted()`"),
                        "BTreeSet" => diag.help("use `HashSet`, and `.to_list().sorted()`"),
                        "Path" | "PathBuf" => diag.help("use `path`"),
                        _ => diag,
                    });
                    Type::Unknown
                }),
        };
        if !args.is_empty() && found != Type::Unknown {
            self.error(ty.span, format!("`{name}` does not take type arguments"));
        }
        found
    }

    /// How a type is written in a script.
    pub(super) fn show(&self, ty: &Type) -> String {
        match self.types.resolve(ty) {
            Type::Unit => "()".to_owned(),
            Type::Bool => "bool".to_owned(),
            Type::Int => "int".to_owned(),
            Type::Float => "float".to_owned(),
            Type::Str => "str".to_owned(),
            Type::Path => "path".to_owned(),
            Type::Error => "Error".to_owned(),
            Type::List(t) => format!("List<{}>", self.show(&t)),
            Type::Map(t) => format!("HashMap<{}, {}>", self.show(&t.0), self.show(&t.1)),
            Type::Set(t) => format!("HashSet<{}>", self.show(&t)),
            Type::Option(t) => format!("Option<{}>", self.show(&t)),
            Type::Result(t) => format!("Result<{}>", self.show(&t)),
            Type::Task(t) => format!("Task<{}>", self.show(&t)),
            Type::Command => "Command".to_owned(),
            Type::ExitStatus => "ExitStatus".to_owned(),
            Type::Duration => "Duration".to_owned(),
            Type::Instant => "Instant".to_owned(),
            Type::Prompt => "Prompt".to_owned(),
            Type::Struct(i) => self.structs[i as usize].name.to_owned(),
            Type::Enum(i) => self.enums[i as usize].name.to_owned(),
            Type::Fn(f) => {
                let params: Vec<String> = f.params.iter().map(|p| self.show(p)).collect();
                format!("fn({}) -> {}", params.join(", "), self.show(&f.ret))
            }
            Type::Var(_) | Type::Unknown => "_".to_owned(),
            Type::Never => "!".to_owned(),
        }
    }

    pub(super) fn expect(&mut self, span: Span, want: &Type, got: &Type) {
        // A path is text already. Text has to be made a path, which checks it.
        let as_text = self.types.resolve(want) == Type::Str;
        if as_text && self.types.resolve(got) == Type::Path || self.types.unify(want, got) {
            return;
        }
        let diag = Diag::new(
            span,
            format!("expected `{}`, found `{}`", self.show(want), self.show(got)),
        );
        let (want, got) = (self.types.resolve(want), self.types.resolve(got));
        self.diags.push(match (&want, &got) {
            (_, Type::Command) => diag.help("run it, with `.status()?` or `.output()?`"),
            (Type::Result(want), Type::Result(got))
                if self.types.resolve(want) == Type::Unit
                    && [Type::ExitStatus, signatures::OUTPUT]
                        .contains(&self.types.resolve(got)) =>
            {
                diag.help("fail if the program does: `.status()?.exit_ok()`")
            }
            (_, Type::Result(_) | Type::Option(_))
                if !matches!(want, Type::Result(_) | Type::Option(_)) =>
            {
                diag.help("add `?` to use the value and pass on a failure")
            }
            (Type::Result(_), _) => diag.help("wrap the value: `Ok(...)`"),
            (Type::Option(_), _) => diag.help("wrap the value: `Some(...)`"),
            (Type::Str, Type::Int | Type::Float | Type::Bool) => {
                diag.help("turn it into text with `\"{value}\"`")
            }
            (Type::Path, Type::Str) => diag.help("make it a path with `path(...)`"),
            (Type::Float, Type::Int) => diag.help("convert it with `.to_float()`"),
            (Type::Int, Type::Float) => diag.help("convert it with `.to_int()`"),
            _ => diag,
        });
    }

    pub(super) fn unused(&mut self, span: Span, ty: &Type) {
        let diag = match ty {
            Type::Result(_) => Diag::new(span, "this `Result` is not handled: it may be an error")
                .help("add `?` to stop on failure, or use `match`"),
            Type::Command => Diag::new(span, "this command never runs")
                .help("add `.status()?.exit_ok()?` to run it, and stop if it fails"),
            Type::ExitStatus => Diag::new(span, "nobody looks at this `ExitStatus`")
                .help("add `.exit_ok()?` to stop if the program fails, or test `.success()`"),
            ty if *ty == signatures::OUTPUT => {
                Diag::new(span, "nobody looks at the status in this `Output`")
                    .help("add `.exit_ok()?` to stop if the program fails")
            }
            _ => Diag::new(
                span,
                format!("this value of type `{}` is not used", self.show(ty)),
            )
            .help("print it, or add `;` to ignore it"),
        };
        self.diags.push(diag);
    }

    pub(super) fn check_shown(&mut self, span: Span, ty: &Type) {
        let mut inner = self.types.resolve(ty);
        while let Some(item) = match &inner {
            Type::List(item) => Some(&**item),
            Type::Map(of) => Some(&of.1),
            _ => None,
        } {
            inner = self.types.resolve(item);
        }
        let help = match inner {
            Type::Option(_) => "handle `None` first, with `?`, `match` or `unwrap_or`",
            Type::Result(_) => "handle the error first, with `?` or `match`",
            Type::Fn(_) => "call the function",
            Type::Command => "run it first, with `.status()?` or `.output()?`",
            Type::Task(_) => "use its result, which `.wait()` returns",
            Type::Instant => "show how long ago it was, with `.elapsed()`",
            Type::Unit => "it has no value",
            _ => return,
        };
        let ty = self.show(ty);
        self.diags
            .push(Diag::new(span, format!("`{ty}` cannot be shown as text")).help(help));
    }

    /// Whether `Some(x)` or `Ok(x)` could be confused with the `x` inside.
    pub(super) fn is_nested(&self, ty: &Type) -> bool {
        match self.types.resolve(ty) {
            Type::Option(t) => {
                matches!(self.types.resolve(&t), Type::Option(_)) || self.is_nested(&t)
            }
            Type::Result(t) => {
                matches!(self.types.resolve(&t), Type::Result(_) | Type::Error)
                    || self.is_nested(&t)
            }
            Type::List(t) | Type::Task(t) => self.is_nested(&t),
            Type::Map(t) => self.is_nested(&t.1),
            _ => false,
        }
    }

    /// What in this type cannot be looked up, as a key of a map must be.
    pub(super) fn not_a_key(&self, ty: &Type, depth: u32) -> Option<Type> {
        // Types can contain themselves, so stop at some point.
        if depth > 16 {
            return None;
        }
        let mut inside: Vec<&Type> = Vec::new();
        let ty = self.types.resolve(ty);
        match &ty {
            Type::Unit | Type::Bool | Type::Int | Type::Str | Type::Path => {}
            Type::Var(_) | Type::Never | Type::Unknown => {}
            Type::List(t) | Type::Option(t) => inside.push(t),
            Type::Struct(i) => {
                let fields = self.structs[*i as usize].fields.iter();
                inside.extend(fields.map(|(_, ty)| ty));
            }
            Type::Enum(i) => {
                let variants = self.enums[*i as usize].variants.iter();
                inside.extend(variants.flat_map(|variant| &variant.payload));
            }
            _ => return Some(ty),
        }
        let mut inside = inside.into_iter();
        inside.find_map(|ty| self.not_a_key(ty, depth + 1))
    }

    pub(super) fn contains_fn(&self, ty: &Type, depth: u32) -> bool {
        // Types can contain themselves, so stop at some point.
        if depth > 16 {
            return false;
        }
        match self.types.resolve(ty) {
            Type::Fn(_) => true,
            Type::List(t) | Type::Option(t) | Type::Result(t) | Type::Task(t) => {
                self.contains_fn(&t, depth + 1)
            }
            Type::Map(t) => self.contains_fn(&t.1, depth + 1),
            Type::Struct(i) => self.structs[i as usize]
                .fields
                .iter()
                .any(|(_, ty)| self.contains_fn(ty, depth + 1)),
            _ => false,
        }
    }

    pub(super) fn expect_unit(&mut self, span: Span, ty: &Type) {
        let ty = self.types.resolve(ty);
        if !matches!(ty, Type::Unit | Type::Never | Type::Unknown) {
            self.unused(span, &ty);
        }
    }

    /// The type of an expression that takes one of two branches.
    pub(super) fn join(&mut self, span: Span, a: Type, b: Type) -> Type {
        if self.types.resolve(&a) == Type::Never {
            return b;
        }
        self.expect(span, &a, &b);
        a
    }
}
