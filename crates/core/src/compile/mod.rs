//! Checks a script and turns it into bytecode, in one pass.
//!
//! Errors do not stop the pass: the broken part gets the type `Unknown`, which
//! matches anything, so one run reports every mistake once.

mod calls;
mod commands;
mod data;
mod defaults;
mod emit;
mod expr;
mod flow;
mod matching;
mod names;
mod operators;
mod places;
mod types;

use std::collections::HashMap;
use std::sync::Arc;

use crate::ast::{Block, Expr, Name, Script, Stmt};
use crate::bytecode::{Builtin, Code, CommandPlan, Func, Op, Program, Reg, Shape, Variable};
use crate::diag::{Diag, Span};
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
        all_modules: true,
        ..Compiler::default()
    };
    compiler.script(script);
    compiler.finish()
}

#[derive(Clone)]
struct Signature {
    index: u16,
    params: Vec<Type>,
    /// For the last parameters.
    defaults: Vec<Value>,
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

#[derive(Default)]
struct Compiler<'s> {
    types: Unifier,
    diags: Vec<Diag>,
    /// The modules that the script uses.
    modules: Vec<&'s str>,
    all_modules: bool,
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
        self.uses(&script.uses);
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
            let params: Vec<Type> = def
                .params
                .iter()
                .map(|p| p.ty.as_ref().map_or(Type::Unknown, |ty| self.type_expr(ty)))
                .collect();
            let defaults = self.defaults(&def.params, &params);
            let ret = def.ret.as_ref().map_or(Type::Unit, |ty| self.type_expr(ty));
            let signature = Signature {
                index,
                params,
                defaults,
                ret,
            };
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

    // Reporting

    fn error(&mut self, span: Span, message: String) {
        self.diags.push(Diag::new(span, message));
    }

    // Code

    // Functions

    // Statements

    // Expressions

    // Calls

    // Changing values in place

    // Control flow

    // Commands
}
