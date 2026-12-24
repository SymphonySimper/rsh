//! Built-in functions and methods.

use std::cmp::Ordering;
use std::fs;
use std::io::{self, ErrorKind, IsTerminal, Write};
use std::path::Path;
use std::rc::Rc;
use std::sync::{LazyLock, atomic};
use std::time::{Duration, Instant};

use crate::bytecode::Builtin as B;
use crate::commands::{find_program, reason};
use crate::files::{self, Full};
use crate::prompt::{self, Painter, Part};
use crate::value::{Data, Failure, Value};
use crate::vm::{Halt, Vm, compare, typed};
use crate::{glob, paths, tasks};

/// Runs a built-in with its arguments in the registers from `base`.
pub fn run(vm: &mut Vm, id: B, base: usize) -> Result<Value, Halt> {
    // The most arguments any built-in takes, counting the receiver.
    let top = base + 3;
    macro_rules! arg {
        ($i:literal, $kind:ident) => {
            typed!(vm.take(base + $i), $kind)
        };
    }
    macro_rules! done {
        ($result:expr, $($message:tt)*) => {
            match $result {
                Ok(()) => Value::Unit,
                Err(e) => vm.failure(format!("{}: {}", format!($($message)*), reason(&e)), 1),
            }
        };
    }

    /// Something done to files, which says itself what went wrong.
    macro_rules! changed {
        ($result:expr) => {
            match $result {
                Ok(()) => Value::Unit,
                Err((message, code)) => vm.failure(message, code),
            }
        };
    }

    /// A path made from arguments that may not fit together.
    macro_rules! made {
        ($result:expr) => {
            match $result {
                Ok(path) => path_value(vm, &path),
                Err(message) => return vm.panic(message),
            }
        };
    }
    macro_rules! found {
        ($result:expr, $($message:tt)*) => {
            match $result {
                Ok(path) => path_value(vm, &path),
                Err(e) => vm.failure(format!("{}: {}", format!($($message)*), reason(&e)), 1),
            }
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
        B::Args => Value::list(vm.args.iter().map(Value::str).collect()),
        B::Env => {
            let name = arg!(0, Str);
            let set = vm.env.get(name.as_str()).cloned();
            option(
                set.or_else(|| std::env::var(name.as_str()).ok())
                    .map(Value::str),
            )
        }
        B::SetEnv => {
            let (name, value) = (arg!(0, Str), arg!(1, Str));
            if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                return vm.panic(format!("`{name}` cannot be set as an environment variable"));
            }
            vm.env.insert(name.to_string(), value.to_string());
            Value::Unit
        }
        B::Input if vm.in_task => return vm.panic("a task cannot read input"),
        B::Input => {
            vm.flush()?;
            let mut line = String::new();
            match io::stdin().read_line(&mut line) {
                Ok(0) => Value::None,
                Ok(_) => {
                    line.truncate(line.trim_end_matches(['\n', '\r']).len());
                    Value::str(line)
                }
                Err(e) => return vm.panic(format!("cannot read input: {}", reason(&e))),
            }
        }
        B::Exit => return Err(Halt::Exit(arg!(0, Int) as i32)),
        B::Has => {
            let path = vm.env.get("PATH").map(String::as_str);
            Value::Bool(find_program(typed!(vm.reg(base), Str), path).is_some())
        }

        B::Red => colour(&arg!(0, Str), "31"),
        B::Green => colour(&arg!(0, Str), "32"),
        B::Yellow => colour(&arg!(0, Str), "33"),
        B::Blue => colour(&arg!(0, Str), "34"),
        B::Purple => colour(&arg!(0, Str), "35"),
        B::Cyan => colour(&arg!(0, Str), "36"),
        B::Grey => colour(&arg!(0, Str), "90"),
        B::Bold => colour(&arg!(0, Str), "1"),

        B::Cwd => match std::env::current_dir() {
            Ok(dir) => path_value(vm, &dir),
            Err(e) => vm.failure(
                format!("cannot find the current directory: {}", reason(&e)),
                1,
            ),
        },
        B::Cd if vm.in_task => vm.failure("a task cannot change the directory, as all share it", 1),
        B::Cd => {
            let path = arg!(0, Str);
            done!(
                std::env::set_current_dir(path.as_str()),
                "cannot go to `{path}`"
            )
        }
        B::Read => {
            let path = arg!(0, Str);
            match fs::read_to_string(path.as_str()) {
                Ok(text) => Value::str(text),
                Err(e) if e.kind() == ErrorKind::InvalidData => {
                    vm.failure(format!("cannot read `{path}`: it is not a text file"), 1)
                }
                Err(e) => vm.failure(format!("cannot read `{path}`: {}", reason(&e)), 1),
            }
        }
        B::Write => {
            let (path, text) = (arg!(0, Str), arg!(1, Str));
            done!(
                fs::write(path.as_str(), text.as_str()),
                "cannot write `{path}`"
            )
        }
        B::AppendFile => {
            let (path, text) = (arg!(0, Str), arg!(1, Str));
            let file = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path.as_str());
            done!(
                file.and_then(|mut f| f.write_all(text.as_bytes())),
                "cannot write `{path}`"
            )
        }
        B::Ls => {
            let path = arg!(0, Str);
            match list_dir(&path) {
                Ok(entries) => Value::list(entries),
                Err(e) => vm.failure(format!("cannot list `{path}`: {}", reason(&e)), 1),
            }
        }
        B::Exists => Value::Bool(Path::new(arg!(0, Str).as_str()).exists()),
        B::IsDir => Value::Bool(Path::new(arg!(0, Str).as_str()).is_dir()),
        B::Mkdir => changed!(files::create_dir(&arg!(0, Str))),
        B::Touch => changed!(files::touch(&arg!(0, Str))),
        B::Rm => changed!(files::remove(&arg!(0, Str), Full::Refuse("fs::rm_all"))),
        B::RmAll => changed!(files::remove(&arg!(0, Str), Full::Include)),
        B::Cp => {
            let full = Full::Refuse("fs::cp_all");
            changed!(files::copy(&arg!(0, Str), &arg!(1, Str), full))
        }
        B::CpAll => changed!(files::copy(&arg!(0, Str), &arg!(1, Str), Full::Include)),
        B::Mv => changed!(files::rename(&arg!(0, Str), &arg!(1, Str))),
        B::Glob => {
            let pattern = arg!(0, Str);
            match glob::find(&pattern) {
                Ok(paths) => {
                    let native = |path: String| match path {
                        path if cfg!(windows) => Value::str(path.replace('/', "\\")),
                        path => Value::str(path),
                    };
                    Value::list(paths.into_iter().map(native).collect())
                }
                Err(e) => vm.failure(format!("cannot search `{pattern}`: {}", reason(&e)), 1),
            }
        }

        B::Path => made!(paths::new(&arg!(0, Str))),
        B::Home => match std::env::home_dir().filter(|home| !home.as_os_str().is_empty()) {
            Some(home) => path_value(vm, &paths::tidy(&home)),
            None => return vm.panic("this user has no home directory"),
        },
        B::TempDir => path_value(vm, &paths::tidy(&std::env::temp_dir())),
        B::Symlink => {
            let (target, link) = (arg!(0, Str), arg!(1, Str));
            done!(
                paths::symlink(&target, &link),
                "cannot make a link at `{link}`"
            )
        }
        B::PathJoin => made!(paths::join(&arg!(0, Str), &arg!(1, Str))),
        B::PathParent => {
            let path = arg!(0, Str);
            paths::parent(&path).map_or(Value::None, |parent| path_value(vm, parent))
        }
        B::PathName | B::PathStem | B::PathExtension => {
            let path = arg!(0, Str);
            let path = Path::new(path.as_str());
            let part = match id {
                B::PathName => path.file_name(),
                B::PathStem => path.file_stem(),
                _ => path.extension(),
            };
            option(part.and_then(|part| part.to_str()).map(Value::str))
        }
        B::PathWithName => made!(paths::with_name(&arg!(0, Str), &arg!(1, Str))),
        B::PathWithExtension => made!(paths::with_extension(&arg!(0, Str), &arg!(1, Str))),
        B::PathParts => {
            let path = arg!(0, Str);
            let parts = Path::new(path.as_str()).components();
            let parts = parts.filter_map(|part| part.as_os_str().to_str());
            Value::list(parts.map(Value::str).collect())
        }
        B::PathIsAbsolute => Value::Bool(Path::new(arg!(0, Str).as_str()).is_absolute()),
        B::PathStartsWith => {
            let (path, start) = (arg!(0, Str), arg!(1, Str));
            Value::Bool(Path::new(path.as_str()).starts_with(start.as_str()))
        }
        B::PathRelativeTo => match paths::relative_to(&arg!(0, Str), &arg!(1, Str)) {
            Ok(path) => path_value(vm, &path),
            Err(message) => vm.failure(message, 1),
        },
        B::PathNormalize => {
            let path = arg!(0, Str);
            path_value(vm, &paths::normalize(Path::new(path.as_str())))
        }
        B::PathIsFile => Value::Bool(Path::new(arg!(0, Str).as_str()).is_file()),
        B::PathIsSymlink => Value::Bool(Path::new(arg!(0, Str).as_str()).is_symlink()),
        B::PathAbsolute => {
            let path = arg!(0, Str);
            found!(std::path::absolute(path.as_str()), "cannot find `{path}`")
        }
        B::PathResolve => {
            let path = arg!(0, Str);
            found!(paths::resolve(&path), "cannot find `{path}`")
        }
        B::PathReadLink => {
            let path = arg!(0, Str);
            found!(
                fs::read_link(path.as_str()),
                "cannot read the link `{path}`"
            )
        }
        B::PathSize => {
            let path = arg!(0, Str);
            match fs::metadata(path.as_str()) {
                Ok(info) => Value::Int(info.len() as i64),
                Err(e) => vm.failure(format!("cannot find `{path}`: {}", reason(&e)), 1),
            }
        }
        B::PathCheckPortable => match paths::check_portable(&arg!(0, Str)) {
            Ok(()) => Value::Unit,
            Err(message) => vm.failure(message, 1),
        },
        B::PathToUnix => {
            let path = arg!(0, Str);
            // Elsewhere a `\\` is part of a name.
            Value::str(if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path.to_string()
            })
        }
        B::PathToWindows => Value::str(arg!(0, Str).replace('/', "\\")),
        B::PathToStr => vm.take(base),

        B::Spawn => {
            let work = vm.take(base);
            tasks::spawn(vm, &work)?
        }
        B::ShellStatus => Value::Int(vm.shell.map_or(0, |shell| shell.status).into()),
        B::ShellPath => Value::str(vm.shell.map(|shell| (shell.path)()).unwrap_or_default()),
        B::ShellBranch => option(vm.shell.and_then(|shell| (shell.branch)()).map(Value::str)),
        B::SetPrompt => {
            let work = vm.take(base);
            vm.painter = Some(Painter::new(vm, &work));
            Value::Unit
        }
        B::PromptAdd => {
            let text = arg!(1, Str).to_string();
            prompt::add(vm, Part::Text(text))?
        }
        B::PromptNewLine => prompt::add(vm, Part::NewLine)?,
        B::PromptSlow => {
            let work = vm.take(base + 1);
            prompt::add_slow(vm, &work)?
        }
        B::ParMap => {
            let (list, by) = (arg!(0, List), vm.take(base + 1));
            Value::list(tasks::par_map(vm, &list, &by)?)
        }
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
    })
}

