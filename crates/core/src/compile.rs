//! Checks a script and turns it into bytecode, in one pass.
//!
//! Errors do not stop the pass: the broken part gets the type `Unknown`, which
//! matches anything, so one run reports every mistake once.

use std::collections::HashMap;
use std::sync::Arc;

use crate::ast::*;
use crate::bytecode::*;
use crate::diag::{Diag, Span};
use crate::patterns;
use crate::signatures;
use crate::types::{Type, Unifier};
use crate::value::Value;

/// Stands for "no register": the value is not used.
const DISCARD: Reg = Reg::MAX;

/// Checks a script. Fails with every mistake found, in order.
pub fn compile(script: &Script) -> Result<Program, Vec<Diag>> {
    let mut compiler = Compiler::default();
    compiler.script(script);
    compiler.finish()
}

/// Checks a line typed at the prompt. It can use and change `variables`, which
/// must be in the first registers, and shows its last value.
pub fn compile_line<'s>(
    script: &Script<'s>,
    variables: &'s [Variable],
) -> Result<Program, Vec<Diag>> {
    let mut compiler = Compiler {
        given: Some(variables),
        ..Compiler::default()
    };
    compiler.script(script);
    compiler.finish()
}

#[derive(Clone)]
struct Signature {
    index: u16,
    params: Vec<Type>,
    ret: Type,
}

pub struct StructInfo<'s> {
    pub name: &'s str,
    fields: Vec<(&'s str, Type)>,
    shape: u16,
}

pub struct EnumInfo<'s> {
    pub name: &'s str,
    pub variants: Vec<VariantInfo<'s>>,
}

pub struct VariantInfo<'s> {
    pub name: &'s str,
    pub payload: Vec<Type>,
    shape: u16,
}

struct Local<'s> {
    name: &'s str,
    reg: Reg,
    ty: Type,
    mutable: bool,
}

#[derive(Default)]
struct Loop {
    breaks: Vec<usize>,
    continues: Vec<usize>,
}

/// The function being compiled.
struct Frame<'s> {
    code: Vec<Op>,
    pos: Vec<u32>,
    /// The next free register. Everything below it is in use.
    next: Reg,
    regs: Reg,
    params: Reg,
    locals: Vec<Local<'s>>,
    captures: Vec<(&'s str, Type)>,
    loops: Vec<Loop>,
    ret: Type,
}

impl Frame<'_> {
    fn new(ret: Type) -> Self {
        Self {
            code: Vec::new(),
            pos: Vec::new(),
            next: 0,
            regs: 0,
            params: 0,
            locals: Vec::new(),
            captures: Vec::new(),
            loops: Vec::new(),
            ret,
        }
    }
}

enum Found {
    Local(Reg, Type, bool),
    Capture(u16, Type),
}

/// Somewhere a value can be changed in place, such as `a.items[2]`.
enum Place {
    Local(Reg),
    Field(Box<Place>, u16),
    Index(Box<Place>, Reg),
}

#[derive(Default)]
struct Compiler<'s> {
    types: Unifier,
    diags: Vec<Diag>,
    functions: HashMap<&'s str, Signature>,
    named: HashMap<&'s str, Type>,
    structs: Vec<StructInfo<'s>>,
    enums: Vec<EnumInfo<'s>>,
    frames: Vec<Frame<'s>>,
    /// Types that must turn out to be printable, or not nested.
    show_later: Vec<(Span, Type)>,
    nest_later: Vec<(Span, Type)>,
    compare_later: Vec<(Span, Type)>,

    funcs: Vec<Option<Func>>,
    consts: Vec<Value>,
    shapes: Vec<Shape>,
    commands: Vec<CommandPlan>,
    needs: Vec<(String, Span)>,

    /// The variables of earlier lines, at the prompt.
    given: Option<&'s [Variable]>,
    variables: Vec<Variable>,
}

impl<'s> Compiler<'s> {
    // Setup

    fn script(&mut self, script: &Script<'s>) {
        let entry = signatures::ENTRY_FIELDS;
        self.add_struct("Entry", entry.to_vec());
        self.named.insert("Entry", signatures::ENTRY);

        // Names first, so that types can refer to each other in any order.
        // Shapes are numbered by position, so that adding a type at the prompt
        // does not renumber the shapes that values already use.
        let structs = script.structs.iter().map(|def| (def.span.start, Ok(def)));
        let enums = script.enums.iter().map(|def| (def.span.start, Err(def)));
        let mut defs: Vec<_> = structs.chain(enums).collect();
        defs.sort_by_key(|(start, _)| *start);
        for (_, def) in defs {
            match def {
                Ok(def) => {
                    let index = self.structs.len() as u16;
                    self.name_type(def.name, Type::Struct(index));
                    self.add_struct(def.name.text, Vec::new());
                }
                Err(def) => {
                    let index = self.enums.len() as u16;
                    self.name_type(def.name, Type::Enum(index));
                    let mut variants: Vec<VariantInfo> = Vec::new();
                    for (name, payload) in &def.variants {
                        if variants.iter().any(|v| v.name == name.text) {
                            let message = format!("variant `{}` is already defined", name.text);
                            self.error(name.span, message);
                        }
                        let shape = self.shapes.len() as u16;
                        self.shapes.push(Shape {
                            name: name.text.to_owned(),
                            fields: Vec::new(),
                            len: payload.len() as u16,
                        });
                        variants.push(VariantInfo {
                            name: name.text,
                            payload: Vec::new(),
                            shape,
                        });
                    }
                    self.enums.push(EnumInfo {
                        name: def.name.text,
                        variants,
                    });
                }
            }
        }
        for (i, def) in script.structs.iter().enumerate() {
            let mut fields: Vec<(&str, Type)> = Vec::new();
            for (name, ty) in &def.fields {
                if fields.iter().any(|(other, _)| *other == name.text) {
                    self.error(
                        name.span,
                        format!("field `{}` is already defined", name.text),
                    );
                }
                fields.push((name.text, self.type_expr(ty)));
            }
            let info = &mut self.structs[i + 1];
            let shape = &mut self.shapes[info.shape as usize];
            shape.fields = fields.iter().map(|(name, _)| (*name).to_owned()).collect();
            shape.len = fields.len() as u16;
            info.fields = fields;
        }
        for (i, def) in script.enums.iter().enumerate() {
            for (at, (_, payload)) in def.variants.iter().enumerate() {
                let payload = payload.iter().map(|ty| self.type_expr(ty)).collect();
                self.enums[i].variants[at].payload = payload;
            }
        }

        self.funcs.push(None);
        for def in &script.functions {
            let index = self.funcs.len() as u16;
            self.funcs.push(None);
            let params = def
                .params
                .iter()
                .map(|p| p.ty.as_ref().map_or(Type::Unknown, |ty| self.type_expr(ty)))
                .collect();
            let ret = def.ret.as_ref().map_or(Type::Unit, |ty| self.type_expr(ty));
            let signature = Signature { index, params, ret };
            if self.functions.insert(def.name.text, signature).is_some() {
                self.error(
                    def.name.span,
                    format!("function `{}` is already defined", def.name.text),
                );
            }
        }

        for (i, def) in script.functions.iter().enumerate() {
            let Signature { params, ret, .. } = self.functions[def.name.text].clone();
            self.frames.push(Frame::new(ret.clone()));
            for (param, ty) in def.params.iter().zip(params) {
                self.param(param, ty);
            }
            let end = def.body.tail.as_ref().map_or(def.body.span, |e| e.span);
            self.body(&ret, end, |c, dst| c.block(&def.body, Some(&ret), dst));
            self.funcs[i + 1] = self.end_function();
        }
        self.top_level(script);
    }

    fn top_level(&mut self, script: &Script<'s>) {
        let body = &script.body;
        let ret = Type::result(Type::Unit);
        self.frames.push(Frame::new(ret));
        for variable in self.given.unwrap_or_default() {
            let reg = self.alloc(body.span);
            self.frame().locals.push(Local {
                name: &variable.name,
                reg,
                ty: variable.ty.clone(),
                mutable: variable.mutable,
            });
        }
        let dst = self.alloc(body.span);
        if self.given.is_some() {
            self.prompt_line(body, dst);
        } else if let Some(main) = script.functions.iter().find(|f| f.name.text == "main") {
            let signature = self.functions["main"].clone();
            if let Some(Stmt::Expr {
                expr: Expr { span, .. },
                ..
            })
            | Some(Stmt::Let {
                name: Name { span, .. },
                ..
            }) = body.stmts.first()
            {
                self.diags.push(
                    Diag::new(
                        *span,
                        "a script with `fn main` cannot have code outside functions",
                    )
                    .help("move this into `main`"),
                );
            }
            let ret = self.types.resolve(&signature.ret);
            let fits = match &ret {
                Type::Unit | Type::Never => true,
                Type::Result(inner) => self.types.unify(inner, &Type::Unit),
                _ => false,
            };
            if !fits || !signature.params.is_empty() {
                self.diags.push(
                    Diag::new(main.name.span, "`main` has the wrong type")
                        .help("write `fn main()` or `fn main() -> Result<()>`, and use `args()`"),
                );
            }
            let call = Op::Call {
                dst,
                base: dst + 1,
                func: signature.index,
            };
            self.emit(call, main.name.span);
        } else {
            let ty = self.block(body, Some(&Type::result(Type::Unit)), dst);
            if let Some(tail) = &body.tail {
                match self.types.resolve(&ty) {
                    Type::Unit | Type::Never | Type::Unknown => {}
                    Type::Result(inner) if self.types.unify(&inner, &Type::Unit) => {}
                    other => self.unused(tail.span, &other),
                }
            }
        }
        self.emit(Op::Return { src: dst }, body.span);
        self.funcs[0] = self.end_function();
    }

