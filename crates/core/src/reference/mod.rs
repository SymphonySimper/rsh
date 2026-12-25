//! What each built-in does, for the documentation, completion and `help`.
//!
//! The comments below are the documentation. The types beside them come from
//! the checker, and tests make sure that nothing is missing. The script
//! runner does not use this, so it is not part of that program.

mod functions;
mod methods;

use crate::signatures::{self, Signature};
use crate::types::{Type, Unifier};

pub struct Group {
    /// The type that has these methods, or the module that has these functions.
    /// Nothing for functions that need no module.
    pub owner: &'static str,
    pub title: &'static str,
    pub items: &'static [Item],
}

pub struct Item {
    pub name: &'static str,
    params: &'static [&'static str],
    doc: &'static [&'static str],
}

macro_rules! reference {
    ($($owner:literal $title:literal {
        $($(#[doc = $doc:literal])* $name:ident($($param:ident),*);)*
    })*) => {
        &[$(Group {
            owner: $owner,
            title: $title,
            items: &[$(Item {
                name: stringify!($name),
                params: &[$(stringify!($param)),*],
                doc: &[$($doc),*],
            }),*],
        }),*]
    };
}

use reference;

/// Everything built in: functions, then methods.
pub fn groups() -> impl Iterator<Item = &'static Group> {
    functions::GROUPS.iter().chain(methods::GROUPS)
}

impl Group {
    pub fn is_module(&self) -> bool {
        signatures::functions(self.owner).is_some() && !signatures::is_type(self.owner)
    }
}

/// The modules, and what they are for.
pub fn modules() -> impl Iterator<Item = (&'static str, &'static str)> {
    let groups = functions::GROUPS.iter();
    let modules = groups.filter(|group| !group.owner.is_empty());
    modules.map(|group| {
        let about = group.title.split_once(": ").map_or("", |(_, about)| about);
        (group.owner, about)
    })
}

/// What a module or a type has, and what it does.
pub fn members<'a>(owner: &'a str) -> impl Iterator<Item = (&'static str, &'static str)> + use<'a> {
    let items = groups().filter(move |group| group.owner == owner);
    let items = items.flat_map(|group| group.items);
    items.map(|item| (item.name, item.summary()))
}

/// What follows the name of a module or a type and `::`.
pub fn functions<'a>(
    owner: &'a str,
) -> impl Iterator<Item = (&'static str, &'static str)> + use<'a> {
    members(owner).filter(move |(name, _)| signatures::is_function(owner, name))
}

/// What follows a value of this type and a `.`.
pub fn methods(ty: &Type) -> impl Iterator<Item = (&'static str, &'static str)> + use<> {
    let owner = owner(ty);
    members(owner).filter(move |(name, _)| !signatures::is_function(owner, name))
}

/// The full name, as in `fs::read_to_string` and `str.trim`.
pub fn full_name(owner: &str, name: &str) -> String {
    match owner {
        "" => name.to_owned(),
        _ if signatures::is_function(owner, name) => format!("{owner}::{name}"),
        _ => format!("{owner}.{name}"),
    }
}

impl Item {
    /// Everything, as Markdown.
    pub fn text(&self) -> String {
        let lines = self.doc.iter().map(|l| l.strip_prefix(' ').unwrap_or(l));
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The first sentence.
    pub fn summary(&self) -> &'static str {
        let line = self.doc.first().map_or("", |line| line.trim());
        let end = line.find(". ").unwrap_or(line.len());
        line[..end].trim_end_matches('.')
    }

    /// Names and types, as in `fs::copy(from: str, to: str) -> Result<int>`.
    pub fn signature(&self, owner: &str) -> String {
        let mut types = Unifier::default();
        let Some(Signature { params, ret, .. }) = signature(owner, self.name, &mut types) else {
            return self.name.to_owned();
        };
        let mut names = Names {
            types,
            seen: Vec::new(),
        };
        // The receiver comes first, so that its own type is `T`.
        let mut out = full_name(owner, self.name);
        if !signatures::is_function(owner, self.name) {
            out = names.show(&receiver(owner, &mut Unifier::default())) + "." + self.name;
        }
        out.push('(');
        for (i, (name, ty)) in self.params.iter().zip(&params).enumerate() {
            let comma = if i > 0 { ", " } else { "" };
            out += &format!("{comma}{name}: {}", names.show(ty));
        }
        out.push(')');
        if ret != Type::Unit {
            out += &format!(" -> {}", names.show(&ret));
        }
        out
    }
}

/// Finds a function, or a method of a type.
pub fn find(owner: &str, name: &str) -> Option<&'static Item> {
    let groups = groups().filter(|group| group.owner == owner);
    groups
        .flat_map(|group| group.items)
        .find(|item| item.name == name)
}

/// The name that [`Group::owner`] has for a type.
pub fn owner(ty: &Type) -> &'static str {
    match ty {
        Type::Str => "str",
        Type::Path => "path",
        Type::List(_) => "List",
        Type::Map(_) => "HashMap",
        Type::Set(_) => "HashSet",
        Type::Option(_) => "Option",
        Type::Result(_) => "Result",
        Type::Task(_) => "Task",
        Type::Command => "Command",
        Type::ExitStatus => "ExitStatus",
        Type::Duration => "Duration",
        Type::Instant => "Instant",
        ty if *ty == signatures::OUTPUT => "Output",
        Type::Prompt => "Prompt",
        Type::Int => "int",
        Type::Float => "float",
        _ => "-",
    }
}