fn colour(text: &str, code: &str) -> Value {
    /// Escape codes only help a person who looks at a terminal.
    static SHOWN: LazyLock<bool> = LazyLock::new(|| {
        std::env::var_os("NO_COLOR").is_none_or(|set| set.is_empty()) && io::stdout().is_terminal()
    });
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

fn path_value(vm: &Vm, path: &Path) -> Value {
    match path.to_str() {
        Some(path) => Value::str(path),
        None => vm.failure("the path is not valid text", 1),
    }
}

/// Lists a directory by name. Its fields match `signatures::ENTRY_FIELDS`.
fn list_dir(path: &str) -> io::Result<Vec<Value>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Follow links, but still list the broken ones.
        let info = fs::metadata(entry.path()).or_else(|_| entry.metadata())?;
        let full = if path == "." {
            name.clone()
        } else {
            // With one kind of separator on Windows, whatever was asked for.
            paths::tidy(&entry.path()).to_string_lossy().into_owned()
        };
        entries.push((name, full, info));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let entries = entries.into_iter().map(|(name, path, info)| {
        let fields = vec![
            Value::str(name),
            Value::str(path),
            Value::Int(info.len() as i64),
            Value::Bool(info.is_dir()),
        ];
        Value::Data(Rc::new(Data { shape: 0, fields }))
    });
    Ok(entries.collect())
}