    /// Like the body of a script, but shows its value and keeps its variables.
    fn prompt_line(&mut self, body: &Block<'s>, dst: Reg) {
        for stmt in &body.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &body.tail {
            let ty = self.expr(tail, Some(&Type::result(Type::Unit)), dst);
            let ty = match self.types.resolve(&ty) {
                Type::Result(_) => {
                    let ty = self.try_op(&ty, dst, tail.span);
                    self.types.resolve(&ty)
                }
                ty => ty,
            };
            if !matches!(ty, Type::Unit | Type::Never | Type::Unknown | Type::Fn(_)) {
                let op = Op::Builtin {
                    dst,
                    base: dst,
                    id: Builtin::Print,
                };
                self.emit(op, tail.span);
            }
        }
        self.emit(Op::Unit { dst }, body.span);
        let locals = std::mem::take(&mut self.frame().locals);
        let given = self.given.unwrap_or_default().len();
        for (i, local) in locals.iter().enumerate() {
            if locals[i + 1..].iter().any(|later| later.name == local.name) {
                continue;
            }
            let end = body.span.end;
            let span = Span {
                start: end.saturating_sub(1),
                end,
            };
            let ty = match self.settle(&local.ty) {
                Some(ty) => ty,
                None => {
                    self.diags.push(
                        Diag::new(span, format!("the type of `{}` is not known", local.name)).help(
                            format!("add it, as in `let {}: List<int> = [];`", local.name),
                        ),
                    );
                    continue;
                }
            };
            if i >= given && self.contains_fn(&ty, 0) {
                self.diags.push(
                    Diag::new(span, format!("`{}` holds a function", local.name))
                        .help("variables with functions do not last at the prompt: use `fn`"),
                );
            }
            self.variables.push(Variable {
                name: local.name.to_owned(),
                ty,
                mutable: local.mutable,
                reg: local.reg,
            });
        }
    }

    /// Replaces every inferred part of a type with what it turned out to be.
    /// `None` if nothing decided some part, as in `[]`.
    fn settle(&self, ty: &Type) -> Option<Type> {
        Some(match self.types.resolve(ty) {
            Type::List(t) => Type::list(self.settle(&t)?),
            Type::Option(t) => Type::option(self.settle(&t)?),
            Type::Result(t) => Type::result(self.settle(&t)?),
            Type::Task(t) => Type::task(self.settle(&t)?),
            Type::Var(_) => return None,
            ty => ty,
        })
    }

    fn finish(mut self) -> Result<Program, Vec<Diag>> {
        for (span, ty) in std::mem::take(&mut self.show_later) {
            self.check_shown(span, &ty);
        }
        for (span, ty) in std::mem::take(&mut self.compare_later) {
            if self.contains_fn(&ty, 0) {
                self.error(span, "functions cannot be compared".to_owned());
            }
        }
        for (span, ty) in std::mem::take(&mut self.nest_later) {
            if self.is_nested(&ty) {
                let ty = self.show(&ty);
                self.diags.push(
                    Diag::new(
                        span,
                        format!("`{ty}` is nested, which rsh does not support"),
                    )
                    .help("handle the inner one first, with `?`, `match` or `unwrap_or`"),
                );
            }
        }
        if !self.diags.is_empty() {
            self.diags.sort_by_key(|d| d.span.start);
            self.diags
                .dedup_by(|a, b| a.span == b.span && a.message == b.message);
            return Err(self.diags);
        }
        Ok(Program {
            code: Arc::new(Code {
                funcs: self.funcs.into_iter().flatten().collect(),
                shapes: self.shapes,
                commands: self.commands,
            }),
            consts: self.consts,
            needs: self.needs,
            variables: self.variables,
        })
    }

