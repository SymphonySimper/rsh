//! The types of built-in functions and methods.

use crate::ids::Builtin as B;
use crate::types::{Type, Unifier};

pub struct Signature {
    pub params: Vec<Type>,
    pub ret: Type,
    pub id: B,
}

/// The struct that `ls` returns, always the program's first.
pub const ENTRY: Type = Type::Struct(0);
const ENTRY_FIELDS: [(&str, Type); 4] = [
    ("name", Type::Str),
    ("path", Type::Path),
    ("size", Type::Int),
    ("is_dir", Type::Bool),
];
const OUTPUT_FIELDS: [(&str, Type); 3] = [
    ("status", Type::ExitStatus),
    ("stdout", Type::Str),
    ("stderr", Type::Str),
];

/// What a command gives that has run, always the second.
pub const OUTPUT: Type = Type::Struct(1);

/// A name, the type, and the names and types of its fields.
type Struct = (&'static str, Type, &'static [(&'static str, Type)]);

/// The structs that every script has, in the order of their numbers.
pub const STRUCTS: [Struct; 2] = [
    ("Entry", ENTRY, &ENTRY_FIELDS),
    ("Output", OUTPUT, &OUTPUT_FIELDS),
];

/// The functions that every script has.
const PRELUDE: &[&str] = &["print", "eprint", "exit", "path"];

/// The module that only the interactive shell has.
pub const SHELL: &str = "shell";

/// The modules of `std`, and the functions in them.
pub const MODULES: &[(&str, &[&str])] = &[
    (
        "env",
        &[
            "args",
            "caller_dir",
            "config_dir",
            "current_dir",
            "home",
            "rsh_version",
            "set_current_dir",
            "set_var",
            "temp_dir",
            "var",
        ],
    ),
    (
        "fs",
        &[
            "append",
            "copy",
            "copy_dir_all",
            "create_dir_all",
            "glob",
            "ls",
            "read_to_string",
            "remove_dir_all",
            "remove_file",
            "rename",
            "symlink",
            "touch",
            "write",
        ],
    ),
    ("io", &["choose", "confirm", "input", "read_line"]),
    (
        "os",
        &["distro", "hostname", "name", "open", "user", "version"],
    ),
    ("program", &["has"]),
    (
        SHELL,
        &["status", "path", "branch", "set_prompt", "disable"],
    ),
    (
        "style",
        &[
            "red", "green", "yellow", "blue", "purple", "cyan", "grey", "bold",
        ],
    ),
    ("task", &["spawn"]),
    ("time", &["sleep"]),
];

/// The commands of the shell that are short for a function. Scripts call the
/// function.
pub const COMMANDS: &[(&str, &str)] = &[
    ("cat", "fs::read_to_string"),
    ("cd", "env::set_current_dir"),
    ("cp", "fs::copy"),
    ("echo", "print"),
    ("ls", "fs::ls"),
    ("mkdir", "fs::create_dir_all"),
    ("mv", "fs::rename"),
    ("open", "os::open"),
    ("pwd", "env::current_dir"),
    ("rm", "fs::remove_file"),
    ("touch", "fs::touch"),
];

/// What is in a module, or what needs no module if there is no name.
pub fn functions(module: &str) -> Option<&'static [&'static str]> {
    if module.is_empty() {
        return Some(PRELUDE);
    }
    let found = MODULES.iter().find(|(name, _)| *name == module);
    found.map(|(_, functions)| *functions)
}

pub fn is_function(module: &str, name: &str) -> bool {
    functions(module).is_some_and(|functions| functions.contains(&name))
}

/// The module that has a function.
pub fn module_with(function: &str) -> Option<&'static str> {
    let found = MODULES.iter().find(|(_, names)| names.contains(&function));
    found.map(|(module, _)| *module)
}

/// The methods of a type, for completion.
pub fn method_names(ty: &Type) -> &'static [&'static str] {
    match ty {
        Type::Str => &[
            "contains",
            "ends_with",
            "find",
            "is_empty",
            "len",
            "lines",
            "parse_float",
            "parse_int",
            "push_str",
            "repeat",
            "replace",
            "split",
            "starts_with",
            "strip_prefix",
            "strip_suffix",
            "to_lowercase",
            "to_uppercase",
            "trim",
            "trim_end",
            "trim_start",
        ],
        Type::Path => &[
            "absolute",
            "canonicalize",
            "check_portable",
            "components",
            "exists",
            "extension",
            "file_name",
            "file_stem",
            "is_absolute",
            "is_dir",
            "is_file",
            "is_symlink",
            "normalize",
            "parent",
            "read_link",
            "relative_to",
            "size",
            "starts_with",
            "to_str",
            "to_unix",
            "to_windows",
            "with_extension",
            "with_file_name",
        ],
        Type::List(_) => &[
            "all",
            "any",
            "contains",
            "extend",
            "filter",
            "find",
            "first",
            "get",
            "is_empty",
            "join",
            "last",
            "len",
            "map",
            "par_map",
            "pop",
            "push",
            "reversed",
            "sorted",
            "sorted_by",
        ],
        Type::Option(_) => &["is_none", "is_some", "map", "ok_or", "unwrap", "unwrap_or"],
        Type::Result(_) => &["context", "is_err", "is_ok", "ok", "unwrap", "unwrap_or"],
        Type::Task(_) => &["is_done", "wait"],
        Type::Command => &[
            "append",
            "current_dir",
            "env",
            "input",
            "output",
            "pipe",
            "status",
            "write",
        ],
        Type::ExitStatus => &["code", "exit_ok", "success"],
        ty if *ty == OUTPUT => &["exit_ok"],
        Type::Prompt => &["add", "new_line", "slow"],
        Type::Int => &["abs", "gb", "kb", "max", "mb", "min", "to_float"],
        Type::Float => &["abs", "floor", "round", "to_int"],
        _ => &[],
    }
}

