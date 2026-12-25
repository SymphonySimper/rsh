//! Work that goes on in other threads: `spawn` and `par_map`.
//!
//! Each thread has a virtual machine of its own. Values go to it and back as
//! copies, so a script cannot change the same thing from two places. That
//! also keeps [`Value`] free to use the cheaper `Rc`: a script without tasks
//! pays nothing for them.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::Builder;
use std::time::Duration;

use crate::bytecode::{Code, Program};
use crate::commands::Step;
use crate::map::{Key, Keyed};
use crate::prompt::Shell;
use crate::value::{Closure, Data, Failure, Other, Value};
use crate::vm::{Halt, Shared, Statics, Vm, typed};

/// Where output goes, shared by a script and its tasks. Each writes whole
/// lines.
pub type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// Deep calls need the same room as in the main thread. The system only
/// provides what is used.
pub const STACK: usize = 8 << 20;
/// How soon waiting notices Ctrl+C.
const TICK: Duration = Duration::from_millis(50);

/// A copy of a value that can go to another thread.
#[derive(Debug)]
pub enum Plain {
    Unit,
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Tag(u16),
    Str(String),
    List(Vec<Plain>),
    Map(Vec<(Plain, Plain)>),
    Set(Vec<Plain>),
    Data(u16, Vec<Plain>),
    Fn(u16, Vec<Plain>),
    Err(Failure),
    Task(Arc<Task>),
    Command(Vec<Step>),
    Other(Other),
}

impl From<&Value> for Plain {
    fn from(value: &Value) -> Self {
        let all = |values: &[Value]| values.iter().map(Self::from).collect();
        match value {
            Value::Unit => Self::Unit,
            Value::None => Self::None,
            Value::Bool(v) => Self::Bool(*v),
            Value::Int(v) => Self::Int(*v),
            Value::Float(v) => Self::Float(*v),
            Value::Tag(v) => Self::Tag(*v),
            Value::Str(v) => Self::Str(v.to_string()),
            Value::List(v) => Self::List(all(v)),
            Value::Keyed(v) => match &**v {
                Keyed::Map(v) => {
                    let pairs = v
                        .iter()
                        .map(|(k, v)| (Self::from(&Value::from(k)), v.into()));
                    Self::Map(pairs.collect())
                }
                Keyed::Set(v) => Self::Set(v.iter().map(|k| (&Value::from(k)).into()).collect()),
            },
            Value::Data(v) => Self::Data(v.shape, all(&v.fields)),
            Value::Fn(v) => Self::Fn(v.func, all(&v.captures)),
            Value::Err(v) => Self::Err(Failure::clone(v)),
            Value::Task(v) => Self::Task(Arc::clone(v)),
            Value::Command(v) => Self::Command(v.to_vec()),
            Value::Other(v) => Self::Other(Other::clone(v)),
        }
    }
}

impl From<&Plain> for Value {
    fn from(plain: &Plain) -> Self {
        let all = |values: &[Plain]| values.iter().map(Self::from).collect();
        match plain {
            Plain::Unit => Self::Unit,
            Plain::None => Self::None,
            Plain::Bool(v) => Self::Bool(*v),
            Plain::Int(v) => Self::Int(*v),
            Plain::Float(v) => Self::Float(*v),
            Plain::Tag(v) => Self::Tag(*v),
            Plain::Str(v) => Self::str(v.as_str()),
            Plain::List(v) => Self::list(all(v)),
            Plain::Map(v) => {
                let pairs = v.iter().map(|(k, v)| (Key::from(Self::from(k)), v.into()));
                Self::Keyed(Rc::new(Keyed::Map(pairs.collect())))
            }
            Plain::Set(v) => {
                let keys = v.iter().map(|k| Key::from(Self::from(k))).collect();
                Self::Keyed(Rc::new(Keyed::Set(keys)))
            }
            Plain::Data(shape, v) => Self::Data(
                Data {
                    shape: *shape,
                    fields: all(v),
                }
                .into(),
            ),
            Plain::Fn(func, v) => Self::Fn(
                Closure {
                    func: *func,
                    captures: all(v),
                }
                .into(),
            ),
            Plain::Err(v) => Self::Err(v.clone().into()),
            Plain::Task(v) => Self::Task(Arc::clone(v)),
            Plain::Command(v) => Self::Command(v.clone().into()),
            Plain::Other(v) => v.clone().into(),
        }
    }
}

type End = Result<Plain, Halt>;

/// What `spawn` returns.
#[derive(Debug, Default)]
pub struct Task {
    end: Mutex<Option<End>>,
    done: Condvar,
    /// Whether the script has asked for the result, and so knows of a failure.
    seen: AtomicBool,
}