fn receiver(owner: &str, types: &mut Unifier) -> Type {
    match owner {
        "str" => Type::Str,
        "path" => Type::Path,
        "List" => Type::list(types.fresh()),
        "HashMap" => Type::map(types.fresh(), types.fresh()),
        "HashSet" => Type::set(types.fresh()),
        "Option" => Type::option(types.fresh()),
        "Result" => Type::result(types.fresh()),
        "Task" => Type::task(types.fresh()),
        "Command" => Type::Command,
        "ExitStatus" => Type::ExitStatus,
        "Duration" => Type::Duration,
        "Instant" => Type::Instant,
        "Output" => signatures::OUTPUT,
        "Prompt" => Type::Prompt,
        "int" => Type::Int,
        "float" => Type::Float,
        _ => Type::Unknown,
    }
}

fn signature(owner: &str, name: &str, types: &mut Unifier) -> Option<Signature> {
    if signatures::is_function(owner, name) {
        return signatures::function(owner, name, types);
    }
    let recv = receiver(owner, types);
    signatures::method(&recv, name, types).or_else(|| {
        // The compiler handles those that change a variable.
        let (params, ret) = signatures::changing(&recv, name)?;
        let id = crate::ids::Builtin::Print;
        Some(Signature { params, ret, id })
    })
}

/// Calls types that can be anything `T`, `U` and so on.
struct Names {
    types: Unifier,
    seen: Vec<u32>,
}

impl Names {
    fn show(&mut self, ty: &Type) -> String {
        let one = |name: &str, inner: String| format!("{name}<{inner}>");
        match self.types.resolve(ty) {
            Type::Unit => "()".to_owned(),
            Type::Bool => "bool".to_owned(),
            Type::Error => "Error".to_owned(),
            Type::List(t) => one("List", self.show(&t)),
            Type::Map(t) => one("HashMap", self.show(&t.0) + ", " + &self.show(&t.1)),
            Type::Set(t) => one("HashSet", self.show(&t)),
            Type::Option(t) => one("Option", self.show(&t)),
            Type::Result(t) => one("Result", self.show(&t)),
            Type::Task(t) => one("Task", self.show(&t)),
            Type::Struct(i) => signatures::STRUCTS[i as usize].0.to_owned(),
            Type::Fn(f) => {
                let params: Vec<String> = f.params.iter().map(|p| self.show(p)).collect();
                let ret = match &f.ret {
                    Type::Unit => String::new(),
                    ret => format!(" -> {}", self.show(ret)),
                };
                format!("fn({}){ret}", params.join(", "))
            }
            Type::Var(id) => {
                let known = self.seen.iter().position(|seen| *seen == id);
                let at = known.unwrap_or_else(|| {
                    self.seen.push(id);
                    self.seen.len() - 1
                });
                ["T", "U", "V"].get(at).unwrap_or(&"_").to_string()
            }
            // Only the pairs of `HashMap::from`.
            Type::Unknown => "(T, U)".to_owned(),
            Type::Never => "!".to_owned(),
            simple => owner(&simple).to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_everything() {
        let modules = signatures::MODULES.iter().map(|(name, _)| *name);
        let types = [
            "",
            "str",
            "path",
            "Command",
            "ExitStatus",
            "Duration",
            "Instant",
            "Output",
            "List",
            "HashMap",
            "HashSet",
            "Option",
            "Result",
            "Task",
            "Prompt",
            "int",
            "float",
        ];
        for owner in modules.chain(types) {
            let mut types = Unifier::default();
            let mut known = signatures::functions(owner).unwrap_or_default().to_vec();
            known.extend(signatures::method_names(&receiver(owner, &mut types)));
            let groups = groups().filter(|group| group.owner == owner);
            let items: Vec<&Item> = groups.flat_map(|group| group.items).collect();
            let mut found: Vec<&str> = items.iter().map(|item| item.name).collect();
            known.sort_unstable();
            found.sort_unstable();
            assert_eq!(found, known, "{owner}");
            for item in items {
                let real = signature(owner, item.name, &mut types).expect("a signature");
                assert_eq!(
                    item.params.len(),
                    real.params.len(),
                    "{owner}.{}",
                    item.name
                );
                assert!(!item.summary().is_empty(), "{owner}.{}", item.name);
            }
        }
    }

    #[test]
    fn shows_types() {
        let show = |owner, name| find(owner, name).expect("exists").signature(owner);
        assert_eq!(
            show("fs", "copy"),
            "fs::copy(from: str, to: str) -> Result<int>"
        );
        assert_eq!(
            show("task", "spawn"),
            "task::spawn(work: fn() -> T) -> Task<T>"
        );
        assert_eq!(
            show("List", "map"),
            "List<T>.map(change: fn(T) -> U) -> List<U>"
        );
        assert_eq!(show("List", "push"), "List<T>.push(item: T)");
        assert_eq!(
            show("HashMap", "from"),
            "HashMap::from(pairs: List<(T, U)>) -> HashMap<T, U>"
        );
        assert_eq!(
            show("HashMap", "insert"),
            "HashMap<T, U>.insert(key: T, value: U) -> Option<U>"
        );
        assert_eq!(
            find("", "print").expect("exists").summary(),
            "Shows a value on a line of its own"
        );
    }
}
