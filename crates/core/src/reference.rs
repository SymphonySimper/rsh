//! What each built-in does, for the documentation, completion and `help`.
//!
//! The comments below are the documentation. The types beside them come from
//! the checker, and tests make sure that nothing is missing. The script
//! runner does not use this, so it is not part of that program.

use crate::signatures::{self, Signature};
use crate::types::{Type, Unifier};

pub struct Group {
    /// The type that has these methods, or nothing for functions.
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

pub const GROUPS: &[Group] = reference! {
    "" "Output and input" {
        /// Shows a value on a line of its own.
        ///
        /// Lists, structs and enums can be shown too. An `Option` or `Result` cannot, until you have dealt with the missing value or the error.
        ///
        /// ```rsh
        /// print("2 + 2 = {2 + 2}");
        /// ```
        /// ```output
        /// 2 + 2 = 4
        /// ```
        print(value);
        /// Shows a value on the error output, for messages that are not results.
        eprint(value);
        /// Reads one line that the user types, or `None` at the end of the input.
        input();
    }
    "" "The script and its environment" {
        /// The arguments that the script was started with, without its own name.
        args();
        /// The value of an environment variable, if it is set.
        ///
        /// ```rsh
        /// let editor = env("EDITOR").unwrap_or("vi");
        /// ```
        env(name);
        /// Sets an environment variable for the programs started from now on.
        ///
        /// In a task, this only affects that task.
        set_env(name, value);
        /// Whether a program is installed.
        ///
        /// A script does not start if a program it names is missing, so test optional ones and run them by a name in braces.
        ///
        /// ```rsh
        /// if has("notify-send") {
        ///     $({"notify-send"} done)?;
        /// }
        /// ```
        has(program);
        /// Ends the script with a status: 0 for success, 1 to 255 for failure.
        exit(status);
        /// The current directory.
        cwd();
        /// Changes the current directory.
        ///
        /// This fails in a task, because all tasks share one current directory.
        cd(dir);
        /// Waits for a number of seconds.
        ///
        /// ```rsh
        /// sleep(0.5);
        /// ```
        sleep(seconds);
    }
    "" "Files and directories" {
        /// The text in a file. Fails if the file is not text.
        read(file);
        /// Replaces what is in a file, and creates it if necessary.
        write(file, text);
        /// Adds text to the end of a file, and creates it if necessary.
        append(file, text);
        /// What is in a directory, sorted by name.
        ///
        /// Each entry has a `name`, a `path`, a `size` in bytes, and `is_dir`.
        ///
        /// ```rsh
        /// let large = ls("downloads")?.filter(|f| f.size > 100.mb());
        /// for file in large.sorted_by(|f| f.size) {
        ///     print("{file.name}: {file.size}");
        /// }
        /// ```
        ls(dir);
        /// The files that match a pattern, sorted.
        ///
        /// `*` stands for any part of a name, `?` for one character, and `**` for any number of directories. Files whose names start with `.` only match a pattern that says so.
        ///
        /// ```rsh
        /// let sources = glob("src/**/*.rs")?;
        /// ```
        glob(pattern);
        /// Whether something exists at a path. Follows links.
        exists(path);
        /// Whether a path is a directory. Follows links.
        is_dir(path);
        /// Creates a directory, and those around it. Having it already is fine.
        mkdir(dir);
        /// Deletes a file or an empty directory. Deletes links, not what they lead to.
        rm(path);
        /// Deletes a file, or a directory with everything in it.
        rm_all(path);
        /// Copies a file. If the target is a directory, the copy goes inside it.
        cp(from, to);
        /// Moves or renames. If the target is a directory, the file goes inside it.
        mv(from, to);
        /// Makes a symbolic link at `link` that leads to `target`.
        ///
        /// A relative target starts from the directory of the link. On Windows, this needs developer mode or administrator rights.
        symlink(target, link);
    }
    "" "Paths" {
        /// Makes a path from text. Write it with `/` on every system.
        ///
        /// Join more parts with `/`. An empty path, or joining one that starts at the root, stops the script: both are signs of a mistake that could, for example, delete the wrong directory.
        ///
        /// ```rsh
        /// let config = home() / ".config" / "app.toml";
        /// let backup = path("backups") / config.name().unwrap();
        /// ```
        path(text);
        /// The user's home directory.
        home();
        /// The directory for temporary files.
        temp_dir();
    }
    "" "Background tasks" {
        /// Starts work in the background, and goes on at once.
        ///
        /// The task gets copies of the values it uses. The script waits for all its tasks before it ends, and fails if one of them did and nobody asked.
        ///
        /// ```rsh
        /// let build = spawn(|| $(cargo build));
        /// print("building...");
        /// build.wait()?;
        /// ```
        spawn(work);
    }
    "str" "Text" {
        /// The length in bytes. Letters outside of English often take more than one.
        len();
        /// Whether there is nothing in it.
        is_empty();
        /// Without the spaces and new lines around it.
        trim();
        /// Without the spaces and new lines before it.
        trim_start();
        /// Without the spaces and new lines after it.
        trim_end();
        /// In capital letters.
        to_uppercase();
        /// In small letters.
        to_lowercase();
        /// With every `from` replaced by `to`.
        ///
        /// ```rsh
        /// print("a-b-c".replace("-", "+"));
        /// ```
        /// ```output
        /// a+b+c
        /// ```
        replace(from, to);
        /// Whether `part` is somewhere in it.
        contains(part);
        /// Whether it starts with `part`.
        starts_with(part);
        /// Whether it ends with `part`.
        ends_with(part);
        /// The pieces between each `separator`.
        ///
        /// ```rsh
        /// print("a:b".split(":"));
        /// ```
        /// ```output
        /// ["a", "b"]
        /// ```
        split(separator);
        /// The lines, without their line breaks.
        lines();
        /// Where `part` first starts, in bytes.
        find(part);
        /// What follows `part`, if the text starts with it.
        ///
        /// ```rsh
        /// print("v1.2".strip_prefix("v").unwrap_or("?"));
        /// ```
        /// ```output
        /// 1.2
        /// ```
        strip_prefix(part);
        /// What comes before `part`, if the text ends with it.
        strip_suffix(part);
        /// The text this many times.
        repeat(times);
        /// The whole number that is written in it.
        parse_int();
        /// The number that is written in it.
        parse_float();
        /// Adds text to the end of a variable.
        push_str(text);
    }
    "path" "Paths" {
        /// The directory around it. `None` for a root, and for `.` and `..`.
        parent();
        /// The last part.
        name();
        /// The last part without its extension.
        stem();
        /// The extension without its dot.
        ///
        /// ```rsh
        /// let scripts = glob("*")?.filter(|p| p.extension() == Some("rsh"));
        /// ```
        extension();
        /// The same place with another last part.
        with_name(name);
        /// With another extension, or without one if it is empty.
        ///
        /// ```rsh
        /// print(path("notes.md").with_extension("html"));
        /// ```
        /// ```output
        /// notes.html
        /// ```
        with_extension(extension);
        /// Each part of the path.
        parts();
        /// Whether it leads to the same place from every directory.
        is_absolute();
        /// Whether its first parts are those of `other`. Compares whole parts, so `ab/c` does not start with `a`.
        starts_with(other);
        /// The way from `base` to this path.
        ///
        /// ```rsh
        /// print(path("src/lib/a.rs").relative_to("src/bin")?.to_unix());
        /// ```
        /// ```output
        /// ../lib/a.rs
        /// ```
        relative_to(base);
        /// Works out `.` and `..` from the text alone. If a part is a link, that can be another place: `resolve` asks the file system.
        normalize();
        /// Whether something is there. Follows links, so a broken one gives `false`.
        exists();
        /// Whether it is a file. Follows links.
        is_file();
        /// Whether it is a directory. Follows links.
        is_dir();
        /// Whether it is a symbolic link itself, broken or not.
        is_symlink();
        /// The full path, without following links. It does not need to exist.
        absolute();
        /// The real place, after following every link. Fails if nothing is there.
        resolve();
        /// Where a link leads, without going there.
        read_link();
        /// The size of the file in bytes. Follows links.
        size();
        /// Fails if some system would refuse the names in it. Windows does not allow `a?b`, `aux.txt` or names that end with a dot.
        ///
        /// ```rsh
        /// match path("logs/12:30.txt").check_portable() {
        ///     Ok(_) => print("works everywhere"),
        ///     Err(e) => print(e.message),
        /// }
        /// ```
        /// ```output
        /// `12:30.txt` does not work on Windows: `:` is not allowed in names
        /// ```
        check_portable();
        /// As text with `/` between the parts, for configuration files, URLs and archives.
        to_unix();
        /// As text with `\` between the parts.
        to_windows();
        /// As plain text, with the separators of this system.
        to_str();
    }
    "List" "Lists" {
        /// How many items there are.
        len();
        /// Whether there are no items.
        is_empty();
        /// The item at a position, counted from 0. Unlike `list[i]`, a position past the end is not an error.
        get(position);
        /// The first item.
        first();
        /// The last item.
        last();
        /// Whether an equal item is in it.
        contains(item);
        /// One text with every item, and `separator` between them.
        ///
        /// ```rsh
        /// print(["a", "b"].join(", "));
        /// ```
        /// ```output
        /// a, b
        /// ```
        join(separator);
        /// The items from last to first.
        reversed();
        /// The items in order. Numbers, text and paths have one.
        sorted();
        /// The items in the order of what `by` gives for each.
        ///
        /// ```rsh
        /// print(["ccc", "a", "bb"].sorted_by(|word| word.len()));
        /// ```
        /// ```output
        /// ["a", "bb", "ccc"]
        /// ```
        sorted_by(by);
        /// What `change` gives for each item.
        ///
        /// ```rsh
        /// print([1, 2, 3].map(|n| n * n));
        /// ```
        /// ```output
        /// [1, 4, 9]
        /// ```
        map(change);
        /// Like `map`, but several items at a time, on every core. The results keep their order.
        ///
        /// ```rsh
        /// let sums = glob("*.iso")?.par_map(|file| $(sha256sum {file}));
        /// for sum in sums {
        ///     print(sum?);
        /// }
        /// ```
        par_map(change);
        /// The items for which `test` is true.
        filter(test);
        /// The first item for which `test` is true.
        find(test);
        /// Whether `test` is true for at least one item.
        any(test);
        /// Whether `test` is true for every item.
        all(test);
        /// Adds an item to the end of a variable.
        push(item);
        /// Removes the last item of a variable, and gives it.
        pop();
        /// Adds every item of another list to the end of a variable.
        append(items);
    }
    "Option" "Option" {
        /// Whether there is a value.
        is_some();
        /// Whether there is none.
        is_none();
        /// The value. Stops the script if there is none.
        unwrap();
        /// The value, or `other` if there is none.
        unwrap_or(other);
        /// A `Result`: the value, or an error with this message.
        ///
        /// ```rsh
        /// let user = env("USER").ok_or("USER is not set")?;
        /// ```
        ok_or(message);
        /// What `change` gives for the value, if there is one.
        map(change);
    }
    "Result" "Result" {
        /// Whether it worked.
        is_ok();
        /// Whether it failed.
        is_err();
        /// The value. Stops the script if it failed.
        unwrap();
        /// The value, or `other` if it failed.
        unwrap_or(other);
        /// The value as an `Option`, without the error.
        ok();
        /// Puts `message` before that of an error, to say what was being done.
        ///
        /// ```rsh
        /// let settings = read("settings.txt").context("loading settings")?;
        /// ```
        context(message);
    }
    "Task" "Tasks" {
        /// Waits until the task is done, and gives its result. Can be asked again.
        wait();
        /// Whether the task is done, without waiting.
        is_done();
    }
    "int" "Whole numbers" {
        /// Without its sign.
        abs();
        /// The smaller of the two.
        min(other);
        /// The larger of the two.
        max(other);
        /// This many kilobytes, of 1024 bytes each.
        kb();
        /// This many megabytes, of 1024 kilobytes each.
        mb();
        /// This many gigabytes, of 1024 megabytes each.
        gb();
        /// As a `float`.
        to_float();
    }
    "float" "Numbers with a fraction" {
        /// Without its sign.
        abs();
        /// The largest whole number that is not above it.
        floor();
        /// The nearest whole number, still as a `float`.
        round();
        /// As an `int`, without the fraction.
        to_int();
    }
};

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