pub fn function(module: &str, name: &str, types: &mut Unifier) -> Option<Signature> {
    use Type::{Bool, Int, Never, Path, Str, Unit};
    let done = || Type::result(Unit);
    let (params, ret, id) = match (module, name) {
        ("", "print") => (vec![types.fresh()], Unit, B::Print),
        ("", "eprint") => (vec![types.fresh()], Unit, B::PrintErr),
        ("", "exit") => (vec![Int], Never, B::Exit),
        ("", "path") => (vec![Str], Path, B::Path),
        ("env", "args") => (vec![], Type::list(Str), B::Args),
        ("env", "var") => (vec![Str], Type::result(Str), B::Var),
        ("env", "set_var") => (vec![Str, Str], Unit, B::SetVar),
        ("env", "caller_dir") => (vec![], Type::result(Path), B::CallerDir),
        ("env", "home") => (vec![], Path, B::Home),
        ("env", "temp_dir") => (vec![], Path, B::TempDir),
        ("env", "config_dir") => (vec![], Path, B::ConfigDir),
        ("env", "rsh_version") => (vec![], Str, B::RshVersion),
        ("fs", "read_to_string") => (vec![Str], Type::result(Str), B::ReadToString),
        ("fs", "write") => (vec![Str, Str], done(), B::Write),
        ("fs", "append") => (vec![Str, Str], done(), B::AppendFile),
        ("fs", "ls") => (vec![Str], Type::result(Type::list(ENTRY)), B::Ls),
        ("fs", "glob") => (vec![Str], Type::result(Type::list(Path)), B::Glob),
        ("fs", "create_dir_all") => (vec![Str], done(), B::CreateDirAll),
        ("fs", "touch") => (vec![Str], done(), B::Touch),
        ("fs", "remove_file") => (vec![Str], done(), B::RemoveFile),
        ("fs", "remove_dir_all") => (vec![Str], done(), B::RemoveDirAll),
        ("fs", "copy") => (vec![Str, Str], Type::result(Int), B::Copy),
        ("fs", "copy_dir_all") => (vec![Str, Str], done(), B::CopyDirAll),
        ("fs", "rename") => (vec![Str, Str], done(), B::Rename),
        ("fs", "symlink") => (vec![Str, Str], done(), B::Symlink),
        ("env", "current_dir") => (vec![], Type::result(Path), B::CurrentDir),
        ("env", "set_current_dir") => (vec![Str], done(), B::SetCurrentDir),
        ("io", "confirm") => (vec![Str], Type::result(Bool), B::Confirm),
        ("io", "input") => (vec![Str], Type::result(Str), B::Input),
        ("io", "choose") => {
            let item = types.fresh();
            let ret = Type::result(Type::option(item.clone()));
            (vec![Str, Type::list(item)], ret, B::Choose)
        }
        ("io", "read_line") => (vec![], Type::result(Type::option(Str)), B::ReadLine),
        ("os", "name") => (vec![], Str, B::OsName),
        ("os", "distro") => (vec![], Type::option(Str), B::OsDistro),
        ("os", "version") => (vec![], Type::option(Str), B::OsVersion),
        ("os", "hostname") => (vec![], Str, B::OsHostname),
        ("os", "user") => (vec![], Str, B::OsUser),
        ("os", "open") => (vec![Str], done(), B::Open),
        ("program", "has") => (vec![Str], Bool, B::Has),
        (SHELL, "status") => (vec![], Int, B::ShellStatus),
        (SHELL, "path") => (vec![], Str, B::ShellPath),
        (SHELL, "branch") => (vec![], Type::option(Str), B::ShellBranch),
        (SHELL, "disable") => (vec![Str], Unit, B::Disable),
        (SHELL, "set_prompt") => {
            let draw = Type::func(vec![Type::Prompt], Unit);
            (vec![draw], Unit, B::SetPrompt)
        }
        ("style", "red") => (vec![Str], Str, B::Red),
        ("style", "green") => (vec![Str], Str, B::Green),
        ("style", "yellow") => (vec![Str], Str, B::Yellow),
        ("style", "blue") => (vec![Str], Str, B::Blue),
        ("style", "purple") => (vec![Str], Str, B::Purple),
        ("style", "cyan") => (vec![Str], Str, B::Cyan),
        ("style", "grey") => (vec![Str], Str, B::Grey),
        ("style", "bold") => (vec![Str], Str, B::Bold),
        ("task", "spawn") => {
            let out = types.fresh();
            let work = Type::func(vec![], out.clone());
            (vec![work], Type::task(out), B::Spawn)
        }
        ("time", "sleep") => (vec![Type::Float], Unit, B::Sleep),
        _ => return None,
    };
    Some(Signature { params, ret, id })
}