/// Also if another thread has crashed while holding it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // That has been reported, and at worst left something out.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Task {
    pub fn is_done(&self) -> bool {
        lock(&self.end).is_some()
    }

    /// The result, once there is one. What stops a task also stops whoever
    /// waits for it.
    pub fn wait(&self, interrupt: &AtomicBool) -> Result<Value, Halt> {
        self.seen.store(true, Ordering::Relaxed);
        let mut end = lock(&self.end);
        loop {
            match &*end {
                Some(Ok(value)) => return Ok(value.into()),
                Some(Err(halt)) => return Err(halt.clone()),
                None if interrupt.load(Ordering::Relaxed) => return Err(Halt::Exit(130)),
                None => {}
            }
            let woken = self.done.wait_timeout(end, TICK);
            end = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub fn is_seen(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }

    fn finish(&self, result: End) {
        let mut end = lock(&self.end);
        // Only the first counts: see `Finisher`.
        if end.is_none() {
            *end = Some(result);
        }
        drop(end);
        self.done.notify_all();
    }
}

fn crashed() -> Halt {
    Halt::Panic(Failure {
        message: "a task crashed, which is a mistake in rsh".to_owned(),
        code: 1,
        pos: 0,
    })
}

/// Ends a task even if its thread crashes, or others would wait forever.
struct Finisher(Arc<Task>);

impl Drop for Finisher {
    fn drop(&mut self) {
        self.0.finish(Err(crashed()));
    }
}

/// What a thread needs for a virtual machine of its own.
pub struct Seed {
    code: Arc<Code>,
    consts: Vec<Plain>,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    caller_dir: Option<PathBuf>,
    out: Output,
    live: bool,
    interrupt: Arc<AtomicBool>,
    shell: Option<Shell>,
    statics: Shared,
}

impl Seed {
    pub fn new(vm: &Vm) -> Self {
        Self {
            code: Arc::clone(&vm.program.code),
            consts: vm.program.consts.iter().map(Plain::from).collect(),
            args: vm.args.clone(),
            env: vm.env.clone(),
            caller_dir: vm.caller_dir.clone(),
            out: Arc::clone(&vm.out),
            live: vm.live,
            interrupt: Arc::clone(&vm.interrupt),
            shell: vm.shell,
            statics: vm.statics.share(),
        }
    }

    pub fn program(&self) -> Program {
        Program {
            code: Arc::clone(&self.code),
            consts: self.consts.iter().map(Value::from).collect(),
            needs: Vec::new(),
            main: None,
            entries: Vec::new(),
            elsewhere: Vec::new(),
            variables: Vec::new(),
        }
    }

    pub fn vm<'p>(&self, program: &'p Program) -> Vm<'p> {
        let mut vm = Vm::new(program, self.args.clone(), Arc::clone(&self.out), self.live);
        vm.env = self.env.clone();
        vm.caller_dir = self.caller_dir.clone();
        vm.interrupt = Arc::clone(&self.interrupt);
        vm.shell = self.shell;
        vm.statics = Statics::of_task(&self.statics);
        vm.in_task = true;
        vm
    }
}

/// Runs a closure without parameters in the background.
pub fn spawn(vm: &mut Vm, work: &Value) -> Result<Value, Halt> {
    // What was printed before the task comes before what the task prints.
    vm.flush()?;
    let seed = Seed::new(vm);
    let work = Plain::from(work);
    let task = Arc::new(Task::default());
    let finisher = Finisher(Arc::clone(&task));
    let started = Builder::new().stack_size(STACK).spawn(move || {
        let program = seed.program();
        let mut vm = seed.vm(&program);
        let work = Value::from(&work);
        let result = vm.call(typed!(&work, Fn), None, 0);
        let result = result.and_then(|value| vm.flush().map(|()| value));
        let result = vm.finish_tasks(result);
        finisher.0.finish(result.map(|value| Plain::from(&value)));
    });
    if let Err(e) = started {
        return vm.panic(format!("cannot start a task: {e}"));
    }
    vm.tasks.push(Arc::clone(&task));
    Ok(Value::Task(task))
}

/// Calls a closure with each item, several at a time, and keeps the order.
pub fn par_map(vm: &mut Vm, items: &[Value], work: &Value) -> Result<Vec<Value>, Halt> {
    vm.flush()?;
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let mut seed = Seed::new(vm);
    // What one item prints stays together.
    seed.live = false;
    let items: Vec<Plain> = items.iter().map(Plain::from).collect();
    let work = Plain::from(work);
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);

    let worker = || {
        let program = seed.program();
        let mut vm = seed.vm(&program);
        let work = Value::from(&work);
        let mut ends = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else { break };
            let end = vm.call(typed!(&work, Fn), Some(item.into()), 0);
            let end = end.and_then(|value| vm.flush().map(|()| value));
            let end = vm.finish_tasks(end);
            if end.is_err() {
                stop.store(true, Ordering::Relaxed);
            }
            ends.push((at, end.map(|value| Plain::from(&value))));
        }
        ends
    };
    let ends = std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..cores.min(items.len()) {
            match Builder::new().stack_size(STACK).spawn_scoped(scope, worker) {
                Ok(thread) => threads.push(thread),
                // The others do its part.
                Err(_) if !threads.is_empty() => break,
                Err(e) => return Err(format!("cannot start a task: {e}")),
            }
        }
        let ends = threads.into_iter().map(|thread| thread.join());
        let ends = ends.map(|ends| ends.unwrap_or_else(|_| vec![(0, Err(crashed()))]));
        Ok(ends.flatten().collect::<Vec<_>>())
    });
    let mut ends = ends.or_else(|message| vm.panic(message))?;
    ends.sort_by_key(|(at, _)| *at);
    let ends = ends
        .into_iter()
        .map(|(_, end)| end.map(|end| Value::from(&end)));
    ends.collect()
}