    /// Names and types, as in `cp(from: str, to: str) -> Result<()>`.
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
        let mut out = String::new();
        if !owner.is_empty() {
            out = names.show(&receiver(owner, &mut Unifier::default())) + ".";
        }
        out = out + self.name + "(";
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
    let groups = GROUPS.iter().filter(|group| group.owner == owner);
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
        Type::Option(_) => "Option",
        Type::Result(_) => "Result",
        Type::Task(_) => "Task",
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
        "Option" => Type::option(types.fresh()),
        "Result" => Type::result(types.fresh()),
        "Task" => Type::task(types.fresh()),
        "int" => Type::Int,
        "float" => Type::Float,
        _ => Type::Unknown,
    }
}

fn signature(owner: &str, name: &str, types: &mut Unifier) -> Option<Signature> {
    if owner.is_empty() {
        return signatures::function(name, types);
    }
    let recv = receiver(owner, types);
    signatures::method(&recv, name, types).or_else(|| {
        // The compiler handles those that change a variable.
        let item = match &recv {
            Type::List(item) => Type::clone(item),
            _ => Type::Str,
        };
        let (params, ret) = match name {
            "push" | "push_str" => (vec![item], Type::Unit),
            "pop" => (vec![], Type::option(item)),
            "append" => (vec![recv], Type::Unit),
            _ => return None,
        };
        let id = crate::bytecode::Builtin::Print;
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
            Type::Option(t) => one("Option", self.show(&t)),
            Type::Result(t) => one("Result", self.show(&t)),
            Type::Task(t) => one("Task", self.show(&t)),
            // The only struct here is what `ls` gives.
            Type::Struct(_) => "Entry".to_owned(),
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
        for owner in [
            "", "str", "path", "List", "Option", "Result", "Task", "int", "float",
        ] {
            let mut types = Unifier::default();
            let mut known: Vec<&str> = if owner.is_empty() {
                signatures::FUNCTIONS.to_vec()
            } else {
                signatures::method_names(&receiver(owner, &mut types)).to_vec()
            };
            let groups = GROUPS.iter().filter(|group| group.owner == owner);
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
        assert_eq!(show("", "cp"), "cp(from: str, to: str) -> Result<()>");
        assert_eq!(show("", "spawn"), "spawn(work: fn() -> T) -> Task<T>");
        assert_eq!(
            show("List", "map"),
            "List<T>.map(change: fn(T) -> U) -> List<U>"
        );
        assert_eq!(show("List", "push"), "List<T>.push(item: T)");
        assert_eq!(
            find("", "print").expect("exists").summary(),
            "Shows a value on a line of its own"
        );
    }
}
