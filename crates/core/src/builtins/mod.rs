//! Built-in functions and methods.

mod maps;
mod system;

use std::cmp::Ordering;
use std::io::{self, IsTerminal, Write};
use std::rc::Rc;
use std::sync::{LazyLock, atomic};
use std::time::{Duration, Instant};

use crate::facts;
use crate::ids::Builtin as B;
use crate::prompt::{self, Painter, Part};
use crate::tasks;
use crate::value::{Failure, Other, Value};
use crate::vm::{Halt, Vm, compare, typed};

/// Runs a built-in with its arguments in the registers from `base`.
pub fn run(vm: &mut Vm, id: B, base: usize) -> Result<Value, Halt> {
    // The most arguments any built-in takes, counting the receiver.
    let top = base + 3;
    macro_rules! arg {
        ($i:literal, $kind:ident) => {
            typed!(vm.take(base + $i), $kind)
        };
    }
    Ok(match id {
        B::Print => {
            let value = vm.take(base);
            vm.print(&value)?;
            Value::Unit
        }
        B::PrintErr => {
            let mut text = String::new();
            vm.take(base).show(&vm.program.code.shapes, &mut text);
            text.push('\n');
            vm.flush()?;
            // There is nowhere left to report a failure to write this.
            let _ = io::stderr().write_all(text.as_bytes());
            Value::Unit
        }
        B::Exit => return Err(Halt::Exit(arg!(0, Int) as i32)),
        B::Red => colour(&arg!(0, Str), "31"),
        B::Green => colour(&arg!(0, Str), "32"),
        B::Yellow => colour(&arg!(0, Str), "33"),
        B::Blue => colour(&arg!(0, Str), "34"),
        B::Purple => colour(&arg!(0, Str), "35"),
        B::Cyan => colour(&arg!(0, Str), "36"),
        B::Grey => colour(&arg!(0, Str), "90"),
        B::Bold => colour(&arg!(0, Str), "1"),

        B::Spawn => {
            let work = vm.take(base);
            tasks::spawn(vm, &work)?
        }
        B::ShellStatus => Value::Int(vm.shell.map_or(0, |shell| shell.status).into()),
        B::ShellDuration => {
            let duration = vm.shell.map(|shell| shell.duration);
            Other::Duration(duration.unwrap_or_default()).into()
        }
        B::ShellPath => Value::str(vm.shell.map(|shell| (shell.path)()).unwrap_or_default()),
        B::ShellBranch => option(vm.shell.and_then(|shell| (shell.branch)()).map(Value::str)),
        B::Disable => {
            let name = arg!(0, Str);
            if let Some(Err(message)) = vm.host.as_mut().map(|host| host.disable(&name)) {
                return vm.panic(message);
            }
            Value::Unit
        }
        B::SetPrompt => {
            let work = vm.take(base);
            vm.painters.prompt = Some(Painter::new(vm, &work));
            Value::Unit
        }
        B::SetFooter => {
            let work = vm.take(base);
            vm.painters.footer = Some(Painter::new(vm, &work));
            Value::Unit
        }
        B::PromptAdd => {
            let text = arg!(1, Str).to_string();
            prompt::add(vm, Part::Text(text))?
        }
        B::PromptNewLine => prompt::add(vm, Part::NewLine)?,
        B::PromptAlignRight => prompt::add(vm, Part::AlignRight)?,
        B::PromptClock => prompt::add(vm, Part::Clock)?,
        B::PromptSlow => {
            let work = vm.take(base + 1);
            prompt::add_slow(vm, &work)?
        }
        B::ParMap => {
            let (list, by) = (arg!(0, List), vm.take(base + 1));
            Value::list(tasks::par_map(vm, &list, &by)?)
        }
        B::CommandStatus
        | B::CommandOutput
        | B::CommandEnv
        | B::CommandDir
        | B::CommandPipe
        | B::CommandInput
        | B::CommandWrite
        | B::CommandAppend
        | B::ExitSuccess
        | B::ExitCode
        | B::ExitOk
        | B::OutputOk => vm.command_method(id, base)?,
        B::TaskWait => arg!(0, Task).wait(&vm.interrupt)?,
        B::TaskIsDone => Value::Bool(arg!(0, Task).is_done()),
        B::Sleep => {
            let seconds = arg!(0, Float);
            let Ok(time) = Duration::try_from_secs_f64(seconds) else {
                return vm.panic(format!("cannot sleep for {seconds} seconds"));
            };
            vm.flush()?;
            let start = Instant::now();
            while let Some(left) = time.checked_sub(start.elapsed()).filter(|t| !t.is_zero()) {
                if vm.interrupt.load(atomic::Ordering::Relaxed) {
                    return Err(Halt::Exit(130));
                }
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
            Value::Unit
        }

        B::Now => Other::Instant(Instant::now()).into(),
        B::Elapsed | B::AsSecs | B::AsMillis => match &*arg!(0, Other) {
            Other::Instant(start) => Other::Duration(start.elapsed()).into(),
            Other::Duration(time) if id == B::AsSecs => Value::Float(time.as_secs_f64()),
            Other::Duration(time) => Value::Int(time.as_millis() as i64),
            Other::Exit(_) => unreachable!("the checker knows the type"),
        },

        B::StrLen => Value::Int(arg!(0, Str).len() as i64),
        B::StrIsEmpty => Value::Bool(arg!(0, Str).is_empty()),
        B::Trim => Value::str(arg!(0, Str).trim()),
        B::TrimStart => Value::str(arg!(0, Str).trim_start()),
        B::TrimEnd => Value::str(arg!(0, Str).trim_end()),
        B::Upper => Value::str(arg!(0, Str).to_uppercase()),
        B::Lower => Value::str(arg!(0, Str).to_lowercase()),
        B::Replace => {
            let (text, from, to) = (arg!(0, Str), arg!(1, Str), arg!(2, Str));
            Value::str(text.replace(from.as_str(), &to))
        }
        B::StrContains => Value::Bool(arg!(0, Str).contains(arg!(1, Str).as_str())),
        B::StartsWith => Value::Bool(arg!(0, Str).starts_with(arg!(1, Str).as_str())),
        B::EndsWith => Value::Bool(arg!(0, Str).ends_with(arg!(1, Str).as_str())),
        B::Split => {
            let (text, by) = (arg!(0, Str), arg!(1, Str));
            Value::list(text.split(by.as_str()).map(Value::str).collect())
        }
        B::Lines => Value::list(arg!(0, Str).lines().map(Value::str).collect()),
        B::StrFind => {
            let at = arg!(0, Str).find(arg!(1, Str).as_str());
            option(at.map(|at| Value::Int(at as i64)))
        }
        B::StripPrefix => {
            let text = arg!(0, Str);
            option(text.strip_prefix(arg!(1, Str).as_str()).map(Value::str))
        }
        B::StripSuffix => {
            let text = arg!(0, Str);
            option(text.strip_suffix(arg!(1, Str).as_str()).map(Value::str))
        }
        B::Repeat => {
            let (text, times) = (arg!(0, Str), arg!(1, Int));
            let times = usize::try_from(times).unwrap_or(0);
            // `str::repeat` stops the whole program if the size overflows.
            match text.len().checked_mul(times) {
                Some(len) if len <= isize::MAX as usize => Value::str(text.repeat(times)),
                _ => return vm.panic("the repeated text is too long"),
            }
        }
        B::ParseInt => {
            let text = arg!(0, Str);
            match text.trim().parse() {
                Ok(v) => Value::Int(v),
                Err(_) => vm.failure(format!("`{text}` is not a whole number"), 1),
            }
        }
        B::ParseFloat => {
            let text = arg!(0, Str);
            match text.trim().parse() {
                Ok(v) => Value::Float(v),
                Err(_) => vm.failure(format!("`{text}` is not a number"), 1),
            }
        }

        B::ListLen => Value::Int(arg!(0, List).len() as i64),
        B::ListIsEmpty => Value::Bool(arg!(0, List).is_empty()),
        B::Get => {
            let (list, at) = (arg!(0, List), arg!(1, Int));
            option(
                usize::try_from(at)
                    .ok()
                    .and_then(|at| list.get(at).cloned()),
            )
        }
        B::First => option(arg!(0, List).first().cloned()),
        B::Last => option(arg!(0, List).last().cloned()),
        B::ListContains => {
            let item = vm.take(base + 1);
            Value::Bool(arg!(0, List).contains(&item))
        }
        B::Join => {
            let (list, by) = (arg!(0, List), arg!(1, Str));
            let mut text = String::new();
            for (i, item) in list.iter().enumerate() {
                if i > 0 {
                    text.push_str(&by);
                }
                text.push_str(typed!(item, Str));
            }
            Value::str(text)
        }
        B::Reversed => {
            let mut list = arg!(0, List);
            Rc::make_mut(&mut list).reverse();
            Value::List(list)
        }
        B::Sorted => {
            let mut list = arg!(0, List);
            Rc::make_mut(&mut list).sort_by(order);
            Value::List(list)
        }
        B::SortedBy => {
            let (list, by) = (arg!(0, List), arg!(1, Fn));
            let mut keyed = Vec::with_capacity(list.len());
            for item in list.iter() {
                keyed.push((vm.call(&by, Some(item.clone()), top)?, item.clone()));
            }
            keyed.sort_by(|a, b| order(&a.0, &b.0));
            Value::list(keyed.into_iter().map(|(_, item)| item).collect())
        }
        B::Map => {
            let (list, by) = (arg!(0, List), arg!(1, Fn));
            let mut out = Vec::with_capacity(list.len());
            for item in list.iter() {
                out.push(vm.call(&by, Some(item.clone()), top)?);
            }
            Value::list(out)
        }
        B::Filter => {
            let (list, test) = (arg!(0, List), arg!(1, Fn));
            let mut out = Vec::new();
            for item in list.iter() {
                if typed!(vm.call(&test, Some(item.clone()), top)?, Bool) {
                    out.push(item.clone());
                }
            }
            Value::list(out)
        }
        B::FindItem | B::Any | B::All => {
            let (list, test) = (arg!(0, List), arg!(1, Fn));
            let wanted = id != B::All;
            let mut found = None;
            for item in list.iter() {
                if typed!(vm.call(&test, Some(item.clone()), top)?, Bool) == wanted {
                    found = Some(item.clone());
                    break;
                }
            }
            match id {
                B::Any => Value::Bool(found.is_some()),
                B::All => Value::Bool(found.is_none()),
                _ => option(found),
            }
        }

        B::MapNew
        | B::MapGet
        | B::MapValues
        | B::SetNew
        | B::SetFrom
        | B::Union
        | B::Intersection
        | B::Difference
        | B::MapLen
        | B::MapIsEmpty
        | B::MapContains
        | B::MapKeys
        | B::Insert
        | B::Remove => maps::run(vm, id, base),

        B::IsSome => Value::Bool(!matches!(vm.take(base), Value::None)),
        B::IsNone => Value::Bool(matches!(vm.take(base), Value::None)),
        B::IsOk => Value::Bool(!matches!(vm.take(base), Value::Err(_))),
        B::IsErr => Value::Bool(matches!(vm.take(base), Value::Err(_))),
        B::Unwrap => match vm.take(base) {
            Value::None => return vm.panic("unwrapped a `None`"),
            Value::Err(e) => return vm.panic(format!("unwrapped an error: {}", e.message)),
            value => value,
        },
        B::UnwrapOr => {
            let other = vm.take(base + 1);
            match vm.take(base) {
                Value::None | Value::Err(_) => other,
                value => value,
            }
        }
        B::OkOr => match vm.take(base) {
            Value::None => {
                let message = arg!(1, Str);
                vm.failure(message.as_str(), 1)
            }
            value => value,
        },
        B::OptionMap => match vm.take(base) {
            Value::None => Value::None,
            value => {
                let by = arg!(1, Fn);
                vm.call(&by, Some(value), top)?
            }
        },
        B::ToOption => match vm.take(base) {
            Value::Err(_) => Value::None,
            value => value,
        },
        B::Context => match vm.take(base) {
            Value::Err(e) => Value::Err(Rc::new(Failure {
                message: format!("{}: {}", arg!(1, Str), e.message),
                ..*e
            })),
            value => value,
        },
        B::ErrorMessage => Value::str(arg!(0, Err).message.as_str()),
        B::ErrorCode => Value::Int(arg!(0, Err).code.into()),

        B::Kb | B::Mb | B::Gb => {
            let value = arg!(0, Int);
            let unit = match id {
                B::Kb => 1 << 10,
                B::Mb => 1 << 20,
                _ => 1 << 30,
            };
            match value.checked_mul(unit) {
                Some(value) => Value::Int(value),
                None => return vm.panic("this size does not fit in an `int`"),
            }
        }
        B::AbsInt => match arg!(0, Int).checked_abs() {
            Some(value) => Value::Int(value),
            None => return vm.panic("this number does not fit in an `int`"),
        },
        B::MinInt => Value::Int(arg!(0, Int).min(arg!(1, Int))),
        B::MaxInt => Value::Int(arg!(0, Int).max(arg!(1, Int))),
        B::ToFloat => Value::Float(arg!(0, Int) as f64),
        B::ToInt => Value::Int(arg!(0, Float) as i64),
        B::Round => Value::Float(arg!(0, Float).round()),
        B::Floor => Value::Float(arg!(0, Float).floor()),
        B::AbsFloat => Value::Float(arg!(0, Float).abs()),
        _ => return system::run(vm, id, base),
    })
}

fn colour(text: &str, code: &str) -> Value {
    /// Escape codes only help a person who looks at a terminal.
    static SHOWN: LazyLock<bool> =
        LazyLock::new(|| facts::wants_colour() && io::stdout().is_terminal());
    if *SHOWN && !text.is_empty() {
        return Value::str(format!("\x1b[{code}m{text}\x1b[0m"));
    }
    Value::str(text)
}

fn option(value: Option<Value>) -> Value {
    value.unwrap_or(Value::None)
}

fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        // Unlike `<`, this puts "not a number" somewhere fixed.
        (Value::Float(a), Value::Float(b)) => a.total_cmp(b),
        _ => compare(a, b).unwrap_or(Ordering::Equal),
    }
}
