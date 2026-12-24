//! Runs bytecode.

mod commands;
mod output;
mod statics;
mod values;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::bytecode::{Op, Program};
use crate::commands::Host;
use crate::ids::Builtin;
use crate::prompt::{Canvas, Painter, Shell};
use crate::tasks::{Output, Task};
use crate::value::{Closure, Data, Failure, Value};
pub use statics::{Shared, Statics};
pub use values::compare;

/// Calls inside calls before giving up. Each one costs a few registers.
const MAX_CALLS: usize = 100_000;
/// The same for closures called by built-ins, which use the real stack.
const MAX_NESTED: u32 = 200;

/// Why a script stopped early.
#[derive(Clone, Debug)]
pub enum Halt {
    /// Something the checker could not rule out, such as dividing by zero.
    Panic(Failure),
    Exit(i32),
}

struct Call {
    func: u16,
    pc: u32,
    base: u32,
    dst: u16,
}

pub struct Vm<'p> {
    pub program: &'p Program,
    pub args: Vec<String>,
    /// Changes made by `env::set_var`, passed to every command.
    pub env: BTreeMap<String, String>,
    /// Where the user is, if the script is somewhere else.
    pub caller_dir: Option<PathBuf>,
    regs: Vec<Value>,
    calls: Vec<Call>,
    nested: u32,
    /// Whole lines that are not in `out` yet.
    lines: Vec<u8>,
    pub out: Output,
    /// Whether to show each `print` at once, for a person watching.
    pub live: bool,
    /// Where in the script the current instruction is.
    pub pos: u32,
    /// Set from outside to stop the script, as by Ctrl+C.
    pub interrupt: Arc<AtomicBool>,
    pub host: Option<&'p mut dyn Host>,
    /// Whether this is not the main thread, so the keyboard is not ours.
    pub in_task: bool,
    /// What the interactive shell knows, if this runs in it.
    pub shell: Option<Shell>,
    /// The prompt that this draws.
    pub canvas: Option<Arc<Canvas>>,
    /// What `shell::set_prompt` was given.
    pub painter: Option<Arc<Painter>>,
    pub statics: Statics,
    /// Tasks started from here.
    pub tasks: Vec<Arc<Task>>,
}

type Run<T> = Result<T, Halt>;

/// The checker guarantees the types that instructions expect.
macro_rules! typed {
    ($value:expr, $kind:ident) => {
        match $value {
            Value::$kind(inner) => inner,
            other => unreachable!("expected {}, found {other:?}", stringify!($kind)),
        }
    };
}
pub(crate) use typed;

impl<'p> Vm<'p> {
    pub fn new(program: &'p Program, args: Vec<String>, out: Output, live: bool) -> Self {
        Self {
            program,
            args,
            env: BTreeMap::new(),
            caller_dir: None,
            regs: Vec::with_capacity(64),
            calls: Vec::new(),
            nested: 0,
            lines: Vec::new(),
            out,
            live,
            pos: 0,
            interrupt: Arc::default(),
            host: None,
            in_task: false,
            shell: None,
            canvas: None,
            painter: None,
            statics: Statics::new(program.code.statics.len()),
            tasks: Vec::new(),
        }
    }

    /// Runs the script's body and returns its result.
    pub fn run(&mut self) -> Run<Value> {
        self.start(0)
    }

    /// Runs a function, with its arguments in the first registers.
    pub fn start(&mut self, func: u16) -> Run<Value> {
        let result = self.execute(func, 0);
        self.flush()?;
        result
    }

    pub fn panic<T>(&self, message: impl Into<String>) -> Run<T> {
        Err(Halt::Panic(Failure {
            message: message.into(),
            code: 1,
            pos: self.pos,
        }))
    }

    pub fn failure(&self, message: impl Into<String>, code: i32) -> Value {
        Value::Err(Rc::new(Failure {
            message: message.into(),
            code,
            pos: self.pos,
        }))
    }

    // Output

    // Tasks

    // Registers

