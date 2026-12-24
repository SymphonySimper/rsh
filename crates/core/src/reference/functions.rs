//! The built-in functions.

use super::{Group, Item, reference};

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
};
