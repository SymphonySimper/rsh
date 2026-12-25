//! Checks a script and turns it into bytecode, in one pass.
//!
//! Errors do not stop the pass: the broken part gets the type `Unknown`, which
//! matches anything, so one run reports every mistake once.

mod calls;
mod commands;
mod data;
mod emit;
mod entries;
mod expr;
mod flow;
mod items;
mod matching;
mod modules;
mod names;
pub use names::closest;
pub(crate) use names::list;
mod operators;
mod places;
mod statics;
mod types;

use modules::{Key, Module};
use std::collections::HashMap;
use std::sync::Arc;

use crate::ast::{Block, Script};
use crate::bytecode::{Code, CommandPlan, Func, Op, Program, Reg, Shape, Static, Variable};
use crate::diag::{Diag, Span};
use crate::entry::Entry;
use crate::ids::Builtin;
use crate::signatures;
use crate::systems::Systems;
use crate::types::{Type, Unifier};
use crate::value::Value;

/// Stands for "no register": the value is not used.
const DISCARD: Reg = Reg::MAX;

/// What the code is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    /// A file, where all code is in functions.
    #[default]
    File,
    /// The configuration of the shell: also a file, but it can use `shell`.
    Config,
    /// A few lines that somebody typed or wrote down.
    Loose,
}

/// Checks a script. Fails with every mistake found, in order.
pub fn compile(script: &Script, form: Form) -> Result<Program, Vec<Diag>> {
    let mut compiler = Compiler {
        form,
        ..Compiler::default()
    };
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
    /// For the last parameters.
    ret: Type,
    public: bool,
    /// Where there is one of this name.
    systems: Systems,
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
    modules: Vec<Module<'s>>,
    /// Where the code that is being checked is.
    module: u16,
    functions: HashMap<Key<'s>, Signature>,
    statics: HashMap<Key<'s>, statics::Item>,
    /// Structs and enums, and whether they are `pub`.
    named: HashMap<Key<'s>, (Type, bool)>,
    structs: Vec<StructInfo<'s>>,
    enums: Vec<EnumInfo<'s>>,
    frames: Vec<Frame<'s>>,
    /// Types that must turn out to be printable, or not nested.
    show_later: Vec<(Span, Type)>,
    nest_later: Vec<(Span, Type)>,
    compare_later: Vec<(Span, Type)>,
    key_later: Vec<(Span, Type)>,

    funcs: Vec<Option<Func>>,
    static_funcs: Vec<Static>,
    consts: Vec<Value>,
    shapes: Vec<Shape>,
    commands: Vec<CommandPlan>,
    needs: Vec<(String, Span, u16)>,
    /// Programs that the script asks for with `program::has`.
    optional: Vec<String>,
    main: Option<Entry>,
    entries: Vec<Entry>,
    elsewhere: Vec<(String, Systems)>,

    /// Where the code that is being checked runs.
    systems: Systems,

    form: Form,
    /// The variables of earlier lines, at the prompt.
    given: Option<&'s [Variable]>,
    variables: Vec<Variable>,
}

impl<'s> Compiler<'s> {
    // Setup

    fn script(&mut self, script: &Script<'s>) {
        for (name, ty, fields) in signatures::STRUCTS {
            self.add_struct(name, fields.to_vec());
            self.named.insert((modules::STD, name), (ty, true));
        }
        let modules = self.modules(script);
        self.types(&modules);

        self.funcs.push(None);
        for (module, script) in &modules {
            self.module = *module;
            for def in &script.functions {
                self.signature(def);
            }
        }
        let mut index = 0;
        for (module, script) in &modules {
            self.module = *module;
            for def in &script.statics {
                self.static_type(index, def);
                index += 1;
            }
        }

        let mut index = 0;
        for (module, script) in &modules {
            self.module = *module;
            for def in &script.functions {
                index += 1;
                self.function_body(def, index);
            }
        }
        self.systems = Systems::ALL;
        for (module, script) in &modules {
            self.module = *module;
            for def in &script.statics {
                self.static_value(def);
            }
            if let Some(span) = script.body.first().filter(|_| *module != modules::ROOT) {
                let diag = Diag::new(span, "code belongs in a function");
                self.diags
                    .push(diag.help("a module only defines what others use"));
            }
        }
        self.module = modules::ROOT;
        if self.given.is_some() {
            // A line at the prompt runs only here.
            self.systems = Systems::here();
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
            // At the prompt, each `pub fn` is a command.
            self.commands_in(script, "");
            self.prompt_line(body, dst);
        } else if self.entries(script) {
            // The others are started with their arguments.
            if let Some(main) = self.main.as_ref().filter(|main| main.params.is_empty()) {
                let call = Op::Call {
                    dst,
                    base: dst + 1,
                    func: main.func,
                };
                self.emit(call, body.span);
            }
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
                    let name = &local.name;
                    let usual = match self.types.resolve(&local.ty) {
                        Type::Map(_) => "HashMap<str, int> = HashMap::new()",
                        Type::Set(_) => "HashSet<str> = HashSet::new()",
                        _ => "List<int> = []",
                    };
                    let diag = Diag::new(span, format!("the type of `{name}` is not known"));
                    self.diags
                        .push(diag.help(format!("add it, as in `let {name}: {usual};`")));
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
        for (span, ty) in std::mem::take(&mut self.key_later) {
            if let Some(bad) = self.not_a_key(&ty, 0) {
                let diag = Diag::new(span, format!("`{}` cannot be a key", self.show(&bad)));
                self.diags.push(match bad {
                    Type::Float => {
                        diag.help("two that look the same can differ: use an `int` or text")
                    }
                    _ => diag.help("use text, numbers, or structs, enums and lists of them"),
                });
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
        let code = Code {
            funcs: self.funcs.into_iter().flatten().collect(),
            shapes: self.shapes,
            commands: self.commands,
            statics: self.static_funcs,
        };
        let circles = statics::circles(&code, &self.statics);
        if !circles.is_empty() {
            return Err(circles);
        }
        Ok(Program {
            code: Arc::new(code),
            consts: self.consts,
            needs: self
                .needs
                .into_iter()
                .filter(|(name, ..)| !self.optional.contains(name))
                .collect(),
            main: self.main,
            entries: self.entries,
            elsewhere: self.elsewhere,
            variables: self.variables,
        })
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