    /// Calls a closure from a built-in that uses registers up to `top`.
    pub fn call(&mut self, closure: &Rc<Closure>, arg: Option<Value>, top: usize) -> Run<Value> {
        self.reserve(top + 2);
        let mut own = top;
        if let Some(arg) = arg {
            self.regs[top] = arg;
            own += 1;
        }
        self.regs[own] = Value::Fn(Rc::clone(closure));
        self.execute_nested(closure.func, top)
    }

    /// Runs a function that has its arguments from the register `top`.
    fn execute_nested(&mut self, func: u16, top: usize) -> Run<Value> {
        if self.nested == MAX_NESTED {
            return self.panic("functions are nested too deeply");
        }
        self.nested += 1;
        let pos = self.pos;
        let result = self.execute(func, top);
        self.pos = pos;
        self.nested -= 1;
        result
    }

    /// Runs one function to its end, including the script functions it calls.
    fn execute(&mut self, func: u16, base: usize) -> Run<Value> {
        let program = self.program;
        let shared = &*program.code;
        let floor = self.calls.len();
        let mut func_index = func;
        let mut func = &shared.funcs[func as usize];
        let mut code = func.code.as_slice();
        let mut base = base;
        let mut pc = 0usize;
        self.reserve(base + func.regs as usize);

        macro_rules! reg {
            ($r:expr) => {
                self.regs[base + $r as usize]
            };
        }
        macro_rules! int {
            ($r:expr) => {
                *typed!(&reg!($r), Int)
            };
        }
        macro_rules! fail {
            ($($message:tt)*) => {{
                self.pos = func.pos[pc - 1];
                return self.panic(format!($($message)*));
            }};
        }
        macro_rules! checked {
            ($dst:expr, $a:expr, $b:expr, $method:ident, $sign:literal) => {{
                let (a, b): (i64, i64) = ($a, $b);
                match a.$method(b) {
                    Some(v) => reg!($dst) = Value::Int(v),
                    None => fail!("`{a} {} {b}` does not fit in an `int`", $sign),
                }
            }};
        }
        macro_rules! float {
            ($dst:expr, $a:expr, $b:expr, $op:tt) => {{
                let v = typed!(&reg!($a), Float) $op typed!(&reg!($b), Float);
                reg!($dst) = Value::Float(v);
            }};
        }
        macro_rules! check_interrupt {
            () => {
                if self.interrupt.load(Ordering::Relaxed) {
                    return Err(Halt::Exit(130));
                }
            };
        }
        macro_rules! enter {
            ($dst:expr, $base:expr, $func:expr) => {{
                check_interrupt!();
                if self.calls.len() - floor >= MAX_CALLS {
                    fail!("too many calls inside each other: does this function ever stop?");
                }
                self.calls.push(Call {
                    func: func_index,
                    pc: pc as u32,
                    base: base as u32,
                    dst: $dst,
                });
                base += $base as usize;
                func_index = $func;
                func = &shared.funcs[func_index as usize];
                code = func.code.as_slice();
                pc = 0;
                self.reserve(base + func.regs as usize);
            }};
        }

        loop {
            let op = code[pc];
            pc += 1;
            match op {
                Op::Unit { dst } => reg!(dst) = Value::Unit,
                Op::None { dst } => reg!(dst) = Value::None,
                Op::Bool { dst, value } => reg!(dst) = Value::Bool(value),
                Op::Int { dst, value } => reg!(dst) = Value::Int(value.into()),
                Op::Const { dst, index } => reg!(dst) = program.consts[index as usize].clone(),
                Op::Static { dst, index } => {
                    self.pos = func.pos[pc - 1];
                    reg!(dst) = self.static_value(index, base + func.regs as usize)?;
                }
                Op::Copy { dst, src } => reg!(dst) = reg!(src).clone(),
                Op::Take { dst, src } => reg!(dst) = std::mem::take(&mut reg!(src)),

                Op::AddInt { dst, a, b } => checked!(dst, int!(a), int!(b), checked_add, "+"),
                Op::SubInt { dst, a, b } => checked!(dst, int!(a), int!(b), checked_sub, "-"),
                Op::MulInt { dst, a, b } => checked!(dst, int!(a), int!(b), checked_mul, "*"),
                Op::AddImm { dst, a, imm } => {
                    checked!(dst, int!(a), i64::from(imm), checked_add, "+")
                }
                Op::DivInt { b, .. } | Op::RemInt { b, .. } if int!(b) == 0 => {
                    fail!("cannot divide by zero")
                }
                Op::DivInt { dst, a, b } => checked!(dst, int!(a), int!(b), checked_div, "/"),
                Op::RemInt { dst, a, b } => checked!(dst, int!(a), int!(b), checked_rem, "%"),
                Op::NegInt { dst, src } => checked!(dst, 0, int!(src), checked_sub, "-"),
                Op::AddFloat { dst, a, b } => float!(dst, a, b, +),
                Op::SubFloat { dst, a, b } => float!(dst, a, b, -),
                Op::MulFloat { dst, a, b } => float!(dst, a, b, *),
                Op::DivFloat { dst, a, b } => float!(dst, a, b, /),
                Op::RemFloat { dst, a, b } => float!(dst, a, b, %),
                Op::NegFloat { dst, src } => {
                    reg!(dst) = Value::Float(-*typed!(&reg!(src), Float));
                }
                Op::Not { dst, src } => reg!(dst) = Value::Bool(!*typed!(&reg!(src), Bool)),
                Op::AddStr { dst, a, b } => {
                    let (a, b) = (typed!(&reg!(a), Str), typed!(&reg!(b), Str));
                    let text = [a.as_str(), b.as_str()].concat();
                    reg!(dst) = Value::str(text);
                }
                Op::AppendStr { dst, src } => {
                    let more = reg!(src).clone();
                    let text = typed!(&mut reg!(dst), Str);
                    Rc::make_mut(text).push_str(typed!(&more, Str));
                }
                Op::Concat {
                    dst,
                    base: from,
                    len,
                } => {
                    let mut text = String::new();
                    for i in 0..len {
                        let part = std::mem::take(&mut reg!(from + i));
                        part.show(&shared.shapes, &mut text);
                    }
                    reg!(dst) = Value::str(text);
                }

                Op::Eq { dst, a, b } => reg!(dst) = Value::Bool(reg!(a) == reg!(b)),
                Op::Ne { dst, a, b } => reg!(dst) = Value::Bool(reg!(a) != reg!(b)),
                Op::Lt { dst, a, b } => {
                    let less = compare(&reg!(a), &reg!(b)).is_some_and(|o| o.is_lt());
                    reg!(dst) = Value::Bool(less);
                }
                Op::Le { dst, a, b } => {
                    let less = compare(&reg!(a), &reg!(b)).is_some_and(|o| o.is_le());
                    reg!(dst) = Value::Bool(less);
                }
                Op::LtInt { dst, a, b } => reg!(dst) = Value::Bool(int!(a) < int!(b)),
                Op::LeInt { dst, a, b } => reg!(dst) = Value::Bool(int!(a) <= int!(b)),
                Op::LtImm { dst, a, imm } => reg!(dst) = Value::Bool(int!(a) < imm.into()),
                Op::GtImm { dst, a, imm } => reg!(dst) = Value::Bool(int!(a) > imm.into()),
                Op::EqImm { dst, a, imm } => reg!(dst) = Value::Bool(int!(a) == imm.into()),
                Op::NeImm { dst, a, imm } => reg!(dst) = Value::Bool(int!(a) != imm.into()),

                Op::Jump { to } => {
                    if (to as usize) < pc {
                        check_interrupt!();
                    }
                    pc = to as usize;
                }
                Op::JumpIf { cond, to } => {
                    if *typed!(&reg!(cond), Bool) {
                        pc = to as usize;
                    }
                }
                Op::JumpUnless { cond, to } => {
                    if !*typed!(&reg!(cond), Bool) {
                        pc = to as usize;
                    }
                }
                Op::UnlessLt { a, b, to } => {
                    if int!(a) >= int!(b) {
                        pc = to as usize;
                    }
                }
                Op::UnlessLe { a, b, to } => {
                    if int!(a) > int!(b) {
                        pc = to as usize;
                    }
                }
                Op::UnlessLtImm { a, imm, to } => {
                    if int!(a) >= imm.into() {
                        pc = to as usize;
                    }
                }
                Op::UnlessGtImm { a, imm, to } => {
                    if int!(a) <= imm.into() {
                        pc = to as usize;
                    }
                }
                Op::UnlessEqImm { a, imm, to } => {
                    if int!(a) != i64::from(imm) {
                        pc = to as usize;
                    }
                }
                Op::UnlessNeImm { a, imm, to } => {
                    if int!(a) == i64::from(imm) {
                        pc = to as usize;
                    }
                }
                Op::UnlessSome { src, to } => {
                    if matches!(reg!(src), Value::None) {
                        pc = to as usize;
                    }
                }
                Op::UnlessNone { src, to } => {
                    if !matches!(reg!(src), Value::None) {
                        pc = to as usize;
                    }
                }
                Op::UnlessOk { src, to } => {
                    if matches!(reg!(src), Value::Err(_)) {
                        pc = to as usize;
                    }
                }
                Op::UnlessErr { src, to } => {
                    if !matches!(reg!(src), Value::Err(_)) {
                        pc = to as usize;
                    }
                }
                Op::UnlessShape { src, shape, to } => {
                    let found = match &reg!(src) {
                        Value::Tag(found) => *found,
                        value => typed!(value, Data).shape,
                    };
                    if found != shape {
                        pc = to as usize;
                    }
                }

                Op::ForInt { base: at, to } => {
                    check_interrupt!();
                    let next = int!(at);
                    if next < int!(at + 1) {
                        reg!(at) = Value::Int(next + 1);
                        reg!(at + 2) = Value::Int(next);
                        pc = to as usize;
                    }
                }
                Op::ForList { base: at, to } => {
                    check_interrupt!();
                    let next = int!(at + 1);
                    let item = typed!(&reg!(at), List).get(next as usize).cloned();
                    if let Some(item) = item {
                        reg!(at + 1) = Value::Int(next + 1);
                        reg!(at + 2) = item;
                        pc = to as usize;
                    } else {
                        // Let go of the list, so that changing it is cheap.
                        reg!(at) = Value::Unit;
                    }
                }

                Op::List {
                    dst,
                    base: from,
                    len,
                } => {
                    let from = base + from as usize;
                    let items = self.regs[from..from + len as usize].iter_mut();
                    let items = items.map(std::mem::take).collect();
                    reg!(dst) = Value::list(items);
                }
                Op::Shape {
                    dst,
                    base: from,
                    shape,
                } => {
                    let len = shared.shapes[shape as usize].len as usize;
                    reg!(dst) = if len == 0 {
                        Value::Tag(shape)
                    } else {
                        let from = base + from as usize;
                        let fields = self.regs[from..from + len].iter_mut();
                        let fields = fields.map(std::mem::take).collect();
                        Value::Data(Rc::new(Data { shape, fields }))
                    };
                }
                Op::Field { dst, src, index } => {
                    let value = typed!(&reg!(src), Data).fields[index as usize].clone();
                    reg!(dst) = value;
                }
                Op::TakeField { dst, src, index } => {
                    let data = Rc::make_mut(typed!(&mut reg!(src), Data));
                    let value = std::mem::take(&mut data.fields[index as usize]);
                    reg!(dst) = value;
                }
                Op::SetField { dst, index, src } => {
                    let value = std::mem::take(&mut reg!(src));
                    let data = Rc::make_mut(typed!(&mut reg!(dst), Data));
                    data.fields[index as usize] = value;
                }
                Op::Index { dst, src, index } => {
                    let at = int!(index);
                    let list = typed!(&reg!(src), List);
                    match usize::try_from(at).ok().and_then(|at| list.get(at)) {
                        Some(value) => reg!(dst) = value.clone(),
                        None => fail!("no item {at} in a list of {}", list.len()),
                    }
                }
                Op::TakeIndex { dst, src, index } => {
                    let at = int!(index);
                    let list = Rc::make_mut(typed!(&mut reg!(src), List));
                    let len = list.len();
                    match usize::try_from(at).ok().and_then(|at| list.get_mut(at)) {
                        Some(value) => reg!(dst) = std::mem::take(value),
                        None => fail!("no item {at} in a list of {len}"),
                    }
                }
                Op::SetIndex { dst, index, src } => {
                    let at = int!(index);
                    let value = std::mem::take(&mut reg!(src));
                    let list = Rc::make_mut(typed!(&mut reg!(dst), List));
                    let len = list.len();
                    match usize::try_from(at).ok().and_then(|at| list.get_mut(at)) {
                        Some(slot) => *slot = value,
                        None => fail!("no item {at} in a list of {len}"),
                    }
                }
                Op::Push { list, src } => {
                    let value = std::mem::take(&mut reg!(src));
                    Rc::make_mut(typed!(&mut reg!(list), List)).push(value);
                }
                Op::Append { list, src } => {
                    let more = std::mem::take(&mut reg!(src));
                    let list = Rc::make_mut(typed!(&mut reg!(list), List));
                    list.extend(typed!(&more, List).iter().cloned());
                }
                Op::Pop { dst, list } => {
                    let last = Rc::make_mut(typed!(&mut reg!(list), List)).pop();
                    reg!(dst) = last.unwrap_or(Value::None);
                }

                Op::MakeErr { dst, src } => {
                    self.pos = func.pos[pc - 1];
                    let message = std::mem::take(&mut reg!(src));
                    let message = typed!(&message, Str).as_str();
                    reg!(dst) = self.failure(message, 1);
                }
                Op::Closure {
                    dst,
                    base: from,
                    func,
                } => {
                    let len = shared.funcs[func as usize].captures as usize;
                    let from = base + from as usize;
                    let captures = self.regs[from..from + len].iter_mut();
                    let captures = captures.map(std::mem::take).collect();
                    reg!(dst) = Value::Fn(Rc::new(Closure { func, captures }));
                }
                Op::Capture {
                    dst,
                    closure,
                    index,
                } => {
                    let value = typed!(&reg!(closure), Fn).captures[index as usize].clone();
                    reg!(dst) = value;
                }
                Op::Call {
                    dst,
                    base: at,
                    func: callee,
                } => enter!(dst, at, callee),
                Op::CallValue {
                    dst,
                    base: at,
                    callee,
                } => {
                    let closure = Rc::clone(typed!(&reg!(callee), Fn));
                    let callee = closure.func;
                    let params = shared.funcs[callee as usize].params;
                    reg!(at + params) = Value::Fn(closure);
                    enter!(dst, at, callee);
                }
                Op::Builtin { dst, base: at, id } => {
                    self.pos = func.pos[pc - 1];
                    let value = self.builtin(id, base + at as usize)?;
                    reg!(dst) = value;
                }
                Op::Command {
                    dst,
                    base: at,
                    index,
                } => {
                    self.pos = func.pos[pc - 1];
                    let plan = &shared.commands[index as usize];
                    let top = base + func.regs as usize;
                    let value = self.command(plan, base + at as usize, top)?;
                    reg!(dst) = value;
                }

                Op::TryOk { src } if !matches!(reg!(src), Value::Err(_)) => {}
                Op::TrySome { src } if !matches!(reg!(src), Value::None) => {}
                Op::Return { src } | Op::TryOk { src } | Op::TrySome { src } => {
                    let value = std::mem::take(&mut reg!(src));
                    if base == 0 && self.host.is_some() {
                        // At the prompt, the registers hold its variables.
                        return Ok(value);
                    }
                    // Let go of what the call held, so later changes to shared
                    // lists and text do not have to copy them.
                    for slot in &mut self.regs[base..base + func.regs as usize] {
                        if !slot.is_plain() {
                            *slot = Value::Unit;
                        }
                    }
                    if self.calls.len() == floor {
                        return Ok(value);
                    }
                    let Some(call) = self.calls.pop() else {
                        return Ok(value);
                    };
                    func_index = call.func;
                    func = &shared.funcs[func_index as usize];
                    code = func.code.as_slice();
                    pc = call.pc as usize;
                    base = call.base as usize;
                    reg!(call.dst) = value;
                }
            }
        }
    }

    fn builtin(&mut self, id: Builtin, base: usize) -> Run<Value> {
        crate::builtins::run(self, id, base)
    }
}
