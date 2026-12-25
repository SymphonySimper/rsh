//! The types of built-in functions and methods.

mod methods;

use crate::ids::Builtin as B;
use crate::types::{Type, Unifier};

pub use methods::{CHANGING, changing, method, method_names};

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
const OUTPUT_FIELDS: [(&str, Type); 4] = [
    ("status", Type::ExitStatus),
    ("stdout", Type::Str),
    ("stderr", Type::Str),
    ("elapsed", Type::Duration),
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
        &[
            "status",
            "duration",
            "path",
            "branch",
            "set_prompt",
            "set_footer",
            "disable",
        ],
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

/// Types that have functions too. They need no `use`, as no type does.
pub const TYPES: &[(&str, &[&str])] = &[
    ("HashMap", &["from", "new"]),
    ("HashSet", &["from", "new"]),
    ("Instant", &["now"]),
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

/// What is in a module or a type, or what needs neither if there is no name.
pub fn functions(module: &str) -> Option<&'static [&'static str]> {
    if module.is_empty() {
        return Some(PRELUDE);
    }
    let mut all = MODULES.iter().chain(TYPES);
    let found = all.find(|(name, _)| *name == module);
    found.map(|(_, functions)| *functions)
}

pub fn is_function(module: &str, name: &str) -> bool {
    functions(module).is_some_and(|functions| functions.contains(&name))
}

pub fn is_type(name: &str) -> bool {
    TYPES.iter().any(|(ty, _)| *ty == name)
}

/// The module that has a function.
pub fn module_with(function: &str) -> Option<&'static str> {
    let found = MODULES.iter().find(|(_, names)| names.contains(&function));
    found.map(|(module, _)| *module)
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
        (SHELL, "duration") => (vec![], Type::Duration, B::ShellDuration),
        (SHELL, "path") => (vec![], Str, B::ShellPath),
        (SHELL, "branch") => (vec![], Type::option(Str), B::ShellBranch),
        (SHELL, "disable") => (vec![Str], Unit, B::Disable),
        (SHELL, "set_prompt" | "set_footer") => {
            let draw = Type::func(vec![Type::Prompt], Unit);
            let is_footer = name == "set_footer";
            let id = if is_footer {
                B::SetFooter
            } else {
                B::SetPrompt
            };
            (vec![draw], Unit, id)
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
        ("HashMap", "new") => (vec![], Type::map(types.fresh(), types.fresh()), B::MapNew),
        ("HashMap", "from") => {
            // The compiler takes the pairs apart, as they have no type.
            let pairs = Type::list(Type::Unknown);
            let ret = Type::map(types.fresh(), types.fresh());
            (vec![pairs], ret, B::MapFrom)
        }
        ("HashSet", "new") => (vec![], Type::set(types.fresh()), B::SetNew),
        ("HashSet", "from") => {
            let item = types.fresh();
            (vec![Type::list(item.clone())], Type::set(item), B::SetFrom)
        }
        ("Instant", "now") => (vec![], Type::Instant, B::Now),
        ("time", "sleep") => (vec![Type::Float], Unit, B::Sleep),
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
        for module in MODULES
            .iter()
            .chain(TYPES)
            .map(|(module, _)| *module)
            .chain([""])
        {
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
        let modules = MODULES
            .iter()
            .chain(TYPES)
            .map(|(module, _)| *module)
            .chain([""]);
        for module in modules {
            for name in functions(module).expect("a module") {
                assert!(
                    function(module, name, &mut types).is_some(),
                    "{module}::{name}"
                );
            }
        }
    }
}
