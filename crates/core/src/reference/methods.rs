//! The methods of built-in types.

use super::{Group, Item, reference};

pub const GROUPS: &[Group] = reference! {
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
        file_name();
        /// The last part without its extension.
        file_stem();
        /// The extension without its dot.
        ///
        /// ```rsh
        /// use std::fs;
        ///
        /// let scripts = fs::glob("*")?.filter(|p| p.extension() == Some("rsh"));
        /// ```
        extension();
        /// The same place with another last part.
        with_file_name(name);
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
        components();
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
        /// Works out `.` and `..` from the text alone. If a part is a link, that can be another place: `canonicalize` asks the file system.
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
        canonicalize();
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
        /// use std::fs;
        ///
        /// let sums = fs::glob("*.iso")?.par_map(|file| cmd!("sha256sum {file}").output());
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
        extend(items);
    }
    "HashMap" "Maps" {
        /// A map without anything in it. What is added first decides the types.
        ///
        /// Keys can be text, paths, numbers without a fraction, `bool`, and structs, enums and lists of these.
        ///
        /// ```rsh
        /// let mut sizes = HashMap::new();
        /// for word in ["one", "two", "three"] {
        ///     sizes.insert(word, word.len());
        /// }
        /// print(sizes.len());
        /// ```
        /// ```output
        /// 3
        /// ```
        new();
        /// A map with these keys and values, which are written out. If a key is there twice, the last one counts.
        ///
        /// ```rsh
        /// let ports = HashMap::from([("web", 80), ("db", 5432)]);
        /// for name in ports.keys().sorted() {
        ///     print("{name}: {ports.get(name).unwrap()}");
        /// }
        /// ```
        /// ```output
        /// db: 5432
        /// web: 80
        /// ```
        from(pairs);
        /// The value of a key, if it is there.
        get(key);
        /// Whether there is such a key.
        contains_key(key);
        /// Sets the value of a key, in a variable. Gives the value that it had before.
        ///
        /// ```rsh
        /// let mut count = HashMap::new();
        /// for word in ["a", "b", "a"] {
        ///     count.insert(word, count.get(word).unwrap_or(0) + 1);
        /// }
        /// print(count.get("a").unwrap());
        /// ```
        /// ```output
        /// 2
        /// ```
        insert(key, value);
        /// Takes a key out of a variable, and gives its value.
        remove(key);
        /// The keys, in no particular order. `.keys().sorted()` gives them in order.
        keys();
        /// The values, in the order of `keys`.
        values();
        /// How many keys there are.
        len();
        /// Whether there are no keys.
        is_empty();
    }
    "HashSet" "Sets" {
        /// A set without anything in it. What is added first decides the type, which can be the same as for the keys of a map.
        new();
        /// The items of a list, each once.
        ///
        /// ```rsh
        /// let seen = HashSet::from(["a", "b", "a"]);
        /// print("{seen.len()} {seen.contains("b")}");
        /// ```
        /// ```output
        /// 2 true
        /// ```
        from(items);
        /// Whether an equal item is in it.
        contains(item);
        /// Adds an item to a variable. Gives `false` if it was there already.
        insert(item);
        /// Takes an item out of a variable. Gives `false` if it was not there.
        remove(item);
        /// What is in this set, in the other, or in both.
        union(other);
        /// What is in both sets.
        intersection(other);
        /// What is in this set and not in the other.
        ///
        /// ```rsh
        /// let wanted = HashSet::from(["git", "just", "tmux"]);
        /// let missing = wanted.difference(HashSet::from(["git"]));
        /// print(missing.to_list().sorted());
        /// ```
        /// ```output
        /// ["just", "tmux"]
        /// ```
        difference(other);
        /// The items as a list, in no particular order.
        to_list();
        /// How many items there are.
        len();
        /// Whether there are no items.
        is_empty();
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
        /// let kind = path("notes.txt").extension().ok_or("no extension")?;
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
        /// use std::fs;
        ///
        /// let settings = fs::read_to_string("settings.txt").context("loading settings")?;
        /// ```
        context(message);
    }
    "Task" "Tasks" {
        /// Waits until the task is done, and gives its result. Can be asked again.
        wait();
        /// Whether the task is done, without waiting.
        is_done();
    }
    "Command" "Running programs" {
        /// Runs it, and shows its output. This only fails if the program cannot
        /// start, so say what should happen when it fails: `.exit_ok()?` stops
        /// the script.
        ///
        /// ```rsh
        /// cmd!("git push").status()?.exit_ok()?;
        /// ```
        ///
        /// Or ask, if the status is an answer:
        ///
        /// ```rsh
        /// if cmd!("grep -q draft notes.txt").status()?.success() {
        ///     print("there is work to do");
        /// }
        /// ```
        status();
        /// Runs it, and gives an `Output` with its `status`, `stdout`,
        /// `stderr` and how long it took, `elapsed`. The text is all that the program wrote, with the line
        /// break at the end. The program cannot read from the keyboard.
        ///
        /// ```rsh
        /// let branch = cmd!("git branch --show-current").output()?.exit_ok()?.stdout.trim_end();
        /// ```
        output();
        /// Sets an environment variable for this command only.
        env(name, value);
        /// Runs it in another directory.
        current_dir(dir);
        /// Sends its output to another command. If any program of a pipe fails,
        /// the pipe does, except for those that stop because the next one has
        /// read enough.
        ///
        /// ```rsh
        /// let last = cmd!("git log --oneline").pipe(cmd!("head -n 3")).output()?.exit_ok()?.stdout;
        /// ```
        pipe(command);
        /// Gives it this text to read, exactly as it is.
        input(text);
        /// Writes its output to a file. This replaces what was in there.
        write(file);
        /// Adds its output to the end of a file.
        append(file);
    }
    "ExitStatus" "How a program ended" {
        /// Whether the program did not fail.
        success();
        /// The number that the program ended with, which is 0 if it did not
        /// fail. Nothing if a signal stopped it.
        ///
        /// ```rsh
        /// let same = match cmd!("diff -q a.txt b.txt").status()?.code() {
        ///     Some(0) => true,
        ///     Some(1) => false,
        ///     _ => exit(2),
        /// };
        /// ```
        code();
        /// An error if the program failed, for `?`.
        exit_ok();
    }
    "Instant" "Measuring time" {
        /// This moment, to measure from.
        ///
        /// ```rsh
        /// let start = Instant::now();
        /// cmd!("cargo build").status()?.exit_ok()?;
        /// print("built in {start.elapsed()}");
        /// ```
        now();
        /// How long ago it was.
        elapsed();
    }
    "Duration" "How long something took" {
        /// The seconds, with their fraction.
        ///
        /// Shown as text, a duration is written for people, as in `35ms`, `2.5s` and `20m 5s`. This is for calculating.
        as_secs_f64();
        /// The whole milliseconds.
        as_millis();
    }
    "Output" "What a program wrote" {
        /// An error if the program failed, which has what it wrote to `stderr`.
        /// Else the same `Output`.
        exit_ok();
    }
    "Prompt" "The prompt" {
        /// Adds text. Nothing is shown for an empty one, not even a space.
        add(text);
        /// Adds text that takes a while to find. The function runs in the background, and the prompt does not wait for it.
        ///
        /// Until it is there, the place is empty. On the row that you type on, text that is late is left out, as it would push away what you type.
        ///
        /// ```rsh
        /// shell::set_prompt(|p| {
        ///     p.slow(|| match cmd!("kubectl config current-context").output() {
        ///         Ok(output) => output.stdout.trim_end(),
        ///         Err(_) => "",
        ///     });
        ///     p.new_line();
        ///     p.add(">");
        /// });
        /// ```
        slow(find);
        /// The time of day in grey, such as `14:05`.
        ///
        /// It is when the prompt appeared, and once you press Enter, when the line started.
        clock();
        /// Puts what follows in this row at its right end.
        ///
        /// It is left out if there is no room for it, and on the row that you type on.
        align_right();
        /// Goes on in a new row. You type on the last one.
        new_line();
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
