//! Built-in functions and methods.

use std::cmp::Ordering;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::rc::Rc;

use crate::bytecode::Builtin as B;
use crate::commands::{find_program, reason};
use crate::glob;
use crate::value::{Data, Failure, Value};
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
    macro_rules! done {
        ($result:expr, $($message:tt)*) => {
            match $result {
                Ok(()) => Value::Unit,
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
            vm.take(base).show(&vm.program.shapes, &mut text);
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

        B::Cwd => match std::env::current_dir() {
            Ok(dir) => path_value(vm, &dir),
            Err(e) => vm.failure(
                format!("cannot find the current directory: {}", reason(&e)),
                1,
            ),
        },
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
        B::Mkdir => {
            let path = arg!(0, Str);
            done!(fs::create_dir_all(path.as_str()), "cannot create `{path}`")
        }
        B::Rm => {
            let path = arg!(0, Str);
            let is_dir = fs::symlink_metadata(path.as_str()).is_ok_and(|m| m.is_dir());
            if is_dir {
                done!(fs::remove_dir(path.as_str()), "cannot remove `{path}`")
            } else {
                done!(fs::remove_file(path.as_str()), "cannot remove `{path}`")
            }
        }
        B::RmAll => {
            let path = arg!(0, Str);
            let is_dir = fs::symlink_metadata(path.as_str()).is_ok_and(|m| m.is_dir());
            if is_dir {
                done!(fs::remove_dir_all(path.as_str()), "cannot remove `{path}`")
            } else {
                done!(fs::remove_file(path.as_str()), "cannot remove `{path}`")
            }
        }
        B::Cp => {
            let (from, to) = (arg!(0, Str), arg!(1, Str));
            let copied = copy(&from, &target(&from, &to));
            done!(copied, "cannot copy `{from}` to `{to}`")
        }
        B::Mv => {
            let (from, to) = (arg!(0, Str), arg!(1, Str));
            let target = target(&from, &to);
            let moved = match fs::rename(from.as_str(), &target) {
                // Another disk: copy the file over instead.
                Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                    copy(&from, &target).and_then(|()| fs::remove_file(from.as_str()))
                }
                moved => moved,
            };
            done!(moved, "cannot move `{from}` to `{to}`")
        }
        B::Glob => {
            let pattern = arg!(0, Str);
            match glob::find(&pattern) {
                Ok(paths) => Value::list(paths.into_iter().map(Value::str).collect()),
                Err(e) => vm.failure(format!("cannot search `{pattern}`: {}", reason(&e)), 1),
            }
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
                keyed.push((vm.call(&by, item.clone(), top)?, item.clone()));
            }
            keyed.sort_by(|a, b| order(&a.0, &b.0));
            Value::list(keyed.into_iter().map(|(_, item)| item).collect())
        }
        B::Map => {
            let (list, by) = (arg!(0, List), arg!(1, Fn));
            let mut out = Vec::with_capacity(list.len());
            for item in list.iter() {
                out.push(vm.call(&by, item.clone(), top)?);
            }
            Value::list(out)
        }
        B::Filter => {
            let (list, test) = (arg!(0, List), arg!(1, Fn));
            let mut out = Vec::new();
            for item in list.iter() {
                if typed!(vm.call(&test, item.clone(), top)?, Bool) {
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
                if typed!(vm.call(&test, item.clone(), top)?, Bool) == wanted {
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
                vm.call(&by, value, top)?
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
            entry.path().to_string_lossy().into_owned()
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

/// Copying or moving to a directory puts the file inside it.
fn target(from: &str, to: &str) -> std::path::PathBuf {
    let to = Path::new(to);
    match Path::new(from).file_name() {
        Some(name) if to.is_dir() => to.join(name),
        _ => to.to_owned(),
    }
}

fn copy(from: &str, to: &Path) -> io::Result<()> {
    // Copying a file onto itself would empty it.
    if let (Ok(a), Ok(b)) = (fs::canonicalize(from), fs::canonicalize(to))
        && a == b
    {
        return Err(io::Error::other("they are the same file"));
    }
    fs::copy(from, to).map(|_| ())
}
