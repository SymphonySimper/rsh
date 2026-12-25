//! Draws the prompt with a function of the user, without ever waiting for it.
//!
//! The function runs in a thread of its own and adds parts to a [`Canvas`].
//! The shell shows what is there after a moment. What comes later is filled
//! in, and a slow part has a thread for itself, so the rest need not wait.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::tasks::{Plain, STACK, Seed};
use crate::value::Value;
use crate::vm::{Halt, Vm, typed};

/// How many threads may be at work for the prompt. With this many, something
/// hangs, and another would hang too. Slow parts leave some for the rest.
const LIMIT: usize = 8;
const SLOW_LIMIT: usize = 4;

/// What the shell knows, for the functions in `shell`.
#[derive(Clone, Copy)]
pub struct Shell {
    /// How the last line ended, and how long it took.
    pub status: i32,
    pub duration: Duration,
    pub path: fn() -> String,
    pub branch: fn() -> Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    /// `None` until it is known.
    Slow(Option<String>),
    /// The time of day, which the shell fills in.
    Clock,
    /// What follows in this row goes to its end.
    AlignRight,
    /// The footer is before this, and the prompt after it.
    Start,
    NewLine,
}

#[derive(Default)]
struct State {
    parts: Vec<Part>,
    /// The function has returned, so no more parts will come.
    ended: bool,
    failed: Option<String>,
}

#[derive(Default)]
pub struct Canvas {
    state: Mutex<State>,
    changed: Condvar,
    /// Set when nobody looks at it any more.
    interrupt: Arc<AtomicBool>,
    running: Arc<AtomicUsize>,
}

