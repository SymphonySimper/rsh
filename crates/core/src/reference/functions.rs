//! The built-in functions.

use super::{Group, Item, reference};

pub const GROUPS: &[Group] = reference! {
    "" "Everywhere" {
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
        /// Ends the script with a status: 0 for success, 1 to 255 for failure.
        exit(status);
        /// Makes a path from text. Write it with `/` on every system.
        ///
        /// Join more parts with `/`. An empty path, or joining one that starts at the root, stops the script: both are signs of a mistake that could, for example, delete the wrong directory.
        ///
        /// ```rsh
        /// use std::env;
        ///
        /// let config = env::home() / ".config" / "app.toml";
        /// let backup = path("backups") / config.file_name().unwrap();
        /// ```
        path(text);
    }
    "env" "`env`: arguments, variables and places" {
        /// The arguments that the script was started with, without its own name.
        args();
        /// The value of an environment variable. Fails if it is not set.
        ///
        /// ```rsh
        /// use std::env;
        ///
        /// let editor = env::var("EDITOR").unwrap_or("vi");
        /// ```
        var(name);
        /// Sets an environment variable for the programs started from now on.
        ///
        /// In a task, this only affects that task.
        set_var(name, value);
        /// The current directory.
        current_dir();
        /// Changes the current directory.
        ///
        /// This fails in a task, because all tasks share one current directory.
        set_current_dir(dir);
        /// Where the user is. The commands of a project run in the directory
        /// of their file, and any script can go somewhere else.
        caller_dir();
        /// The user's home directory.
        home();
        /// Where programs keep the settings of this user: `~/.config` or what `XDG_CONFIG_HOME` says, and `%APPDATA%` on Windows.
        config_dir();
        /// The version of rsh that runs the script.
        rsh_version();
        /// The directory for temporary files.
        temp_dir();
    }
    "fs" "`fs`: files and directories" {
        /// The text in a file. Fails if the file is not text.
        read_to_string(file);
        /// Replaces what is in a file, and creates it if necessary.
        write(file, text);
        /// Adds text to the end of a file, and creates it if necessary.
        append(file, text);
        /// What is in a directory, sorted by name.
        ///
        /// Each entry has a `name`, a `path`, a `size` in bytes, and `is_dir`.
        ///
        /// ```rsh
        /// use std::fs;
        ///
        /// let large = fs::ls("downloads")?.filter(|f| f.size > 100.mb());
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
        /// use std::fs;
        ///
        /// let sources = fs::glob("src/**/*.rs")?;
        /// ```
        glob(pattern);
        /// Creates a directory, and those around it. Having it already is fine.
        create_dir_all(dir);
        /// Creates an empty file, or marks one as changed now.
        touch(file);
        /// Deletes a file. Deletes links, not what they lead to.
        remove_file(file);
        /// Deletes a directory with everything in it.
        ///
        /// Refuses a directory that holds your home or the current directory.
        remove_dir_all(dir);
        /// Copies a file, and gives its size. Replaces what is in `to`, which is the new file and not a directory to put it in.
        ///
        /// ```rsh
        /// use std::fs;
        ///
        /// fs::create_dir_all("backup")?;
        /// for file in fs::glob("*.toml")? {
        ///     fs::copy(file, path("backup") / file.file_name().unwrap())?;
        /// }
        /// ```
        copy(from, to);
        /// Copies a directory with everything in it, to `to`. If that is there already, adds to it.
        copy_dir_all(from, to);
        /// Gives a file or a directory another name, or moves it to another place. Replaces a file, and also works between disks.
        rename(from, to);
        /// Makes a symbolic link at `link` that leads to `target`.
        ///
        /// A relative target starts from the directory of the link. On Windows, this needs developer mode or administrator rights.
        symlink(target, link);
    }
    "io" "`io`: questions, and the input" {
        /// Asks a question until the user answers yes or no.
        ///
        /// Questions never guess an answer: without a keyboard, as in a task or in CI, they fail. Ctrl+C stops the script.
        ///
        /// ```rsh
        /// use std::{fs, io};
        ///
        /// if io::confirm("Delete the old backups?")? {
        ///     fs::remove_dir_all("backup")?;
        /// }
        /// ```
        confirm(question);
        /// Asks for one line of text.
        ///
        /// ```rsh
        /// use std::io;
        ///
        /// let name = io::input("Name of the project:")?;
        /// ```
        input(question);
        /// Lets the user choose an item of a list. `None` if they want none of them.
        ///
        /// At the prompt this is the finder, where a few letters are enough. Elsewhere it is a list with numbers.
        ///
        /// ```rsh
        /// use std::{env, fs, io};
        ///
        /// let dirs = fs::glob("projects/*")?;
        /// if let Some(dir) = io::choose("Project", dirs)? {
        ///     env::set_current_dir(dir)?;
        /// }
        /// ```
        choose(question, items);
        /// The next line of what the script gets as its input, as in `ls | my-script`. `None` at the end.
        read_line();
    }
    "os" "`os`: the computer" {
        /// The system: `linux`, `macos` or `windows`, the names that `target_os` has.
        name();
        /// Which Linux it is, such as `nixos` or `ubuntu`. `None` on other systems.
        distro();
        /// The version of the system, such as `24.04`, or `10.0.22621` on Windows. `None` if it has none, like Arch.
        version();
        /// The name of this computer.
        ///
        /// ```rsh
        /// use std::os;
        ///
        /// print("{os::user()} on {os::hostname()}");
        /// ```
        hostname();
        /// The name of the user.
        user();
        /// Opens a file, a directory or an address such as `https://example.com`, as a double click would.
        ///
        /// It does not wait for the program that shows it, and does not know whether that worked. A missing file is an error.
        open(target);
    }
    "program" "`program`: other programs" {
        /// Whether a program is installed.
        ///
        /// A script does not start if a program it names is missing, except for
        /// those that it asks for with this.
        ///
        /// ```rsh
        /// use std::program;
        ///
        /// if program::has("notify-send") {
        ///     cmd!("notify-send done").status()?.exit_ok()?;
        /// }
        /// ```
        has(program);
    }
    "shell" "`shell`: the interactive shell" {
        /// The exit status of the last line: 0 if it worked.
        ///
        /// Like everything in this module, it is only there at the prompt and in `config.rsh`.
        status();
        /// How long the last line took.
        duration();
        /// The current directory, with `~` for your home directory.
        path();
        /// The git branch, or the start of the commit's name. `None` outside a repository.
        ///
        /// This reads a file, so call it in a slow part of the prompt.
        branch();
        /// Draws the prompt with a function of yours, from the next prompt on.
        ///
        /// It adds parts, which are shown with a space between them. The shell never waits for it: what is not there in time is filled in later. If it fails, you get the usual prompt and a message.
        ///
        /// ```rsh
        /// shell::set_prompt(|p| {
        ///     p.add(style::cyan(shell::path()));
        ///     p.slow(|| shell::branch().unwrap_or(""));
        ///     p.new_line();
        ///     p.add(if shell::status() == 0 { "$" } else { style::red("$") });
        /// });
        /// ```
        set_prompt(draw);
        /// Draws what comes after the output of each line, before the next prompt.
        ///
        /// The usual one is an empty row. There is none at the top of an empty screen, as when the shell opens.
        ///
        /// ```rsh
        /// shell::set_footer(|p| {
        ///     p.add(style::grey("exit status {shell::status()}"));
        ///     p.new_line();
        /// });
        /// ```
        set_footer(draw);
        /// Turns off a command of the shell, so that its name is free for a program or for a `pub fn` of yours.
        ///
        /// Without `z`, the shell also stops remembering directories.
        ///
        /// ```rsh
        /// shell::disable("z");
        /// ```
        disable(command);
    }
    "style" "`style`: colours and bold text" {
        /// Text in red, in the terminal's own shade.
        ///
        /// If the output goes to a file or a program, or `NO_COLOR` is set, these functions give the text as it is.
        ///
        /// ```rsh
        /// use std::style;
        ///
        /// let missing = 3;
        /// print("{style::red("error")}: {missing} files are missing");
        /// ```
        red(text);
        /// Text in green, in the terminal's own shade.
        green(text);
        /// Text in yellow, in the terminal's own shade.
        yellow(text);
        /// Text in blue, in the terminal's own shade.
        blue(text);
        /// Text in purple, in the terminal's own shade.
        purple(text);
        /// Text in cyan, in the terminal's own shade.
        cyan(text);
        /// Text in grey, in the terminal's own shade.
        grey(text);
        /// Bold text. Works together with a colour: `style::bold(style::red(text))`.
        bold(text);
    }
    "task" "`task`: work in the background" {
        /// Starts work in the background, and goes on at once.
        ///
        /// The task gets copies of the values it uses. The script waits for all its tasks before it ends, and fails if one of them did and nobody asked.
        ///
        /// ```rsh
        /// use std::task;
        ///
        /// let build = task::spawn(|| cmd!("cargo build").status());
        /// print("building...");
        /// build.wait()?.exit_ok()?;
        /// ```
        spawn(work);
    }
    "time" "`time`: waiting" {
        /// Waits for a number of seconds.
        ///
        /// ```rsh
        /// use std::time;
        ///
        /// time::sleep(0.5);
        /// ```
        sleep(seconds);
    }
};