/// Looks up a method. `recv` is resolved and is the first parameter.
pub fn method(recv: &Type, name: &str, types: &mut Unifier) -> Option<Signature> {
    use Type::{Bool, Float, Int, Path, Str};
    let (params, ret, id) = match recv {
        Str => match name {
            "len" => (vec![], Int, B::StrLen),
            "is_empty" => (vec![], Bool, B::StrIsEmpty),
            "trim" => (vec![], Str, B::Trim),
            "trim_start" => (vec![], Str, B::TrimStart),
            "trim_end" => (vec![], Str, B::TrimEnd),
            "to_uppercase" => (vec![], Str, B::Upper),
            "to_lowercase" => (vec![], Str, B::Lower),
            "replace" => (vec![Str, Str], Str, B::Replace),
            "contains" => (vec![Str], Bool, B::StrContains),
            "starts_with" => (vec![Str], Bool, B::StartsWith),
            "ends_with" => (vec![Str], Bool, B::EndsWith),
            "split" => (vec![Str], Type::list(Str), B::Split),
            "lines" => (vec![], Type::list(Str), B::Lines),
            "find" => (vec![Str], Type::option(Int), B::StrFind),
            "strip_prefix" => (vec![Str], Type::option(Str), B::StripPrefix),
            "strip_suffix" => (vec![Str], Type::option(Str), B::StripSuffix),
            "repeat" => (vec![Int], Str, B::Repeat),
            "parse_int" => (vec![], Type::result(Int), B::ParseInt),
            "parse_float" => (vec![], Type::result(Float), B::ParseFloat),
            _ => return None,
        },
        Path => match name {
            "parent" => (vec![], Type::option(Path), B::PathParent),
            "file_name" => (vec![], Type::option(Str), B::PathFileName),
            "file_stem" => (vec![], Type::option(Str), B::PathFileStem),
            "extension" => (vec![], Type::option(Str), B::PathExtension),
            "with_file_name" => (vec![Str], Path, B::PathWithFileName),
            "with_extension" => (vec![Str], Path, B::PathWithExtension),
            "components" => (vec![], Type::list(Str), B::PathComponents),
            "is_absolute" => (vec![], Bool, B::PathIsAbsolute),
            "starts_with" => (vec![Str], Bool, B::PathStartsWith),
            "relative_to" => (vec![Str], Type::result(Path), B::PathRelativeTo),
            "normalize" => (vec![], Path, B::PathNormalize),
            "exists" => (vec![], Bool, B::Exists),
            "is_file" => (vec![], Bool, B::PathIsFile),
            "is_dir" => (vec![], Bool, B::IsDir),
            "is_symlink" => (vec![], Bool, B::PathIsSymlink),
            "absolute" => (vec![], Type::result(Path), B::PathAbsolute),
            "canonicalize" => (vec![], Type::result(Path), B::PathCanonicalize),
            "read_link" => (vec![], Type::result(Path), B::PathReadLink),
            "size" => (vec![], Type::result(Int), B::PathSize),
            "check_portable" => (vec![], Type::result(Type::Unit), B::PathCheckPortable),
            "to_unix" => (vec![], Str, B::PathToUnix),
            "to_windows" => (vec![], Str, B::PathToWindows),
            "to_str" => (vec![], Str, B::PathToStr),
            _ => return None,
        },
        Type::List(item) => {
            let inner = item;
            let item = || Type::clone(inner);
            let test = || Type::func(vec![item()], Bool);
            match name {
                "len" => (vec![], Int, B::ListLen),
                "is_empty" => (vec![], Bool, B::ListIsEmpty),
                "get" => (vec![Int], Type::option(item()), B::Get),
                "first" => (vec![], Type::option(item()), B::First),
                "last" => (vec![], Type::option(item()), B::Last),
                "contains" => (vec![item()], Bool, B::ListContains),
                "join" if types.resolve(inner) == Path || types.unify(inner, &Str) => {
                    (vec![Str], Str, B::Join)
                }
                "reversed" => (vec![], recv.clone(), B::Reversed),
                "sorted" => (vec![], recv.clone(), B::Sorted),
                "sorted_by" => {
                    let key = types.fresh();
                    let by = Type::func(vec![item()], key);
                    (vec![by], recv.clone(), B::SortedBy)
                }
                "map" | "par_map" => {
                    let out = types.fresh();
                    let by = Type::func(vec![item()], out.clone());
                    let id = if name == "map" { B::Map } else { B::ParMap };
                    (vec![by], Type::list(out), id)
                }
                "filter" => (vec![test()], recv.clone(), B::Filter),
                "find" => (vec![test()], Type::option(item()), B::FindItem),
                "any" => (vec![test()], Bool, B::Any),
                "all" => (vec![test()], Bool, B::All),
                _ => return None,
            }
        }
        Type::Option(item) => {
            let item = || Type::clone(item);
            match name {
                "is_some" => (vec![], Bool, B::IsSome),
                "is_none" => (vec![], Bool, B::IsNone),
                "unwrap" => (vec![], item(), B::Unwrap),
                "unwrap_or" => (vec![item()], item(), B::UnwrapOr),
                "ok_or" => (vec![Str], Type::result(item()), B::OkOr),
                "map" => {
                    let out = types.fresh();
                    let by = Type::func(vec![item()], out.clone());
                    (vec![by], Type::option(out), B::OptionMap)
                }
                _ => return None,
            }
        }
        Type::Result(item) => {
            let item = || Type::clone(item);
            match name {
                "is_ok" => (vec![], Bool, B::IsOk),
                "is_err" => (vec![], Bool, B::IsErr),
                "unwrap" => (vec![], item(), B::Unwrap),
                "unwrap_or" => (vec![item()], item(), B::UnwrapOr),
                "ok" => (vec![], Type::option(item()), B::ToOption),
                "context" => (vec![Str], recv.clone(), B::Context),
                _ => return None,
            }
        }
        Type::Command => match name {
            "status" => (vec![], Type::result(Type::ExitStatus), B::CommandStatus),
            "output" => (vec![], Type::result(OUTPUT), B::CommandOutput),
            "env" => (vec![Str, Str], Type::Command, B::CommandEnv),
            "current_dir" => (vec![Str], Type::Command, B::CommandDir),
            "pipe" => (vec![Type::Command], Type::Command, B::CommandPipe),
            "input" => (vec![Str], Type::Command, B::CommandInput),
            "write" => (vec![Str], Type::Command, B::CommandWrite),
            "append" => (vec![Str], Type::Command, B::CommandAppend),
            _ => return None,
        },
        Type::ExitStatus => match name {
            "success" => (vec![], Bool, B::ExitSuccess),
            "code" => (vec![], Type::option(Int), B::ExitCode),
            "exit_ok" => (vec![], Type::result(Type::Unit), B::ExitOk),
            _ => return None,
        },
        ty if *ty == OUTPUT => match name {
            "exit_ok" => (vec![], Type::result(OUTPUT), B::OutputOk),
            _ => return None,
        },
        Type::Prompt => match name {
            "add" => (vec![Str], Type::Unit, B::PromptAdd),
            "slow" => (vec![Type::func(vec![], Str)], Type::Unit, B::PromptSlow),
            "new_line" => (vec![], Type::Unit, B::PromptNewLine),
            _ => return None,
        },
        Type::Task(item) => match name {
            "wait" => (vec![], Type::clone(item), B::TaskWait),
            "is_done" => (vec![], Bool, B::TaskIsDone),
            _ => return None,
        },
        Int => match name {
            "kb" => (vec![], Int, B::Kb),
            "mb" => (vec![], Int, B::Mb),
            "gb" => (vec![], Int, B::Gb),
            "abs" => (vec![], Int, B::AbsInt),
            "min" => (vec![Int], Int, B::MinInt),
            "max" => (vec![Int], Int, B::MaxInt),
            "to_float" => (vec![], Float, B::ToFloat),
            _ => return None,
        },
        Float => match name {
            "to_int" => (vec![], Int, B::ToInt),
            "round" => (vec![], Float, B::Round),
            "floor" => (vec![], Float, B::Floor),
            "abs" => (vec![], Float, B::AbsFloat),
            _ => return None,
        },
        _ => return None,
    };
    Some(Signature { params, ret, id })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One way to do each thing.
    #[test]
    fn no_function_has_two_names() {
        let mut types = Unifier::default();
        let mut seen: Vec<(B, String)> = Vec::new();
        for module in MODULES.iter().map(|(module, _)| *module).chain([""]) {
            for name in functions(module).expect("a module") {
                let id = function(module, name, &mut types).expect("a function").id;
                let full = format!("{module}::{name}");
                let same = seen.iter().find(|(other, _)| *other == id);
                assert!(same.is_none(), "{full} is the same as {same:?}");
                seen.push((id, full));
            }
        }
    }

    #[test]
    fn commands_have_a_function() {
        for (command, full) in COMMANDS {
            let (module, name) = full.split_once("::").unwrap_or(("", full));
            assert!(is_function(module, name), "{command}: {full}");
        }
    }

    #[test]
    fn listed_names_exist() {
        let mut types = Unifier::default();
        let modules = MODULES.iter().map(|(module, _)| *module).chain([""]);
        for module in modules {
            for name in functions(module).expect("a module") {
                assert!(
                    function(module, name, &mut types).is_some(),
                    "{module}::{name}"
                );
            }
        }
        let kinds = [
            Type::Str,
            Type::Path,
            Type::list(Type::Str),
            Type::option(Type::Str),
            Type::result(Type::Str),
            Type::task(Type::Str),
            Type::Prompt,
            Type::Int,
            Type::Float,
        ];
        for ty in kinds {
            for name in method_names(&ty) {
                // These change the value, so the compiler handles them itself.
                let special = matches!(*name, "push" | "pop" | "extend" | "push_str");
                assert!(special || method(&ty, name, &mut types).is_some(), "{name}");
            }
        }
    }
}