impl Canvas {
    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until all is there, or for `whole` until the function has
    /// returned, and for `slow` until the slow parts are there.
    pub fn wait(&self, whole: Duration, slow: Duration) {
        let start = Instant::now();
        let mut state = self.lock();
        loop {
            let limit = match state.ended {
                true if !state.parts.contains(&Part::Slow(None)) => return,
                true => slow,
                false => whole,
            };
            let Some(left) = limit.checked_sub(start.elapsed()) else {
                return;
            };
            let woken = self.changed.wait_timeout(state, left);
            state = woken.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    pub fn parts(&self) -> Vec<Part> {
        self.lock().parts.clone()
    }

    /// Whether nothing will change any more.
    pub fn is_done(&self) -> bool {
        let state = self.lock();
        state.ended && !state.parts.contains(&Part::Slow(None))
    }

    pub fn has_ended(&self) -> bool {
        self.lock().ended
    }

    /// What went wrong in the function.
    pub fn failure(&self) -> Option<String> {
        self.lock().failed.clone()
    }

    pub fn stop(&self) {
        self.interrupt.store(true, Ordering::Relaxed);
    }

    fn fail(&self, halt: Halt) {
        let message = match halt {
            // Nobody is waiting for this any more.
            _ if self.interrupt.load(Ordering::Relaxed) => return,
            Halt::Panic(e) => e.message,
            Halt::Exit(_) => "`exit` does not work in the prompt".to_owned(),
        };
        self.change(|state| {
            state.failed.get_or_insert(message);
        });
    }

    /// Runs something in a thread, unless too many hang already. Returns whether
    /// it started.
    fn thread(
        self: &Arc<Self>,
        limit: usize,
        work: impl FnOnce(&Arc<Self>) + Send + 'static,
    ) -> bool {
        if self.running.fetch_add(1, Ordering::AcqRel) >= limit {
            self.running.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        let canvas = Arc::clone(self);
        let thread = std::thread::Builder::new().stack_size(STACK);
        let started = thread.spawn(move || {
            work(&canvas);
            canvas.running.fetch_sub(1, Ordering::AcqRel);
        });
        if started.is_err() {
            self.running.fetch_sub(1, Ordering::AcqRel);
        }
        started.is_ok()
    }
}

/// The function that draws the prompt, given to `shell::set_prompt`.
pub struct Painter {
    seed: Seed,
    work: Plain,
    running: Arc<AtomicUsize>,
}

impl Painter {
    pub fn new(vm: &Vm, work: &Value) -> Arc<Self> {
        Arc::new(Self {
            seed: Seed::new(vm),
            work: work.into(),
            running: Arc::default(),
        })
    }

    fn draw(&self, shell: Shell, env: BTreeMap<String, String>, canvas: &Arc<Canvas>) {
        let program = self.seed.program();
        let mut vm = self.seed.vm(&program);
        vm.env = env;
        vm.shell = Some(shell);
        vm.canvas = Some(Arc::clone(canvas));
        vm.interrupt = Arc::clone(&canvas.interrupt);
        let work = Value::from(&self.work);
        // The closure gets the canvas, which is always the one of the machine
        // it runs in.
        if let Err(halt) = vm.call(typed!(&work, Fn), Some(Value::Unit), 0) {
            canvas.fail(halt);
        }
    }
}

/// What the user has set, or nothing where they have not.
#[derive(Clone, Default)]
pub struct Painters {
    pub prompt: Option<Arc<Painter>>,
    /// Draws what follows the output of a line.
    pub footer: Option<Arc<Painter>>,
}

impl Painters {
    /// Takes over what others have.
    pub fn update(&mut self, others: Self) {
        self.prompt = others.prompt.or(self.prompt.take());
        self.footer = others.footer.or(self.footer.take());
    }

    /// Starts to draw the prompt, and before it the footer, if there is
    /// something for it to follow.
    pub fn paint(
        &self,
        shell: Shell,
        env: &BTreeMap<String, String>,
        follows: bool,
    ) -> Option<Arc<Canvas>> {
        let prompt = Arc::clone(self.prompt.as_ref()?);
        let footer = self.footer.clone().filter(|_| follows);
        let canvas = Arc::new(Canvas {
            running: Arc::clone(&prompt.running),
            ..Canvas::default()
        });
        let env = env.clone();
        let started = canvas.thread(LIMIT, move |canvas| {
            if let Some(footer) = footer {
                footer.draw(shell, env.clone(), canvas);
                // The prompt starts in a row of its own.
                canvas.change(|state| {
                    if state
                        .parts
                        .last()
                        .is_some_and(|last| *last != Part::NewLine)
                    {
                        state.parts.push(Part::NewLine);
                    }
                    state.parts.push(Part::Start);
                });
            }
            prompt.draw(shell, env, canvas);
            canvas.change(|state| state.ended = true);
        });
        if !started {
            canvas.change(|state| state.ended = true);
        }
        Some(canvas)
    }
}

/// The methods of the canvas.
pub fn add(vm: &Vm, part: Part) -> Result<Value, Halt> {
    let Some(canvas) = &vm.canvas else {
        return vm.panic("the prompt can only be changed by the function that draws it");
    };
    canvas.change(|state| state.parts.push(part));
    Ok(Value::Unit)
}

pub fn add_slow(vm: &Vm, work: &Value) -> Result<Value, Halt> {
    add(vm, Part::Slow(None))?;
    let Some(canvas) = &vm.canvas else {
        return Ok(Value::Unit);
    };
    let at = canvas.lock().parts.len() - 1;
    let (seed, work) = (Seed::new(vm), Plain::from(work));
    let started = canvas.thread(SLOW_LIMIT, move |canvas| {
        let program = seed.program();
        let mut vm = seed.vm(&program);
        let work = Value::from(&work);
        let text = match vm.call(typed!(&work, Fn), None, 0) {
            Ok(value) => typed!(value, Str).to_string(),
            Err(halt) => {
                canvas.fail(halt);
                String::new()
            }
        };
        canvas.change(|state| state.parts[at] = Part::Slow(Some(text)));
    });
    if !started {
        canvas.change(|state| state.parts[at] = Part::Slow(Some(String::new())));
    }
    Ok(Value::Unit)
}
