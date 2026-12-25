//! Calls of functions, methods and closures.

use crate::ast::{Expr, ExprKind, Name, Param, StrPart};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::ids::Builtin;
use crate::signatures;
use crate::types::Type;

use super::names::{closest, list};
use super::{Compiler, DISCARD, Found, Frame};

impl<'s> Compiler<'s> {
    /// Compiles arguments into registers next to each other.
    pub(super) fn args(
        &mut self,
        span: Span,
        name: &str,
        params: &[Type],
        args: &[Expr<'s>],
    ) -> Reg {
        if params.len() != args.len() {
            let plural = if params.len() == 1 { "" } else { "s" };
            let (want, got) = (params.len(), args.len());
            self.error(
                span,
                format!("`{name}` takes {want} argument{plural}, but got {got}"),
            );
        }
        let base = self.frame().next;
        for (i, arg) in args.iter().enumerate() {
            let reg = self.alloc(arg.span);
            let want = params.get(i);
            let got = self.expr(arg, want, reg);
            if let Some(want) = want {
                self.expect(arg.span, want, &got);
            }
        }
        base
    }

    pub(super) fn call(
        &mut self,
        callee: &Expr<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        let ExprKind::Name(name) = callee.kind else {
            let (reg, ty) = self.operand(callee);
            return self.call_value(reg, &ty, "this function", args, dst, span);
        };
        match self.lookup(name) {
            Some(Found::Local(reg, ty, _)) => {
                return self.call_value(reg, &ty, name, args, dst, span);
            }
            Some(Found::Capture(..)) => {
                let reg = self.alloc(span);
                let ty = self.name(name, reg, callee.span);
                return self.call_value(reg, &ty, name, args, dst, span);
            }
            None => {}
        }
        let item = Name {
            text: name,
            span: callee.span,
        };
        if let Some(ty) = self.item(self.module, item, Some(args), dst, span) {
            return ty;
        }
        if matches!(name, "Some" | "Ok" | "Err") {
            let [arg] = args else {
                self.error(
                    span,
                    format!("`{name}` takes 1 argument, but got {}", args.len()),
                );
                return Type::Unknown;
            };
            let ty = self.expr(arg, None, dst);
            return match name {
                "Some" => Type::option(ty),
                "Ok" => Type::result(ty),
                _ => {
                    // `Err("text")` and `Err(error)` both work.
                    if self.types.resolve(&ty) != Type::Error {
                        self.expect(arg.span, &Type::Str, &ty);
                        self.emit(Op::MakeErr { dst, src: dst }, span);
                    }
                    Type::result(self.types.fresh())
                }
            };
        }
        if signatures::is_function("", name) {
            return self.builtin_call("", name, args, dst, span);
        }
        for arg in args {
            self.expr(arg, None, DISCARD);
        }
        self.unknown_name(callee.span, name, true)
    }

    /// `fs::read_to_string(file)`, or a mistake in something like it.
    pub(super) fn module_call(
        &mut self,
        module: Name<'s>,
        name: Name<'s>,
        args: Option<&[Expr<'s>]>,
        dst: Reg,
        span: Span,
    ) -> Type {
        let usable = self.check_module(module);
        if usable
            && let Some(args) = args.filter(|_| signatures::is_function(module.text, name.text))
        {
            return self.builtin_call(module.text, name.text, args, dst, span);
        }
        for arg in args.unwrap_or_default() {
            self.expr(arg, None, DISCARD);
        }
        let Some(known) = signatures::functions(module.text).filter(|_| usable) else {
            return Type::Unknown;
        };
        let full = format!("{}::{}", module.text, name.text);
        self.diags.push(if known.contains(&name.text) {
            Diag::new(span, format!("`{full}` is a built-in and must be called")).help(format!(
                "write `{full}()`, or wrap it to pass it along: `|x| {full}(x)`"
            ))
        } else {
            let diag = Diag::new(
                name.span,
                format!("`{}` has no function `{}`", module.text, name.text),
            );
            match closest(name.text, known.iter().copied()) {
                Some(near) => diag.help(format!("did you mean `{}::{near}`?", module.text)),
                None => diag.help(format!("it has {}", list(known))),
            }
        });
        Type::Unknown
    }

    fn builtin_call(
        &mut self,
        module: &str,
        name: &str,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        let builtin = signatures::function(module, name, &mut self.types);
        let builtin = builtin.expect("the caller has looked for it");
        if let Type::Map(of) = &builtin.ret {
            self.key_later.push((span, of.0.clone()));
        } else if let Type::Set(key) = &builtin.ret {
            self.key_later.push((span, Type::clone(key)));
        }
        if builtin.id == Builtin::MapFrom {
            return self.map_from(builtin.ret, args, dst, span);
        }
        let base = self.args(span, name, &builtin.params, args);
        if let (Builtin::Path, [arg]) = (builtin.id, args) {
            self.check_path(arg, false);
        }
        if let (Builtin::Has, [arg]) = (builtin.id, args)
            && let ExprKind::Str(parts) = &arg.kind
            && let [StrPart::Text(name)] = parts.as_slice()
        {
            self.optional.push(name.clone());
        }
        if matches!(
            builtin.id,
            Builtin::Print | Builtin::PrintErr | Builtin::Choose
        ) && let (Some(param), Some(arg)) = (builtin.params.last(), args.last())
        {
            self.show_later.push((arg.span, param.clone()));
        }
        let op = Op::Builtin {
            dst,
            base,
            id: builtin.id,
        };
        self.emit(op, span);
        builtin.ret
    }

    /// `HashMap::from([(key, value), ...])`.
    fn map_from(&mut self, ty: Type, args: &[Expr<'s>], dst: Reg, span: Span) -> Type {
        let (
            [
                Expr {
                    kind: ExprKind::List(pairs),
                    ..
                },
            ],
            Type::Map(of),
        ) = (args, &ty)
        else {
            let diag = Diag::new(span, "`HashMap::from` takes the pairs themselves");
            let help = "write `HashMap::from([(\"a\", 1), (\"b\", 2)])`, or use `insert` in a loop";
            self.diags.push(diag.help(help));
            return ty;
        };
        let old = self.alloc(span);
        let base = self.alloc(span);
        let id = Builtin::MapNew;
        self.emit(
            Op::Builtin {
                dst: base,
                base,
                id,
            },
            span,
        );
        for pair in pairs {
            let ExprKind::Pair(key, value) = &pair.kind else {
                let diag = Diag::new(pair.span, "this is not a key with its value");
                self.diags.push(diag.help("write both, as in `(\"a\", 1)`"));
                continue;
            };
            self.scoped(|c| {
                for (expr, want) in [(key, &of.0), (value, &of.1)] {
                    let reg = c.alloc(expr.span);
                    let got = c.expr(expr, Some(want), reg);
                    c.expect(expr.span, want, &got);
                }
            });
            let id = Builtin::Insert;
            self.emit(Op::Builtin { dst: old, base, id }, pair.span);
        }
        self.emit(Op::Take { dst, src: base }, span);
        ty
    }

    pub(super) fn call_value(
        &mut self,
        callee: Reg,
        ty: &Type,
        name: &str,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        let function = match self.types.resolve(ty) {
            Type::Fn(function) => function,
            Type::Unknown => return Type::Unknown,
            Type::Var(_) => {
                let params: Vec<Type> = args.iter().map(|_| self.types.fresh()).collect();
                let ret = self.types.fresh();
                let known = Type::func(params, ret);
                self.types.unify(ty, &known);
                return self.call_value(callee, &known, name, args, dst, span);
            }
            other => {
                let other = self.show(&other);
                self.error(span, format!("`{name}` is a `{other}`, not a function"));
                return Type::Unknown;
            }
        };
        let base = self.args(span, name, &function.params, args);
        // The closure itself goes after its arguments.
        self.alloc(span);
        self.emit(Op::CallValue { dst, base, callee }, span);
        function.ret.clone()
    }

    pub(super) fn method(
        &mut self,
        recv: &Expr<'s>,
        name: Name<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        let changes = signatures::CHANGING.contains(&name.text);
        if changes && let Some(ty) = self.mutating(recv, name, args, dst, span) {
            return ty;
        }
        let base = self.alloc(recv.span);
        let ty = self.expr(recv, None, base);
        let ty = self.types.resolve(&ty);
        // A closure in a field is called like a method: `task.run(1)`.
        if let Type::Struct(index) = ty {
            let info = &self.structs[index as usize];
            if info.fields.iter().any(|(field, _)| *field == name.text)
                && let Some((index, ty)) = self.field(&ty, name)
            {
                let callee = self.alloc(span);
                let op = Op::Field {
                    dst: callee,
                    src: base,
                    index,
                };
                self.emit(op, span);
                return self.call_value(callee, &ty, name.text, args, dst, span);
            }
        }
        let Some(method) = signatures::method(&ty, name.text, &mut self.types) else {
            for arg in args {
                self.expr(arg, None, DISCARD);
            }
            match ty {
                Type::Unknown | Type::Never => {}
                Type::Var(_) => self.unclear(recv.span),
                _ => {
                    let owner = self.show(&ty);
                    let diag = Diag::new(
                        name.span,
                        format!("`{owner}` has no method `{}`", name.text),
                    );
                    self.diags.push(match (&ty, name.text) {
                        (Type::Option(_) | Type::Result(_), _) => {
                            diag.help("use the value inside with `?` or `match`")
                        }
                        (Type::Command, "run" | "spawn" | "exec") => {
                            diag.help("use `.status()?.exit_ok()?`")
                        }
                        (Type::Command, "arg" | "args") => {
                            diag.help("write arguments in the text: `cmd!(\"ls {dir} {..more}\")`")
                        }
                        (Type::List(_), "append") => diag.help("use `extend`"),
                        (_, "sort") => diag.help("use `sorted()`, which returns a new list"),
                        (Type::Path, text)
                            if signatures::method_names(&Type::Str).contains(&text) =>
                        {
                            diag.help("a path is not plain text: use `.to_str()` first")
                        }
                        (_, "to_string" | "to_str") => diag.help("use `\"{value}\"`"),
                        (Type::Map(_) | Type::Set(_), "iter" | "into_iter") => {
                            diag.help("go through it as it is: `for x in ...`")
                        }
                        (Type::Map(_), "contains") => diag.help("use `contains_key`"),
                        (Type::Map(_), "entry") => {
                            diag.help("use `map.insert(key, map.get(key).unwrap_or(0) + 1)`")
                        }
                        (_, "iter" | "into_iter" | "collect" | "clone") => {
                            diag.help("rsh does not need it: remove it")
                        }
                        _ => diag,
                    });
                }
            }
            return Type::Unknown;
        };
        self.args(span, name.text, &method.params, args);
        match method.id {
            Builtin::Sorted | Builtin::SortedBy => {
                let key = match method.params.first().map(|p| self.types.resolve(p)) {
                    Some(Type::Fn(by)) => by.ret.clone(),
                    _ => match &ty {
                        Type::List(item) => Type::clone(item),
                        _ => Type::Unknown,
                    },
                };
                let key = self.types.resolve(&key);
                if !matches!(
                    key,
                    Type::Int
                        | Type::Float
                        | Type::Str
                        | Type::Path
                        | Type::Bool
                        | Type::Duration
                        | Type::Unknown
                        | Type::Var(_)
                ) {
                    let key = self.show(&key);
                    self.diags.push(
                        Diag::new(name.span, format!("`{key}` values have no order"))
                            .help("sort by a number or text: `sorted_by(|x| x.size)`"),
                    );
                }
            }
            Builtin::CommandPipe => {
                if let [arg] = args {
                    self.check_pipe(recv, arg);
                }
            }
            Builtin::ListContains => self.compare_later.push((span, ty.clone())),
            _ => {}
        }
        let op = Op::Builtin {
            dst,
            base,
            id: method.id,
        };
        self.emit(op, span);
        method.ret
    }

    pub(super) fn closure(
        &mut self,
        params: &[Param<'s>],
        body: &Expr<'s>,
        want: Option<&Type>,
        dst: Reg,
        span: Span,
    ) -> Type {
        let wanted = match want.map(|ty| self.types.resolve(ty)) {
            Some(Type::Fn(f)) if f.params.len() == params.len() => Some(f),
            _ => None,
        };
        let mut param_types = Vec::with_capacity(params.len());
        for (i, param) in params.iter().enumerate() {
            let hint = wanted.as_ref().map(|f| f.params[i].clone());
            let ty = match (&param.ty, hint) {
                (Some(ty), _) => self.type_expr(ty),
                (None, Some(hint)) => hint,
                (None, None) => self.types.fresh(),
            };
            param_types.push(ty);
        }
        let ret = match &wanted {
            Some(f) => f.ret.clone(),
            None => self.types.fresh(),
        };

        let index = self.funcs.len() as u16;
        self.funcs.push(None);
        self.frames.push(Frame::new(ret.clone()));
        for (param, ty) in params.iter().zip(&param_types) {
            self.param(param, ty.clone());
        }
        // The register that holds the closure, for reading its captures.
        self.alloc(span);
        self.body(&ret, body.span, |c, dst| c.expr(body, Some(&ret), dst));
        let captures: Vec<&str> = self.frame().captures.iter().map(|(n, _)| *n).collect();
        self.funcs[index as usize] = self.end_function();

        let base = self.frame().next;
        for name in captures {
            let reg = self.alloc(span);
            self.name(name, reg, span);
        }
        let op = Op::Closure {
            dst,
            base,
            func: index,
        };
        self.emit(op, span);
        Type::func(param_types, ret)
    }
}
