//! The functions for what is outside of the script: its arguments and
//! variables, files, paths and other programs.

#![expect(
    clippy::disallowed_methods,
    reason = "a script or a command asked for these files"
)]

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

use super::option;
use crate::commands::{find_program, open_target, reason};
use crate::files::{self, Full};
use crate::ids::Builtin as B;
use crate::value::Value;
use crate::vm::{Halt, Vm, typed};
use crate::{ask, facts, glob, paths};

pub fn run(vm: &mut Vm, id: B, base: usize) -> Result<Value, Halt> {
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

    /// The value of something that says itself what went wrong.
    macro_rules! value {
        ($result:expr) => {
            match $result {
                Ok(value) => value,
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
        B::Args => Value::list(vm.args.iter().map(Value::str).collect()),
        B::Var => {
            let name = arg!(0, Str);
            let set = vm.env.vars().get(name.as_str()).cloned();
            match set.or_else(|| std::env::var(name.as_str()).ok()) {
                Some(value) => Value::str(value),
                None => vm.failure(format!("the variable `{name}` is not set"), 1),
            }
        }
        B::SetVar => {
            let (name, value) = (arg!(0, Str), arg!(1, Str));
            if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
                return vm.panic(format!("`{name}` cannot be set as an environment variable"));
            }
            vm.env.set(name.to_string(), value.to_string());
            Value::Unit
        }
        B::Confirm => {
            let question = arg!(0, Str);
            value!(ask::confirm(vm, &question)?.map(Value::Bool))
        }
        B::Input => {
            let question = arg!(0, Str);
            value!(ask::input(vm, &question)?.map(Value::str))
        }
        B::Choose => {
            let (question, items) = (arg!(0, Str), arg!(1, List));
            let shown = items.iter().map(|item| {
                let mut text = String::new();
                item.show(&vm.program.code.shapes, &mut text);
                text
            });
            let shown = shown.collect();
            let chosen = ask::choose(vm, &question, shown)?;
            value!(chosen.map(|at| option(at.map(|at| items[at].clone()))))
        }
        B::ReadLine => value!(ask::read_line(vm)?.map(|line| option(line.map(Value::str)))),
        B::Open => value!(open_target(&arg!(0, Str)).map(unit)),
        B::Has => {
            let path = vm.env.vars().get("PATH").map(String::as_str);
            Value::Bool(find_program(typed!(vm.reg(base), Str), path).is_some())
        }

        B::CallerDir if vm.caller_dir.is_some() => {
            path_value(vm, vm.caller_dir.as_deref().unwrap_or(Path::new("")))
        }
        B::CurrentDir | B::CallerDir => {
            found!(std::env::current_dir(), "cannot find the current directory")
        }
        B::SetCurrentDir if vm.in_task => {
            vm.failure("a task cannot change the directory, as all share it", 1)
        }
        B::SetCurrentDir => {
            let path = arg!(0, Str);
            vm.caller_dir = vm.caller_dir.take().or(std::env::current_dir().ok());
            done!(
                std::env::set_current_dir(path.as_str()),
                "cannot go to `{path}`"
            )
        }
        B::ReadToString => {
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
            match files::list(&path) {
                Ok(entries) => Value::list(entries),
                Err(e) => vm.failure(format!("cannot list `{path}`: {}", reason(&e)), 1),
            }
        }
        B::Exists => Value::Bool(Path::new(arg!(0, Str).as_str()).exists()),
        B::IsDir => Value::Bool(Path::new(arg!(0, Str).as_str()).is_dir()),
        B::CreateDirAll => value!(files::create_dir(&arg!(0, Str)).map(unit)),
        B::Touch => value!(files::touch(&arg!(0, Str)).map(unit)),
        B::RemoveFile => {
            let full = Full::Refuse("fs::remove_dir_all");
            value!(files::remove(&arg!(0, Str), full).map(unit))
        }
        B::RemoveDirAll => value!(files::remove_dir_all(&arg!(0, Str)).map(unit)),
        B::Copy => {
            let (from, to) = (arg!(0, Str), arg!(1, Str));
            let copied = files::copy_file(&from, to.as_str().as_ref(), "fs::copy_dir_all");
            value!(copied.map(|size| Value::Int(size as i64)))
        }
        B::CopyDirAll => {
            let (from, to) = (arg!(0, Str), arg!(1, Str));
            value!(files::copy_dir_all(&from, to.as_str().as_ref()).map(unit))
        }
        B::Rename => {
            let (from, to) = (arg!(0, Str), arg!(1, Str));
            value!(files::rename(&from, to.as_str().as_ref()).map(unit))
        }
        B::Glob => {
            let pattern = arg!(0, Str);
            match glob::find(&pattern) {
                Ok(found) => {
                    let native = found.into_iter().map(paths::native);
                    Value::list(native.map(Value::str).collect())
                }
                Err(e) => vm.failure(format!("cannot search `{pattern}`: {}", reason(&e)), 1),
            }
        }

        B::Path => made!(paths::new(&arg!(0, Str))),
        B::Home => match std::env::home_dir().filter(|home| !home.as_os_str().is_empty()) {
            Some(home) => path_value(vm, &paths::tidy(&home)),
            None => return vm.panic("this user has no home directory"),
        },
        B::ConfigDir => match facts::config_dir() {
            Some(dir) => path_value(vm, &paths::tidy(&dir)),
            None => return vm.panic("this user has no home directory"),
        },
        B::RshVersion => Value::str(env!("CARGO_PKG_VERSION")),
        B::OsName => Value::str(facts::os()),
        B::OsDistro => option(facts::distro().map(Value::str)),
        B::OsVersion => option(facts::version().map(Value::str)),
        B::OsHostname => match facts::hostname() {
            Some(name) => Value::str(name),
            None => return vm.panic("cannot find the name of this computer"),
        },
        B::OsUser => match facts::user() {
            Some(name) => Value::str(name),
            None => return vm.panic("cannot find the name of this user"),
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
        B::PathFileName | B::PathFileStem | B::PathExtension => {
            let path = arg!(0, Str);
            let path = Path::new(path.as_str());
            let part = match id {
                B::PathFileName => path.file_name(),
                B::PathFileStem => path.file_stem(),
                _ => path.extension(),
            };
            option(part.and_then(|part| part.to_str()).map(Value::str))
        }
        B::PathWithFileName => made!(paths::with_file_name(&arg!(0, Str), &arg!(1, Str))),
        B::PathWithExtension => made!(paths::with_extension(&arg!(0, Str), &arg!(1, Str))),
        B::PathComponents => {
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
        B::PathCanonicalize => {
            let path = arg!(0, Str);
            found!(paths::canonicalize(&path), "cannot find `{path}`")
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
        B::PathToUnix => Value::str(paths::to_unix(&arg!(0, Str))),
        B::PathToWindows => Value::str(arg!(0, Str).replace('/', "\\")),
        B::PathToStr => vm.take(base),
        _ => unreachable!("`builtins::run` has all others"),
    })
}

fn unit(_: ()) -> Value {
    Value::Unit
}

fn path_value(vm: &Vm, path: &Path) -> Value {
    match path.to_str() {
        Some(path) => Value::str(path),
        None => vm.failure("the path is not valid text", 1),
    }
}
