//! The methods of each type.

use super::{OUTPUT, Signature};
use crate::ids::Builtin as B;
use crate::types::{Type, Unifier};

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
        Type::Map(_) => &[
            "contains_key",
            "get",
            "insert",
            "is_empty",
            "keys",
            "len",
            "remove",
            "values",
        ],
        Type::Set(_) => &[
            "contains",
            "difference",
            "insert",
            "intersection",
            "is_empty",
            "len",
            "remove",
            "to_list",
            "union",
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
        Type::Duration => &["as_millis", "as_secs_f64"],
        Type::Instant => &["elapsed"],
        ty if *ty == OUTPUT => &["exit_ok"],
        Type::Prompt => &["add", "align_right", "clock", "new_line", "slow"],
        Type::Int => &["abs", "gb", "kb", "max", "mb", "min", "to_float"],
        Type::Float => &["abs", "floor", "round", "to_int"],
        _ => &[],
    }
}

/// The methods that change a variable.
pub const CHANGING: [&str; 6] = ["extend", "insert", "pop", "push", "push_str", "remove"];

/// What a method that changes a variable takes and gives.
pub fn changing(recv: &Type, name: &str) -> Option<(Vec<Type>, Type)> {
    Some(match (recv, name) {
        (Type::List(item), "push") => (vec![Type::clone(item)], Type::Unit),
        (Type::List(_), "extend") => (vec![recv.clone()], Type::Unit),
        (Type::List(item), "pop") => (vec![], Type::option(Type::clone(item))),
        (Type::Str, "push_str") => (vec![Type::Str], Type::Unit),
        (Type::Map(of), "insert") => (vec![of.0.clone(), of.1.clone()], Type::option(of.1.clone())),
        (Type::Map(of), "remove") => (vec![of.0.clone()], Type::option(of.1.clone())),
        (Type::Set(key), "insert" | "remove") => (vec![Type::clone(key)], Type::Bool),
        _ => return None,
    })
}

/// Looks up a method that only reads. `recv` is resolved and is the first parameter.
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
        Type::Map(of) => {
            let (key, value) = (|| of.0.clone(), || of.1.clone());
            match name {
                "len" => (vec![], Int, B::MapLen),
                "is_empty" => (vec![], Bool, B::MapIsEmpty),
                "get" => (vec![key()], Type::option(value()), B::MapGet),
                "contains_key" => (vec![key()], Bool, B::MapContains),
                "keys" => (vec![], Type::list(key()), B::MapKeys),
                "values" => (vec![], Type::list(value()), B::MapValues),
                _ => return None,
            }
        }
        Type::Set(key) => {
            let key = || Type::clone(key);
            match name {
                "len" => (vec![], Int, B::MapLen),
                "is_empty" => (vec![], Bool, B::MapIsEmpty),
                "contains" => (vec![key()], Bool, B::MapContains),
                "to_list" => (vec![], Type::list(key()), B::MapKeys),
                "union" => (vec![recv.clone()], recv.clone(), B::Union),
                "intersection" => (vec![recv.clone()], recv.clone(), B::Intersection),
                "difference" => (vec![recv.clone()], recv.clone(), B::Difference),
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
        Type::Duration => match name {
            "as_secs_f64" => (vec![], Float, B::AsSecs),
            "as_millis" => (vec![], Int, B::AsMillis),
            _ => return None,
        },
        Type::Instant => match name {
            "elapsed" => (vec![], Type::Duration, B::Elapsed),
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
            "align_right" => (vec![], Type::Unit, B::PromptAlignRight),
            "clock" => (vec![], Type::Unit, B::PromptClock),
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

    #[test]
    fn listed_names_exist() {
        let mut types = Unifier::default();
        let kinds = [
            Type::Str,
            Type::Path,
            Type::list(Type::Str),
            Type::map(Type::Str, Type::Int),
            Type::set(Type::Str),
            Type::option(Type::Str),
            Type::result(Type::Str),
            Type::task(Type::Str),
            Type::Prompt,
            Type::Duration,
            Type::Instant,
            Type::Int,
            Type::Float,
        ];
        for ty in kinds {
            for name in method_names(&ty) {
                let changes = changing(&ty, name).is_some();
                assert_eq!(changes, CHANGING.contains(name), "{name}");
                assert!(changes || method(&ty, name, &mut types).is_some(), "{name}");
            }
        }
    }
}