    fn add_struct(&mut self, name: &'s str, fields: Vec<(&'s str, Type)>) {
        let shape = self.shapes.len() as u16;
        self.shapes.push(Shape {
            name: name.to_owned(),
            fields: fields.iter().map(|(name, _)| (*name).to_owned()).collect(),
            len: fields.len() as u16,
        });
        self.structs.push(StructInfo {
            name,
            fields,
            shape,
        });
    }

    fn name_type(&mut self, name: Name<'s>, ty: Type) {
        const BUILT_IN: [&str; 8] = [
            "int", "float", "bool", "str", "List", "Option", "Result", "Error",
        ];
        if BUILT_IN.contains(&name.text) || self.named.insert(name.text, ty).is_some() {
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

    fn type_expr(&mut self, ty: &TypeExpr<'s>) -> Type {
        let (name, args) = match &ty.kind {
            TypeKind::Unit => return Type::Unit,
            TypeKind::Fn(params, ret) => {
                let params = params.iter().map(|p| self.type_expr(p)).collect();
                let ret = ret.as_ref().map_or(Type::Unit, |ret| self.type_expr(ret));
                return Type::func(params, ret);
            }
            TypeKind::Named(name, args) => (*name, args),
        };
        let wrap: Option<fn(Type) -> Type> = match name {
            "List" => Some(Type::list),
            "Option" => Some(Type::option),
            "Result" => Some(Type::result),
            "Task" => Some(Type::task),
            _ => None,
        };
        if let Some(wrap) = wrap {
            let [inner] = args.as_slice() else {
                self.error(
                    ty.span,
                    format!("`{name}` takes one type, such as `{name}<str>`"),
                );
                return Type::Unknown;
            };
            let full = wrap(self.type_expr(inner));
            self.nest_later.push((ty.span, full.clone()));
            return full;
        }
        if !args.is_empty() {
            self.error(ty.span, format!("`{name}` does not take type arguments"));
        }
        match name {
            "int" => Type::Int,
            "float" => Type::Float,
            "bool" => Type::Bool,
            "str" => Type::Str,
            "path" => Type::Path,
            "Error" => Type::Error,
            _ => self.named.get(name).cloned().unwrap_or_else(|| {
                let diag = Diag::new(ty.span, format!("unknown type `{name}`"));
                self.diags.push(match name {
                    "String" | "string" => diag.help("the text type is `str`"),
                    "i32" | "i64" | "u32" | "u64" | "usize" => diag.help("use `int`"),
                    "f32" | "f64" => diag.help("use `float`"),
                    "Vec" => diag.help("use `List`"),
                    "Path" | "PathBuf" => diag.help("use `path`"),
                    _ => diag,
                });
                Type::Unknown
            }),
        }
    }

    // Reporting

    fn error(&mut self, span: Span, message: String) {
        self.diags.push(Diag::new(span, message));
    }

    /// How a type is written in a script.
    fn show(&self, ty: &Type) -> String {
        match self.types.resolve(ty) {
            Type::Unit => "()".to_owned(),
            Type::Bool => "bool".to_owned(),
            Type::Int => "int".to_owned(),
            Type::Float => "float".to_owned(),
            Type::Str => "str".to_owned(),
            Type::Path => "path".to_owned(),
            Type::Error => "Error".to_owned(),
            Type::List(t) => format!("List<{}>", self.show(&t)),
            Type::Option(t) => format!("Option<{}>", self.show(&t)),
            Type::Result(t) => format!("Result<{}>", self.show(&t)),
            Type::Task(t) => format!("Task<{}>", self.show(&t)),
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

    fn expect(&mut self, span: Span, want: &Type, got: &Type) {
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

    fn unused(&mut self, span: Span, ty: &Type) {
        let diag = match ty {
            Type::Result(_) => Diag::new(span, "this `Result` is not handled: it may be an error")
                .help("add `?` to stop on failure, or use `match`"),
            _ => Diag::new(
                span,
                format!("this value of type `{}` is not used", self.show(ty)),
            )
            .help("print it, or add `;` to ignore it"),
        };
        self.diags.push(diag);
    }

    fn check_shown(&mut self, span: Span, ty: &Type) {
        let mut inner = self.types.resolve(ty);
        while let Type::List(item) = &inner {
            inner = self.types.resolve(item);
        }
        let help = match inner {
            Type::Option(_) => "handle `None` first, with `?`, `match` or `unwrap_or`",
            Type::Result(_) => "handle the error first, with `?` or `match`",
            Type::Fn(_) => "call the function",
            Type::Task(_) => "use its result, which `.wait()` returns",
            Type::Unit => "it has no value",
            _ => return,
        };
        let ty = self.show(ty);
        self.diags
            .push(Diag::new(span, format!("`{ty}` cannot be shown as text")).help(help));
    }

    /// Whether `Some(x)` or `Ok(x)` could be confused with the `x` inside.
    fn is_nested(&self, ty: &Type) -> bool {
        match self.types.resolve(ty) {
            Type::Option(t) => {
                matches!(self.types.resolve(&t), Type::Option(_)) || self.is_nested(&t)
            }
            Type::Result(t) => {
                matches!(self.types.resolve(&t), Type::Result(_) | Type::Error)
                    || self.is_nested(&t)
            }
            Type::List(t) | Type::Task(t) => self.is_nested(&t),
            _ => false,
        }
    }

    fn contains_fn(&self, ty: &Type, depth: u32) -> bool {
        // Types can contain themselves, so stop at some point.
        if depth > 16 {
            return false;
        }
        match self.types.resolve(ty) {
            Type::Fn(_) => true,
            Type::List(t) | Type::Option(t) | Type::Result(t) | Type::Task(t) => {
                self.contains_fn(&t, depth + 1)
            }
            Type::Struct(i) => self.structs[i as usize]
                .fields
                .iter()
                .any(|(_, ty)| self.contains_fn(ty, depth + 1)),
            _ => false,
        }
    }

    // Code

    fn frame(&mut self) -> &mut Frame<'s> {
        self.frames.last_mut().expect("compiling inside a function")
    }

    fn emit(&mut self, op: Op, span: Span) -> usize {
        let frame = self.frame();
        frame.code.push(op);
        frame.pos.push(span.start);
        frame.code.len() - 1
    }

    fn here(&mut self) -> usize {
        self.frame().code.len()
    }

    /// Points the jumps in `jumps` at `target`.
    fn patch(&mut self, jumps: Vec<usize>, target: usize) {
        let mut too_far = None;
        let frame = self.frame();
        for at in jumps {
            match &mut frame.code[at] {
                Op::Jump { to }
                | Op::JumpIf { to, .. }
                | Op::JumpUnless { to, .. }
                | Op::UnlessSome { to, .. }
                | Op::UnlessNone { to, .. }
                | Op::UnlessOk { to, .. }
                | Op::UnlessErr { to, .. }
                | Op::ForInt { to, .. }
                | Op::ForList { to, .. } => *to = target as u32,
                Op::UnlessLt { to, .. }
                | Op::UnlessLe { to, .. }
                | Op::UnlessLtImm { to, .. }
                | Op::UnlessGtImm { to, .. }
                | Op::UnlessEqImm { to, .. }
                | Op::UnlessNeImm { to, .. }
                | Op::UnlessShape { to, .. } => match u16::try_from(target) {
                    Ok(target) => *to = target,
                    Err(_) => too_far = Some(frame.pos[at]),
                },
                op => unreachable!("{op:?} is not a jump"),
            }
        }
        if let Some(start) = too_far {
            let span = Span { start, end: start };
            self.error(span, "this function is too large: split it up".to_owned());
        }
    }

    fn patch_here(&mut self, jumps: Vec<usize>) {
        let here = self.here();
        self.patch(jumps, here);
    }

    fn alloc(&mut self, span: Span) -> Reg {
        let frame = self.frame();
        let reg = frame.next;
        // Leave room for the few registers that instructions count from a base.
        if reg >= Reg::MAX - 8 {
            self.error(span, "this function is too large: split it up".to_owned());
            self.frame().next = 0;
            return 0;
        }
        frame.next += 1;
        frame.regs = frame.regs.max(frame.next);
        reg
    }

    fn constant(&mut self, value: Value, dst: Reg, span: Span) {
        let index = self.consts.len() as u32;
        self.consts.push(value);
        self.emit(Op::Const { dst, index }, span);
    }

    fn int(&mut self, value: i64, dst: Reg, span: Span) {
        match i32::try_from(value) {
            Ok(value) => {
                self.emit(Op::Int { dst, value }, span);
            }
            Err(_) => self.constant(Value::Int(value), dst, span),
        }
    }

    // Functions

    fn param(&mut self, param: &Param<'s>, ty: Type) {
        let reg = self.alloc(param.name.span);
        self.frame().params += 1;
        self.frame().locals.push(Local {
            name: param.name.text,
            reg,
            ty,
            mutable: param.mutable,
        });
    }

    fn body(&mut self, ret: &Type, end: Span, compile: impl FnOnce(&mut Self, Reg) -> Type) {
        let dst = self.alloc(end);
        let ty = compile(self, dst);
        self.expect(end, ret, &ty);
        self.emit(Op::Return { src: dst }, end);
    }

    fn end_function(&mut self) -> Option<Func> {
        let mut frame = self.frames.pop()?;
        frame.code.shrink_to_fit();
        frame.pos.shrink_to_fit();
        Some(Func {
            code: frame.code,
            pos: frame.pos,
            regs: frame.regs,
            params: frame.params,
            captures: frame.captures.len() as u16,
        })
    }

    /// Finds a variable in the function `level`, or captures it from outside.
    fn find(&mut self, level: usize, name: &str) -> Option<Found> {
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

    fn lookup(&mut self, name: &str) -> Option<Found> {
        self.find(self.frames.len() - 1, name)
    }

    fn unknown_name(&mut self, span: Span, name: &str, called: bool) -> Type {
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

    // Statements

    fn block(&mut self, block: &Block<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let next = self.frame().next;
        let locals = self.frame().locals.len();
        let mut never = false;
        for stmt in &block.stmts {
            never |= self.stmt(stmt);
        }
        let ty = match &block.tail {
            Some(tail) => self.expr(tail, want, dst),
            None => {
                if dst != DISCARD && !never {
                    self.emit(Op::Unit { dst }, block.span);
                }
                Type::Unit
            }
        };
        let frame = self.frame();
        frame.locals.truncate(locals);
        frame.next = next;
        if never { Type::Never } else { ty }
    }

    /// Returns whether the statement never finishes.
    fn stmt(&mut self, stmt: &Stmt<'s>) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
            } => {
                let reg = self.alloc(name.span);
                let ty = match ty {
                    Some(ty) => {
                        let want = self.type_expr(ty);
                        let got = self.expr(value, Some(&want), reg);
                        self.expect(value.span, &want, &got);
                        want
                    }
                    None => self.expr(value, None, reg),
                };
                let never = self.types.resolve(&ty) == Type::Never;
                self.frame().locals.push(Local {
                    name: name.text,
                    reg,
                    ty,
                    mutable: *mutable,
                });
                never
            }
            Stmt::Expr { expr, semicolon } => {
                // `$(make)?;` shows its output, as the script does not use it.
                let ty = match &expr.kind {
                    ExprKind::Command(command) => self.scoped(|c| {
                        let dst = c.alloc(expr.span);
                        c.command(command, expr.span, false, dst)
                    }),
                    ExprKind::Try(inner) if matches!(inner.kind, ExprKind::Command(_)) => self
                        .scoped(|c| {
                            let dst = c.alloc(expr.span);
                            let ty = Type::result(Type::Unit);
                            let ty = c.expr(inner, Some(&ty), dst);
                            c.try_op(&ty, dst, expr.span)
                        }),
                    _ => self.expr(expr, None, DISCARD),
                };
                let ty = self.types.resolve(&ty);
                match ty {
                    Type::Never => return true,
                    Type::Unit | Type::Unknown => {}
                    Type::Result(_) => self.unused(expr.span, &ty),
                    _ if !semicolon => self.unused(expr.span, &ty),
                    _ => {}
                }
                false
            }
        }
    }

    // Expressions

    fn scoped<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let next = self.frame().next;
        let result = run(self);
        self.frame().next = next;
        result
    }

    /// Compiles `expr` so that its value ends up in `dst`.
    ///
    /// `want` is a hint for closures and commands; the caller still checks the
    /// returned type.
    fn expr(&mut self, expr: &Expr<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let control = matches!(
            expr.kind,
            ExprKind::Block(_)
                | ExprKind::If(..)
                | ExprKind::Match(..)
                | ExprKind::While(..)
                | ExprKind::Loop(_)
                | ExprKind::For(..)
                | ExprKind::Assign { .. }
                | ExprKind::Return(_)
                | ExprKind::Break
                | ExprKind::Continue
        );
        let ty = self.scoped(|c| {
            let dst = if dst == DISCARD && !control {
                c.alloc(expr.span)
            } else {
                dst
            };
            c.expr_kind(expr, want, dst)
        });
        if let Type::Option(inner) | Type::Result(inner) = &ty
            && !matches!(**inner, Type::Unit | Type::Str | Type::Int)
        {
            self.nest_later.push((expr.span, ty.clone()));
        }
        ty
    }

    /// Like `expr`, but reads variables where they are instead of copying.
    fn operand(&mut self, expr: &Expr<'s>) -> (Reg, Type) {
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(Found::Local(reg, ty, _)) = self.lookup(name) {
                    return (reg, ty);
                }
            }
            ExprKind::Try(inner) => {
                let (reg, ty) = self.operand(inner);
                return (reg, self.try_op(&ty, reg, expr.span));
            }
            _ => {}
        }
        let reg = self.alloc(expr.span);
        let ty = self.expr(expr, None, reg);
        (reg, ty)
    }

    fn expr_kind(&mut self, expr: &Expr<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Unit => {
                self.emit(Op::Unit { dst }, span);
                Type::Unit
            }
            ExprKind::Int(value) => {
                self.int(*value, dst, span);
                Type::Int
            }
            ExprKind::Float(value) => {
                self.constant(Value::Float(*value), dst, span);
                Type::Float
            }
            ExprKind::Bool(value) => {
                self.emit(Op::Bool { dst, value: *value }, span);
                Type::Bool
            }
            ExprKind::Str(parts) => {
                self.string(parts, dst, span);
                Type::Str
            }
            ExprKind::Name(name) => self.name(name, dst, span),
            ExprKind::List(items) => {
                let item = self.types.fresh();
                let base = self.frame().next;
                for value in items {
                    let reg = self.alloc(value.span);
                    let ty = self.expr(value, None, reg);
                    self.expect(value.span, &item, &ty);
                }
                let len = items.len() as u16;
                self.emit(Op::List { dst, base, len }, span);
                Type::list(item)
            }
            ExprKind::Neg(inner) => {
                let (src, ty) = self.operand(inner);
                match self.types.resolve(&ty) {
                    Type::Float => {
                        self.emit(Op::NegFloat { dst, src }, span);
                        Type::Float
                    }
                    Type::Unknown => Type::Unknown,
                    ty => {
                        self.expect(inner.span, &Type::Int, &ty);
                        self.emit(Op::NegInt { dst, src }, span);
                        Type::Int
                    }
                }
            }
            ExprKind::Not(inner) => {
                let (src, ty) = self.operand(inner);
                self.expect(inner.span, &Type::Bool, &ty);
                self.emit(Op::Not { dst, src }, span);
                Type::Bool
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), left, right) => {
                let ty = self.expr(left, None, dst);
                self.expect(left.span, &Type::Bool, &ty);
                let jump = if *op == BinOp::And {
                    Op::JumpUnless { cond: dst, to: 0 }
                } else {
                    Op::JumpIf { cond: dst, to: 0 }
                };
                let done = self.emit(jump, span);
                let ty = self.expr(right, None, dst);
                self.expect(right.span, &Type::Bool, &ty);
                self.patch_here(vec![done]);
                Type::Bool
            }
            ExprKind::Binary(op, left, right) => self.binary(*op, left, right, dst, span),
            ExprKind::Assign { target, op, value } => {
                self.assign(target, *op, value, span);
                if dst != DISCARD {
                    self.emit(Op::Unit { dst }, span);
                }
                Type::Unit
            }
            ExprKind::Call(callee, args) => self.call(callee, args, dst, span),
            ExprKind::Method(recv, name, args) => self.method(recv, *name, args, dst, span),
            ExprKind::Field(object, name) => {
                let (src, ty) = self.operand(object);
                if matches!(self.types.resolve(&ty), Type::Error) {
                    let (id, ty) = match name.text {
                        "message" => (Builtin::ErrorMessage, Type::Str),
                        "code" => (Builtin::ErrorCode, Type::Int),
                        _ => {
                            let message = format!("`Error` has no field `{}`", name.text);
                            self.diags.push(
                                Diag::new(name.span, message).help("it has `message` and `code`"),
                            );
                            return Type::Unknown;
                        }
                    };
                    let base = self.alloc(span);
                    self.emit(Op::Copy { dst: base, src }, span);
                    self.emit(Op::Builtin { dst, base, id }, span);
                    return ty;
                }
                match self.field(&ty, *name) {
                    Some((index, ty)) => {
                        self.emit(Op::Field { dst, src, index }, span);
                        ty
                    }
                    None => Type::Unknown,
                }
            }
            ExprKind::Index(list, index) => {
                let (src, ty) = self.operand(list);
                let (index_reg, index_ty) = self.operand(index);
                self.expect(index.span, &Type::Int, &index_ty);
                let op = Op::Index {
                    dst,
                    src,
                    index: index_reg,
                };
                self.emit(op, span);
                self.item_type(&ty, list.span)
            }
            ExprKind::StructLit(name, fields) => self.struct_lit(*name, fields, dst, span),
            ExprKind::Variant(owner, name, args) => {
                let Some(Type::Enum(index)) = self.named.get(owner.text).cloned() else {
                    self.error(owner.span, format!("unknown enum `{}`", owner.text));
                    return Type::Unknown;
                };
                let Some((payload, shape)) = self.variant(index, *name) else {
                    return Type::Unknown;
                };
                let base = self.args(span, name.text, &payload, args);
                self.emit(Op::Shape { dst, base, shape }, span);
                Type::Enum(index)
            }
            ExprKind::Block(block) => self.block(block, want, dst),
            ExprKind::If(cond, then, otherwise) => {
                let locals = self.frame().locals.len();
                let skip = self.cond(cond);
                let ty = self.block(then, want, dst);
                self.frame().locals.truncate(locals);
                let Some(otherwise) = otherwise else {
                    if let Some(tail) = &then.tail {
                        self.expect_unit(tail.span, &ty);
                    }
                    if dst == DISCARD {
                        self.patch_here(skip);
                    } else {
                        let done = self.emit(Op::Jump { to: 0 }, span);
                        self.patch_here(skip);
                        self.emit(Op::Unit { dst }, span);
                        self.patch_here(vec![done]);
                    }
                    return Type::Unit;
                };
                let done = self.emit(Op::Jump { to: 0 }, span);
                self.patch_here(skip);
                let other = self.expr(otherwise, want, dst);
                self.patch_here(vec![done]);
                self.join(tail_span(otherwise), ty, other)
            }
            ExprKind::Match(value, arms) => self.matching(value, arms, want, dst, span),
            ExprKind::While(cond, body) => {
                let start = self.here();
                let locals = self.frame().locals.len();
                let exit = self.cond(cond);
                self.frame().loops.push(Loop::default());
                self.loop_body(body);
                self.frame().locals.truncate(locals);
                self.emit(Op::Jump { to: start as u32 }, span);
                self.patch_here(exit);
                self.end_loop(start);
                self.unit(dst, span)
            }
            ExprKind::Loop(body) => {
                let start = self.here();
                self.frame().loops.push(Loop::default());
                self.loop_body(body);
                self.emit(Op::Jump { to: start as u32 }, span);
                if self.end_loop(start) {
                    self.unit(dst, span)
                } else {
                    Type::Never
                }
            }
            ExprKind::For(name, iter, body) => {
                self.for_loop(*name, iter, body, span);
                self.unit(dst, span)
            }
            ExprKind::Return(value) => {
                let ret = self.frame().ret.clone();
                let src = self.alloc(span);
                match value {
                    Some(value) => {
                        let ty = self.expr(value, Some(&ret), src);
                        self.expect(value.span, &ret, &ty);
                    }
                    None => {
                        self.expect(span, &ret, &Type::Unit);
                        self.emit(Op::Unit { dst: src }, span);
                    }
                }
                self.emit(Op::Return { src }, span);
                Type::Never
            }
            ExprKind::Break | ExprKind::Continue => {
                if self.frame().loops.is_empty() {
                    self.error(span, "this only works inside a loop".to_owned());
                    return Type::Never;
                }
                let jump = self.emit(Op::Jump { to: 0 }, span);
                if let Some(current) = self.frame().loops.last_mut() {
                    if matches!(expr.kind, ExprKind::Break) {
                        current.breaks.push(jump);
                    } else {
                        current.continues.push(jump);
                    }
                }
                Type::Never
            }
            ExprKind::Closure(params, body) => self.closure(params, body, want, dst, span),
            ExprKind::Try(inner) => {
                let ty = self.expr(inner, None, dst);
                self.try_op(&ty, dst, span)
            }
            ExprKind::Command(command) => {
                // `$(make)` as the last line of a `Result<()>` function.
                let streams = matches!(want.map(|t| self.types.resolve(t)), Some(Type::Result(t))
                    if self.types.resolve(&t) == Type::Unit);
                self.command(command, span, !streams, dst)
            }
        }
    }

    fn unit(&mut self, dst: Reg, span: Span) -> Type {
        if dst != DISCARD {
            self.emit(Op::Unit { dst }, span);
        }
        Type::Unit
    }

    fn expect_unit(&mut self, span: Span, ty: &Type) {
        let ty = self.types.resolve(ty);
        if !matches!(ty, Type::Unit | Type::Never | Type::Unknown) {
            self.unused(span, &ty);
        }
    }

    /// The type of an expression that takes one of two branches.
    fn join(&mut self, span: Span, a: Type, b: Type) -> Type {
        if self.types.resolve(&a) == Type::Never {
            return b;
        }
        self.expect(span, &a, &b);
        a
    }

    fn string(&mut self, parts: &[StrPart<'s>], dst: Reg, span: Span) {
        if let [] | [StrPart::Text(_)] = parts {
            let text = match parts.first() {
                Some(StrPart::Text(text)) => text.clone(),
                _ => String::new(),
            };
            return self.constant(Value::str(text), dst, span);
        }
        let base = self.frame().next;
        for part in parts {
            let reg = self.alloc(span);
            match part {
                StrPart::Text(text) => self.constant(Value::str(text.clone()), reg, span),
                StrPart::Expr(expr) => {
                    let ty = self.expr(expr, None, reg);
                    self.show_later.push((expr.span, ty));
                }
            }
        }
        let len = parts.len() as u16;
        self.emit(Op::Concat { dst, base, len }, span);
    }

    fn name(&mut self, name: &str, dst: Reg, span: Span) -> Type {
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

    fn binary(
        &mut self,
        op: BinOp,
        left: &Expr<'s>,
        right: &Expr<'s>,
        dst: Reg,
        span: Span,
    ) -> Type {
        // Reading a variable in place is only safe if the right side cannot
        // change it first, which takes a block.
        let (a, left_ty) = if has_block(right) {
            let reg = self.alloc(left.span);
            let ty = self.expr(left, None, reg);
            (reg, ty)
        } else {
            self.operand(left)
        };
        let compares = !matches!(
            op,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
        );

        // `x + 1` and `x < 1` have instructions with the number built in.
        if let ExprKind::Int(value) = right.kind
            && self.types.unify(&left_ty, &Type::Int)
            && let Some(op) = immediate(op, dst, a, value)
        {
            self.emit(op, span);
            return if compares { Type::Bool } else { Type::Int };
        }

        if op == BinOp::Div && self.types.resolve(&left_ty) == Type::Path {
            return self.join_path(a, right, dst, span);
        }

        let (b, right_ty) = self.operand(right);
        let (l, r) = (self.types.resolve(&left_ty), self.types.resolve(&right_ty));
        if !self.types.unify(&l, &r) {
            let (l_name, r_name) = (self.show(&l), self.show(&r));
            let verb = if compares { "compare" } else { "combine" };
            let diag = Diag::new(span, format!("cannot {verb} `{l_name}` and `{r_name}`"));
            self.diags.push(match (&l, &r) {
                (Type::Option(_) | Type::Result(_), _) | (_, Type::Option(_) | Type::Result(_)) => {
                    diag.help("use the value inside with `?`, `match` or `unwrap_or`")
                }
                (Type::Path, Type::Str) | (Type::Str, Type::Path) if compares => {
                    diag.help("make the text a path with `path(...)`")
                }
                (Type::Path, _) if op == BinOp::Add => diag.help("join paths with `/`"),
                (Type::Str, Type::Path) if op == BinOp::Div => {
                    diag.help("start with a path: `path(...) / ...`")
                }
                (Type::Str, _) | (_, Type::Str) if !compares => {
                    diag.help("build text with `\"{a}{b}\"`")
                }
                (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
                    diag.help("convert the `int` with `.to_float()`")
                }
                _ => diag,
            });
            return if compares { Type::Bool } else { Type::Unknown };
        }
        let ty = self.types.resolve(&l);
        let code = match (op, &ty) {
            (_, Type::Unknown | Type::Never) => None,
            (BinOp::Eq | BinOp::Ne, _) => {
                self.compare_later.push((span, ty.clone()));
                Some(if op == BinOp::Eq {
                    Op::Eq { dst, a, b }
                } else {
                    Op::Ne { dst, a, b }
                })
            }
            (BinOp::Add, Type::Int) => Some(Op::AddInt { dst, a, b }),
            (BinOp::Sub, Type::Int) => Some(Op::SubInt { dst, a, b }),
            (BinOp::Mul, Type::Int) => Some(Op::MulInt { dst, a, b }),
            (BinOp::Div, Type::Int) => Some(Op::DivInt { dst, a, b }),
            (BinOp::Rem, Type::Int) => Some(Op::RemInt { dst, a, b }),
            (BinOp::Add, Type::Float) => Some(Op::AddFloat { dst, a, b }),
            (BinOp::Sub, Type::Float) => Some(Op::SubFloat { dst, a, b }),
            (BinOp::Mul, Type::Float) => Some(Op::MulFloat { dst, a, b }),
            (BinOp::Div, Type::Float) => Some(Op::DivFloat { dst, a, b }),
            (BinOp::Rem, Type::Float) => Some(Op::RemFloat { dst, a, b }),
            (BinOp::Add, Type::Str) => Some(Op::AddStr { dst, a, b }),
            (BinOp::Lt, Type::Int) => Some(Op::LtInt { dst, a, b }),
            (BinOp::Le, Type::Int) => Some(Op::LeInt { dst, a, b }),
            (BinOp::Gt, Type::Int) => Some(Op::LtInt { dst, a: b, b: a }),
            (BinOp::Ge, Type::Int) => Some(Op::LeInt { dst, a: b, b: a }),
            (BinOp::Lt, Type::Float | Type::Str) => Some(Op::Lt { dst, a, b }),
            (BinOp::Le, Type::Float | Type::Str) => Some(Op::Le { dst, a, b }),
            (BinOp::Gt, Type::Float | Type::Str) => Some(Op::Lt { dst, a: b, b: a }),
            (BinOp::Ge, Type::Float | Type::Str) => Some(Op::Le { dst, a: b, b: a }),
            (_, Type::Var(_)) => {
                self.unclear(left.span);
                None
            }
            (BinOp::Div, Type::Str) => {
                self.diags.push(
                    Diag::new(span, "`str` values cannot be combined like this")
                        .help("to join paths, start with one: `path(...) / ...`"),
                );
                None
            }
            _ => {
                let name = self.show(&ty);
                let verb = if compares {
                    "ordered"
                } else {
                    "combined like this"
                };
                self.error(span, format!("`{name}` values cannot be {verb}"));
                None
            }
        };
        if let Some(code) = code {
            self.emit(code, span);
        }
        if compares { Type::Bool } else { ty }
    }

    /// `left / right` for paths.
    fn join_path(&mut self, left: Reg, right: &Expr<'s>, dst: Reg, span: Span) -> Type {
        let base = self.alloc(span);
        self.emit(
            Op::Copy {
                dst: base,
                src: left,
            },
            span,
        );
        let more = self.alloc(right.span);
        let ty = self.expr(right, None, more);
        self.expect(right.span, &Type::Str, &ty);
        self.check_path(right, true);
        let id = Builtin::PathJoin;
        self.emit(Op::Builtin { dst, base, id }, span);
        Type::Path
    }

    /// Finds mistakes in a path that is written out.
    fn check_path(&mut self, expr: &Expr<'s>, joined: bool) {
        let ExprKind::Str(parts) = &expr.kind else {
            return;
        };
        let text = match parts.first() {
            None => "",
            Some(StrPart::Text(text)) => text,
            Some(StrPart::Expr(_)) => return,
        };
        let diag = |message| Diag::new(expr.span, message);
        self.diags.push(if text.is_empty() {
            diag("a path cannot be empty").help("the current directory is `path(\".\")`")
        } else if joined && text.starts_with('/') {
            diag("a path that starts at the root cannot be joined to another")
                .help("remove the `/` at the start")
        } else if text == "~" || text.starts_with("~/") {
            diag("`~` is only a name here").help("write `home() / \"...\"`")
        } else {
            return;
        });
    }

    fn unclear(&mut self, span: Span) {
        self.diags.push(
            Diag::new(span, "the type of this is not known yet")
                .help("add a type, such as `let x: int = ...` or `|x: str| ...`"),
        );
    }

    fn struct_lit(
        &mut self,
        name: Name<'s>,
        fields: &[(Name<'s>, Expr<'s>)],
        dst: Reg,
        span: Span,
    ) -> Type {
        let Some(Type::Struct(index)) = self.named.get(name.text).cloned() else {
            self.error(name.span, format!("unknown struct `{}`", name.text));
            return Type::Unknown;
        };
        let info = &self.structs[index as usize];
        let shape = info.shape;
        let defined = info.fields.clone();
        let base = self.frame().next;
        for _ in &defined {
            self.alloc(span);
        }
        let mut given = vec![false; defined.len()];
        for (field, value) in fields {
            let ty = Type::Struct(index);
            let Some((at, want)) = self.field(&ty, *field) else {
                continue;
            };
            if std::mem::replace(&mut given[at as usize], true) {
                self.error(field.span, format!("field `{}` is given twice", field.text));
            }
            let got = self.expr(value, Some(&want), base + at);
            self.expect(value.span, &want, &got);
        }
        let missing: Vec<String> = defined
            .iter()
            .zip(&given)
            .filter(|(_, given)| !**given)
            .map(|((field, _), _)| format!("`{field}`"))
            .collect();
        if !missing.is_empty() {
            let message = format!("`{}` is missing {}", name.text, missing.join(", "));
            self.error(name.span, message);
        }
        self.emit(Op::Shape { dst, base, shape }, span);
        Type::Struct(index)
    }

    fn field(&mut self, ty: &Type, name: Name<'s>) -> Option<(u16, Type)> {
        let ty = self.types.resolve(ty);
        let Type::Struct(index) = ty else {
            match ty {
                Type::Unknown | Type::Never => {}
                Type::Var(_) => self.unclear(name.span),
                _ => {
                    let ty_name = self.show(&ty);
                    let diag = Diag::new(
                        name.span,
                        format!("`{ty_name}` has no field `{}`", name.text),
                    );
                    self.diags.push(match ty {
                        Type::Option(_) | Type::Result(_) => {
                            diag.help("use the value inside with `?` or `match`")
                        }
                        _ if signatures::method(&ty, name.text, &mut self.types).is_some() => {
                            diag.help(format!("it is a method: `.{}()`", name.text))
                        }
                        _ => diag,
                    });
                }
            }
            return None;
        };
        let info = &self.structs[index as usize];
        if let Some(at) = info.fields.iter().position(|(f, _)| *f == name.text) {
            return Some((at as u16, info.fields[at].1.clone()));
        }
        let diag = Diag::new(
            name.span,
            format!("`{}` has no field `{}`", info.name, name.text),
        );
        let known: Vec<&str> = info.fields.iter().map(|(f, _)| *f).collect();
        self.diags.push(match closest(name.text, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None => diag,
        });
        None
    }

    fn variant(&mut self, index: u16, name: Name<'s>) -> Option<(Vec<Type>, u16)> {
        let info = &self.enums[index as usize];
        if let Some(variant) = info.variants.iter().find(|v| v.name == name.text) {
            return Some((variant.payload.clone(), variant.shape));
        }
        let diag = Diag::new(
            name.span,
            format!("`{}` has no variant `{}`", info.name, name.text),
        );
        let known: Vec<&str> = info.variants.iter().map(|v| v.name).collect();
        self.diags.push(match closest(name.text, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None => diag,
        });
        None
    }

    fn item_type(&mut self, list: &Type, span: Span) -> Type {
        match self.types.resolve(list) {
            Type::Unknown => Type::Unknown,
            Type::Str => {
                self.diags.push(
                    Diag::new(span, "text cannot be used as a list")
                        .help("use `.lines()` or `.split(...)`"),
                );
                Type::Unknown
            }
            list => {
                let item = self.types.fresh();
                self.expect(span, &Type::list(item.clone()), &list);
                item
            }
        }
    }

    // Calls

    /// Compiles arguments into registers next to each other.
    fn args(&mut self, span: Span, name: &str, params: &[Type], args: &[Expr<'s>]) -> Reg {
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

    fn call(&mut self, callee: &Expr<'s>, args: &[Expr<'s>], dst: Reg, span: Span) -> Type {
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
        if let Some(function) = self.functions.get(name).cloned() {
            let base = self.args(span, name, &function.params, args);
            let op = Op::Call {
                dst,
                base,
                func: function.index,
            };
            self.emit(op, span);
            return function.ret;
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
        let Some(builtin) = signatures::function(name, &mut self.types) else {
            for arg in args {
                self.expr(arg, None, DISCARD);
            }
            return self.unknown_name(callee.span, name, true);
        };
        let base = self.args(span, name, &builtin.params, args);
        if let (Builtin::Path, [arg]) = (builtin.id, args) {
            self.check_path(arg, false);
        }
        if matches!(builtin.id, Builtin::Print | Builtin::PrintErr)
            && let ([param], [arg]) = (builtin.params.as_slice(), args)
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

    fn call_value(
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

    fn method(
        &mut self,
        recv: &Expr<'s>,
        name: Name<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        if matches!(name.text, "push" | "pop" | "append" | "push_str")
            && let Some(ty) = self.mutating(recv, name, args, dst, span)
        {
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
                        (_, "sort") => diag.help("use `sorted()`, which returns a new list"),
                        (Type::Path, text)
                            if signatures::method_names(&Type::Str).contains(&text) =>
                        {
                            diag.help("a path is not plain text: use `.to_str()` first")
                        }
                        (_, "to_string" | "to_str") => diag.help("use `\"{value}\"`"),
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

    fn closure(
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

    fn try_op(&mut self, ty: &Type, src: Reg, span: Span) -> Type {
        let ret = self.frame().ret.clone();
        let (op, value, ret_like, name) = match self.types.resolve(ty) {
            Type::Result(value) => {
                let any = Type::result(self.types.fresh());
                (Op::TryOk { src }, value, any, "Result")
            }
            Type::Option(value) => {
                let any = Type::option(self.types.fresh());
                (Op::TrySome { src }, value, any, "Option")
            }
            Type::Unknown | Type::Never => return Type::Unknown,
            Type::Var(_) => {
                self.unclear(span);
                return Type::Unknown;
            }
            other => {
                let other = self.show(&other);
                self.error(
                    span,
                    format!("`?` needs a `Result` or `Option`, not `{other}`"),
                );
                return Type::Unknown;
            }
        };
        if !self.types.unify(&ret, &ret_like) {
            let ret = self.show(&ret);
            let at = Span {
                start: span.end - 1,
                end: span.end,
            };
            let diag = Diag::new(at, format!("`?` on a `{name}` cannot return from here"));
            self.diags.push(diag.help(if ret.starts_with("Result") {
                "turn `None` into an error first: `.ok_or(\"message\")?`".to_owned()
            } else {
                format!("this function returns `{ret}`; make it return `{name}<...>`")
            }));
        }
        self.emit(op, span);
        Type::clone(&value)
    }

    // Changing values in place

    fn assign(&mut self, target: &Expr<'s>, op: Option<BinOp>, value: &Expr<'s>, span: Span) {
        let Some((place, ty)) = self.place(target) else {
            self.expr(value, None, DISCARD);
            return;
        };
        let known = self.types.resolve(&ty);
        if let Place::Local(reg) = place {
            // Arithmetic and calls write their result last, so they can go
            // straight into the variable.
            let direct = match (&value.kind, op) {
                (_, Some(BinOp::Add)) if known == Type::Str => {
                    let (src, got) = self.operand(value);
                    self.expect(value.span, &Type::Str, &got);
                    self.emit(Op::AppendStr { dst: reg, src }, span);
                    return;
                }
                (_, Some(op)) => {
                    let got = self.binary(op, target, value, reg, span);
                    self.expect(span, &ty, &got);
                    return;
                }
                (ExprKind::Binary(op, ..), None) => !matches!(op, BinOp::And | BinOp::Or),
                (ExprKind::Call(..) | ExprKind::Int(_) | ExprKind::Bool(_), None) => true,
                _ => false,
            };
            let dst = if direct { reg } else { self.alloc(span) };
            let got = self.expr(value, Some(&ty), dst);
            self.expect(value.span, &ty, &got);
            if !direct {
                self.emit(Op::Take { dst: reg, src: dst }, span);
            }
            return;
        }
        let src = self.alloc(span);
        let got = match op {
            Some(op) => self.binary(op, target, value, src, span),
            None => self.expr(value, Some(&ty), src),
        };
        self.expect(value.span, &ty, &got);
        match place {
            Place::Local(_) => {}
            Place::Field(object, index) => {
                let object_reg = self.open(&object, span);
                let op = Op::SetField {
                    dst: object_reg,
                    index,
                    src,
                };
                self.emit(op, span);
                self.close(&object, object_reg, span);
            }
            Place::Index(list, index) => {
                let list_reg = self.open(&list, span);
                let op = Op::SetIndex {
                    dst: list_reg,
                    index,
                    src,
                };
                self.emit(op, span);
                self.close(&list, list_reg, span);
            }
        }
    }

    /// Resolves what is being changed, computing any indexes on the way.
    fn place(&mut self, expr: &Expr<'s>) -> Option<(Place, Type)> {
        match &expr.kind {
            ExprKind::Name(name) => match self.lookup(name) {
                Some(Found::Local(reg, ty, true)) => Some((Place::Local(reg), ty)),
                Some(Found::Local(..)) => {
                    self.diags.push(
                        Diag::new(expr.span, format!("`{name}` cannot be changed"))
                            .help(format!("declare it with `mut {name}`")),
                    );
                    None
                }
                Some(Found::Capture(..)) => {
                    self.diags.push(
                        Diag::new(
                            expr.span,
                            format!("a closure cannot change `{name}`: it has its own copy"),
                        )
                        .help("use a `for` loop, or return the new value"),
                    );
                    None
                }
                None => {
                    self.unknown_name(expr.span, name, false);
                    None
                }
            },
            ExprKind::Field(object, name) => {
                let (place, ty) = self.place(object)?;
                let (index, ty) = self.field(&ty, *name)?;
                Some((Place::Field(Box::new(place), index), ty))
            }
            ExprKind::Index(list, index) => {
                let (place, ty) = self.place(list)?;
                let reg = self.alloc(index.span);
                let index_ty = self.expr(index, None, reg);
                self.expect(index.span, &Type::Int, &index_ty);
                let item = self.item_type(&ty, list.span);
                Some((Place::Index(Box::new(place), reg), item))
            }
            _ => {
                self.error(
                    expr.span,
                    "this cannot be changed: it is not a variable".to_owned(),
                );
                None
            }
        }
    }

    /// Takes the value at `place` out of whatever holds it, so that changing
    /// it does not copy it. `close` puts it back.
    fn open(&mut self, place: &Place, span: Span) -> Reg {
        let (outer, field, index) = match place {
            Place::Local(reg) => return *reg,
            Place::Field(object, index) => (object, true, *index),
            Place::Index(list, index) => (list, false, *index),
        };
        let src = self.open(outer, span);
        let dst = self.alloc(span);
        let op = if field {
            Op::TakeField { dst, src, index }
        } else {
            Op::TakeIndex { dst, src, index }
        };
        self.emit(op, span);
        dst
    }

    fn close(&mut self, place: &Place, reg: Reg, span: Span) {
        let (outer, field, index) = match place {
            Place::Local(_) => return,
            Place::Field(object, index) => (object, true, *index),
            Place::Index(list, index) => (list, false, *index),
        };
        // `open` allocated one register per level, innermost last.
        let dst = match **outer {
            Place::Local(local) => local,
            _ => reg - 1,
        };
        let op = if field {
            Op::SetField {
                dst,
                index,
                src: reg,
            }
        } else {
            Op::SetIndex {
                dst,
                index,
                src: reg,
            }
        };
        self.emit(op, span);
        self.close(outer, dst, span);
    }

    /// Methods that change their receiver. `None` if it is not that kind.
    fn mutating(
        &mut self,
        recv: &Expr<'s>,
        name: Name<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Option<Type> {
        let (place, ty) = match self.place(recv) {
            Some(found) => found,
            None => return Some(Type::Unknown),
        };
        let ty = self.types.resolve(&ty);
        let (params, ret) = match (&ty, name.text) {
            (Type::List(item), "push") => (vec![Type::clone(item)], Type::Unit),
            (Type::List(_), "append") => (vec![ty.clone()], Type::Unit),
            (Type::List(item), "pop") => (vec![], Type::option(Type::clone(item))),
            (Type::Str, "push_str") => (vec![Type::Str], Type::Unit),
            _ => return None,
        };
        let src = self.args(span, name.text, &params, args);
        let list = self.open(&place, span);
        let op = match name.text {
            "push" => Op::Push { list, src },
            "append" => Op::Append { list, src },
            "push_str" => Op::AppendStr { dst: list, src },
            _ => Op::Pop { dst, list },
        };
        self.emit(op, span);
        self.close(&place, list, span);
        if ret == Type::Unit {
            self.emit(Op::Unit { dst }, span);
        }
        Some(ret)
    }

    // Control flow

    /// Compiles a condition. Returns the jumps taken when it is false.
    fn cond(&mut self, cond: &Cond<'s>) -> Vec<usize> {
        match cond {
            Cond::Expr(expr) => self.jump_unless(expr),
            Cond::Let(pat, value) => {
                let reg = self.alloc(value.span);
                let ty = self.expr(value, None, reg);
                let mut fails = Vec::new();
                self.pattern(pat, reg, &ty, &mut fails);
                fails
            }
        }
    }

    fn jump_unless(&mut self, expr: &Expr<'s>) -> Vec<usize> {
        if let ExprKind::Binary(BinOp::And, left, right) = &expr.kind {
            let mut jumps = self.jump_unless(left);
            jumps.extend(self.jump_unless(right));
            return jumps;
        }
        self.scoped(|c| {
            let (cond, ty) = c.operand(expr);
            c.expect(expr.span, &Type::Bool, &ty);
            // Merge a comparison with the jump after it.
            if matches!(expr.kind, ExprKind::Binary(..)) {
                let fused = match c.frame().code.last().copied() {
                    Some(Op::LtInt { a, b, .. }) => Some(Op::UnlessLt { a, b, to: 0 }),
                    Some(Op::LeInt { a, b, .. }) => Some(Op::UnlessLe { a, b, to: 0 }),
                    Some(Op::LtImm { a, imm, .. }) => Some(Op::UnlessLtImm { a, imm, to: 0 }),
                    Some(Op::GtImm { a, imm, .. }) => Some(Op::UnlessGtImm { a, imm, to: 0 }),
                    Some(Op::EqImm { a, imm, .. }) => Some(Op::UnlessEqImm { a, imm, to: 0 }),
                    Some(Op::NeImm { a, imm, .. }) => Some(Op::UnlessNeImm { a, imm, to: 0 }),
                    _ => None,
                };
                // `a || b < c` ends in a comparison too, but not only in one.
                let whole = !matches!(expr.kind, ExprKind::Binary(BinOp::Or, ..));
                if let Some(fused) = fused.filter(|_| whole) {
                    let at = c.here() - 1;
                    c.frame().code[at] = fused;
                    return vec![at];
                }
            }
            vec![c.emit(Op::JumpUnless { cond, to: 0 }, expr.span)]
        })
    }

    fn loop_body(&mut self, body: &Block<'s>) {
        let ty = self.block(body, None, DISCARD);
        if let Some(tail) = &body.tail {
            self.expect_unit(tail.span, &ty);
        }
    }

    /// Returns whether the loop had a `break`.
    fn end_loop(&mut self, next: usize) -> bool {
        let Some(current) = self.frame().loops.pop() else {
            return false;
        };
        let breaks = !current.breaks.is_empty();
        self.patch(current.continues, next);
        self.patch_here(current.breaks);
        breaks
    }

    fn for_loop(&mut self, name: Name<'s>, iter: &Iter<'s>, body: &Block<'s>, span: Span) {
        let base = self.alloc(span);
        let second = self.alloc(span);
        let item = self.alloc(span);
        let (ty, op) = match iter {
            Iter::List(list) => {
                let ty = self.expr(list, None, base);
                let ty = self.item_type(&ty, list.span);
                self.int(0, second, span);
                (ty, Op::ForList { base, to: 0 })
            }
            Iter::Range {
                from,
                to,
                inclusive,
            } => {
                let ty = self.expr(from, None, base);
                self.expect(from.span, &Type::Int, &ty);
                let ty = self.expr(to, None, second);
                self.expect(to.span, &Type::Int, &ty);
                if *inclusive {
                    let op = Op::AddImm {
                        dst: second,
                        a: second,
                        imm: 1,
                    };
                    self.emit(op, to.span);
                }
                (Type::Int, Op::ForInt { base, to: 0 })
            }
        };
        let enter = self.emit(Op::Jump { to: 0 }, span);
        let start = self.here();
        self.frame().loops.push(Loop::default());
        self.frame().locals.push(Local {
            name: name.text,
            reg: item,
            ty,
            mutable: false,
        });
        self.loop_body(body);
        self.frame().locals.pop();
        let next = self.here();
        self.patch(vec![enter], next);
        let again = self.emit(op, span);
        self.patch(vec![again], start);
        self.end_loop(next);
    }

    fn matching(
        &mut self,
        value: &Expr<'s>,
        arms: &[Arm<'s>],
        want: Option<&Type>,
        dst: Reg,
        span: Span,
    ) -> Type {
        let (reg, value_ty) = self.operand(value);
        let mut result = Type::Never;
        let mut done = Vec::new();
        for arm in arms {
            let next = self.frame().next;
            let locals = self.frame().locals.len();
            let mut fails = Vec::new();
            self.pattern(&arm.pat, reg, &value_ty, &mut fails);
            if let Some(guard) = &arm.guard {
                fails.extend(self.jump_unless(guard));
            }
            let ty = self.expr(&arm.body, want, dst);
            result = self.join(tail_span(&arm.body), result, ty);
            done.push(self.emit(Op::Jump { to: 0 }, arm.body.span));
            self.patch_here(fails);
            self.frame().locals.truncate(locals);
            self.frame().next = next;
        }
        self.patch_here(done);

        let rows = arms.iter().filter(|arm| arm.guard.is_none());
        let rows = rows.map(|arm| vec![&arm.pat]).collect();
        if let Some(missing) = patterns::missing(&self.types, &self.enums, rows, &[value_ty]) {
            let head = Span {
                start: span.start,
                end: value.span.end,
            };
            self.diags.push(
                Diag::new(
                    head,
                    format!("this `match` does not handle `{}`", missing.join(", ")),
                )
                .help("add an arm for it, or `_ => ...` for everything else"),
            );
        }
        result
    }

    /// Tests `reg` against a pattern and binds its names.
    fn pattern(&mut self, pat: &Pat<'s>, reg: Reg, ty: &Type, fails: &mut Vec<usize>) {
        let span = pat.span;
        match &pat.kind {
            PatKind::Wild => {}
            PatKind::Bind(name) => {
                if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    self.diags.push(
                        Diag::new(span, format!("unknown variant `{name}`"))
                            .help(format!("write the enum too: `Name::{name}`")),
                    );
                    return;
                }
                let dst = self.alloc(span);
                self.emit(Op::Copy { dst, src: reg }, span);
                self.frame().locals.push(Local {
                    name,
                    reg: dst,
                    ty: ty.clone(),
                    mutable: false,
                });
            }
            PatKind::Int(value) => {
                self.expect(span, ty, &Type::Int);
                if let Ok(imm) = i16::try_from(*value) {
                    let op = Op::UnlessEqImm { a: reg, imm, to: 0 };
                    fails.push(self.emit(op, span));
                } else {
                    let want = self.alloc(span);
                    self.int(*value, want, span);
                    self.equal(reg, want, span, fails);
                }
            }
            PatKind::Bool(value) => {
                self.expect(span, ty, &Type::Bool);
                fails.push(self.emit(
                    if *value {
                        Op::JumpUnless { cond: reg, to: 0 }
                    } else {
                        Op::JumpIf { cond: reg, to: 0 }
                    },
                    span,
                ));
            }
            PatKind::Str(value) => {
                self.expect(span, ty, &Type::Str);
                let want = self.alloc(span);
                self.constant(Value::str(value.clone()), want, span);
                self.equal(reg, want, span, fails);
            }
            PatKind::Or(choices) => {
                let mut matched = Vec::new();
                for (i, choice) in choices.iter().enumerate() {
                    let locals = self.frame().locals.len();
                    let mut missed = Vec::new();
                    self.pattern(choice, reg, ty, &mut missed);
                    if self.frame().locals.len() > locals {
                        self.frame().locals.truncate(locals);
                        let message = "a pattern with `|` cannot name values".to_owned();
                        self.error(choice.span, message);
                    }
                    if i + 1 == choices.len() {
                        fails.extend(missed);
                    } else {
                        matched.push(self.emit(Op::Jump { to: 0 }, span));
                        self.patch_here(missed);
                    }
                }
                self.patch_here(matched);
            }
            PatKind::Variant(owner, name, args) => {
                self.variant_pattern(*owner, *name, args, reg, ty, fails, span);
            }
        }
    }

    fn equal(&mut self, a: Reg, b: Reg, span: Span, fails: &mut Vec<usize>) {
        let dst = self.alloc(span);
        self.emit(Op::Eq { dst, a, b }, span);
        fails.push(self.emit(Op::JumpUnless { cond: dst, to: 0 }, span));
    }

    #[allow(clippy::too_many_arguments)]
    fn variant_pattern(
        &mut self,
        owner: Option<Name<'s>>,
        name: Name<'s>,
        args: &[Pat<'s>],
        reg: Reg,
        ty: &Type,
        fails: &mut Vec<usize>,
        span: Span,
    ) {
        if let Some(owner) = owner {
            let Some(Type::Enum(index)) = self.named.get(owner.text).cloned() else {
                self.error(owner.span, format!("unknown enum `{}`", owner.text));
                return;
            };
            self.expect(span, ty, &Type::Enum(index));
            let Some((payload, shape)) = self.variant(index, name) else {
                return;
            };
            if payload.len() != args.len() {
                let (want, got) = (payload.len(), args.len());
                self.error(
                    span,
                    format!("`{}` holds {want} values, not {got}", name.text),
                );
                return;
            }
            let op = Op::UnlessShape {
                src: reg,
                shape,
                to: 0,
            };
            fails.push(self.emit(op, span));
            for (i, (arg, ty)) in args.iter().zip(&payload).enumerate() {
                if matches!(arg.kind, PatKind::Wild) {
                    continue;
                }
                let dst = self.alloc(arg.span);
                let op = Op::Field {
                    dst,
                    src: reg,
                    index: i as u16,
                };
                self.emit(op, arg.span);
                self.pattern(arg, dst, ty, fails);
            }
            return;
        }

        let inner = self.types.fresh();
        let (op, whole, payload) = match name.text {
            "Some" => (
                Op::UnlessSome { src: reg, to: 0 },
                Type::option(inner.clone()),
                Some(inner),
            ),
            "None" => (
                Op::UnlessNone { src: reg, to: 0 },
                Type::option(inner),
                None,
            ),
            "Ok" => (
                Op::UnlessOk { src: reg, to: 0 },
                Type::result(inner.clone()),
                Some(inner),
            ),
            "Err" => (
                Op::UnlessErr { src: reg, to: 0 },
                Type::result(inner),
                Some(Type::Error),
            ),
            _ => {
                self.diags.push(
                    Diag::new(span, format!("unknown variant `{}`", name.text))
                        .help(format!("write the enum too: `Name::{}`", name.text)),
                );
                return;
            }
        };
        self.expect(span, ty, &whole);
        fails.push(self.emit(op, span));
        match (payload, args) {
            (Some(payload), [arg]) => self.pattern(arg, reg, &payload, fails),
            (None, []) => {}
            (Some(_), _) => self.error(span, format!("`{0}` holds 1 value: `{0}(x)`", name.text)),
            (None, _) => self.error(span, "`None` holds no value".to_owned()),
        }
    }

    // Commands

    fn command(&mut self, command: &Command<'s>, span: Span, capture: bool, dst: Reg) -> Type {
        self.scoped(|c| {
            let base = c.frame().next;
            let mut stages = Vec::with_capacity(command.stages.len());
            for stage in &command.stages {
                let program = &stage.words[0];
                if let [WordPart::Text(name)] = program.parts.as_slice() {
                    c.needs.push((name.clone(), program.span));
                }
                let words = stage.words.iter().map(|w| c.word(w, base)).collect();
                let redirects = stage.redirects.iter();
                let redirects = redirects
                    .map(|(kind, w)| (*kind, c.word(w, base)))
                    .collect();
                stages.push(StagePlan { words, redirects });
            }
            // Output sent to a file is not available to the script.
            let to_file = command.stages.last().is_some_and(|stage| {
                let mut redirects = stage.redirects.iter();
                redirects.any(|(kind, _)| *kind != Redirect::Read)
            });
            let index = c.commands.len() as u16;
            let args = c.frame().next - base;
            c.commands.push(CommandPlan {
                stages,
                capture: capture && !to_file,
                args,
            });
            c.emit(Op::Command { dst, base, index }, span);
            Type::result(if capture { Type::Str } else { Type::Unit })
        })
    }

    fn word(&mut self, word: &Word<'s>, base: Reg) -> PlanWord {
        let mut parts = Vec::with_capacity(word.parts.len());
        for part in &word.parts {
            parts.push(match part {
                WordPart::Text(text) => PlanPart::Text(text.clone()),
                WordPart::Home => PlanPart::Home,
                WordPart::Expr(expr) => {
                    let reg = self.alloc(expr.span);
                    let ty = self.expr(expr, None, reg);
                    match self.types.resolve(&ty) {
                        Type::Str
                        | Type::Path
                        | Type::Int
                        | Type::Float
                        | Type::Bool
                        | Type::Unknown => {}
                        Type::Var(_) => self.unclear(expr.span),
                        Type::List(_) => self.diags.push(
                            Diag::new(expr.span, "a list is not one argument")
                                .help("write `{..list}` to pass each item"),
                        ),
                        ty => {
                            let name = self.show(&ty);
                            let message = format!("`{name}` cannot be an argument");
                            let diag = Diag::new(expr.span, message);
                            self.diags.push(match ty {
                                Type::Option(_) | Type::Result(_) => {
                                    diag.help("use the value inside with `?`")
                                }
                                _ => diag,
                            });
                        }
                    }
                    PlanPart::Arg(reg - base)
                }
                WordPart::Splice(expr) => {
                    let reg = self.alloc(expr.span);
                    let ty = self.expr(expr, None, reg);
                    let ty = self.types.resolve(&ty);
                    let paths =
                        matches!(&ty, Type::List(item) if self.types.resolve(item) == Type::Path);
                    if !paths {
                        self.expect(expr.span, &Type::list(Type::Str), &ty);
                    }
                    PlanPart::Splice(reg - base)
                }
            });
        }
        PlanWord {
            parts,
            glob: word.glob,
        }
    }
}

/// The part of a branch that decides its type, for pointing at.
fn tail_span(expr: &Expr) -> Span {
    match &expr.kind {
        ExprKind::Block(block) => match &block.tail {
            Some(tail) => tail_span(tail),
            None => block.span,
        },
        _ => expr.span,
    }
}

/// Whether evaluating this could assign to a variable.
fn has_block(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Unit
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_)
        | ExprKind::Closure(..) => false,
        ExprKind::Neg(e) | ExprKind::Not(e) | ExprKind::Try(e) | ExprKind::Field(e, _) => {
            has_block(e)
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => has_block(a) || has_block(b),
        ExprKind::Call(callee, args) => has_block(callee) || args.iter().any(has_block),
        ExprKind::Method(recv, name, args) => {
            name.text == "pop" || has_block(recv) || args.iter().any(has_block)
        }
        ExprKind::Str(parts) => parts
            .iter()
            .any(|part| matches!(part, StrPart::Expr(e) if has_block(e))),
        _ => true,
    }
}

/// An instruction with the right-hand number built in, if there is one.
fn immediate(op: BinOp, dst: Reg, a: Reg, value: i64) -> Option<Op> {
    let imm = |value: Option<i64>| value.and_then(|v| i16::try_from(v).ok());
    let same = imm(Some(value));
    Some(match op {
        BinOp::Add => Op::AddImm { dst, a, imm: same? },
        BinOp::Sub => {
            let imm = imm(value.checked_neg())?;
            Op::AddImm { dst, a, imm }
        }
        BinOp::Lt => Op::LtImm { dst, a, imm: same? },
        BinOp::Gt => Op::GtImm { dst, a, imm: same? },
        BinOp::Le => {
            let imm = imm(value.checked_add(1))?;
            Op::LtImm { dst, a, imm }
        }
        BinOp::Ge => {
            let imm = imm(value.checked_sub(1))?;
            Op::GtImm { dst, a, imm }
        }
        BinOp::Eq => Op::EqImm { dst, a, imm: same? },
        BinOp::Ne => Op::NeImm { dst, a, imm: same? },
        _ => return None,
    })
}

/// The known name most like `name`, if any is close enough.
fn closest<'a>(name: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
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
