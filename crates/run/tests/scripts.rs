//! Runs scripts with `rsh-run`, as a user would.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// A directory with a script, and the name of that.
struct Dir(PathBuf, &'static str);

#[expect(clippy::disallowed_methods, reason = "this is what is tested")]
fn rsh_run() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rsh-run"))
}

impl Dir {
    /// The commands of a project.
    fn new(name: &str, script: &str) -> Self {
        Self::with(name, "run.rsh", script)
    }

    /// Any other script.
    fn tool(name: &str, script: &str) -> Self {
        Self::with(name, "tool.rsh", script)
    }

    fn with(name: &str, file: &'static str, script: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rsh-run-{name}-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).expect("a directory");
        fs::write(dir.join(file), script).expect("a script");
        fs::write(dir.join("sub/a.txt"), "text").expect("a file");
        Self(dir, file)
    }

    /// Runs it in `sub`. Returns the status and all that it wrote.
    fn run(&self, args: &str) -> (i32, String) {
        let output = rsh_run()
            .arg(format!("../{}", self.1))
            .args(args.split_whitespace())
            .current_dir(self.0.join("sub"))
            .output()
            .expect("rsh-run");
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8(text).expect("text");
        (output.status.code().expect("a status"), text)
    }

    #[track_caller]
    fn prints(&self, args: &str, expected: &str) {
        assert_eq!(self.run(args), (0, format!("{expected}\n")), "{args}");
    }

    /// It stops before anything runs, and says this first.
    #[track_caller]
    fn refuses(&self, args: &str, expected: &str) {
        let (status, text) = self.run(args);
        assert_eq!(status, 2, "{args}: {text}");
        let first = text.lines().next();
        assert_eq!(first, Some(&*format!("error: {expected}")), "{args}");
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const PROJECT: &str = r#"use std::{env, fs, task};

enum Os { Linux, MacOs }

/// Build everything, by default for Linux
///
/// Takes a while.
pub fn build_all(target: Option<Os>, jobs: Option<int>, release: bool) {
    print("{target.unwrap_or(Os::Linux)} {jobs.unwrap_or(4)} {release}");
}

pub fn places() -> Result<()> {
    print(path("run.rsh").exists());
    print(env::caller_dir()?.name().unwrap());
    fs::cd(env::caller_dir()?)?;
    print(task::spawn(|| env::caller_dir()).wait()?.name().unwrap());
    Ok(())
}

/// Run the tests
pub fn test(names: List<str>, scale: Option<float>) {
    print("{names} {scale.unwrap_or(1.5)} {env::args()}");
}

pub fn fmt(file: path, to: Option<path>, color: bool) -> Result<()> {
    print("{fs::read(file)?} {path("run.rsh").exists()} {to.is_some()} {color}");
    Ok(())
}

pub fn deploy() -> Result<()> { cmd!("rsh-no-such-program").status()?.exit_ok()?; Ok(()) }

pub fn stop() { helper(); }

fn helper() { exit(7); }
"#;

#[test]
fn commands_take_arguments() {
    let dir = Dir::new("commands", PROJECT);
    dir.prints("build-all", "Linux 4 false");
    dir.prints("build-all mac-os 2 --release", "MacOs 2 true");
    dir.prints("build-all --jobs=2 --release linux", "Linux 2 true");
    dir.prints("build-all --jobs -2", "Linux -2 false");
    dir.prints("test", "[] 1.5 []");
    dir.prints(
        "test a b --scale 2 -- --c",
        r#"["a", "b", "--c"] 2.0 ["a", "b", "--scale", "2", "--", "--c"]"#,
    );
    // It runs in its own directory, but the path is from where the user is.
    dir.prints("fmt ../sub/a.txt", "text true false false");
    dir.prints("places", "true\nsub\nsub");
    dir.prints("fmt a.txt b --color=true", "text true true true");
    assert_eq!(dir.run("stop").0, 7);
}

#[test]
fn programs_can_be_optional() {
    let src = r#"use std::program;
pub fn tell() {
    if program::has("rsh-optional") { let _s = cmd!("rsh-optional").status(); }
    print("told");
}"#;
    Dir::new("optional", src).prints("tell", "told");
}

#[test]
fn wrong_arguments_stop_it() {
    let dir = Dir::new("wrong", PROJECT);
    dir.refuses(
        "biuld-all",
        "unknown command `biuld-all`: did you mean `build-all`?",
    );
    dir.refuses(
        "build-all --relase",
        "unknown option `--relase`: did you mean `--release`?",
    );
    dir.refuses("build-all -r", "unknown option `-r`");
    dir.refuses(
        "build-all linx",
        "`target` must be one of linux, mac-os, not `linx`: did you mean `linux`?",
    );
    dir.refuses(
        "build-all linux x",
        "`jobs` must be a whole number, not `x`",
    );
    dir.refuses("build-all linux 1 x", "nothing takes the argument `x`");
    dir.refuses("build-all --jobs", "`--jobs` needs a value");
    dir.refuses("build-all --jobs 1 --jobs 2", "`jobs` is given twice");
    dir.refuses("fmt", "`file` is missing");
    // Only the command that needs a program looks for it.
    dir.refuses("deploy", "program `rsh-no-such-program` is not installed");
}

#[test]
fn comments_are_the_help() {
    let dir = Dir::new("help", PROJECT);
    let list = "  build-all [target] [jobs] [--release]  Build everything, by default for Linux
  places
  test [names...] [scale]                Run the tests
  fmt <file> [to] [--color]
  deploy
  stop";
    dir.prints("", list);
    dir.prints("--help", list);
    dir.prints(
        "build-all --help",
        "Usage: rsh-run ../run.rsh build-all [target] [jobs] [--release]

Build everything, by default for Linux

Takes a while.

  --target   linux, mac-os
  --jobs     a whole number
  --release

The name of an option can be left out, if they are in this order.",
    );
}

#[test]
fn main_takes_arguments() {
    let dir = Dir::tool(
        "main",
        "/// Count\nfn main(file: path, all: bool) { print(\"{file} {all}\"); }",
    );
    dir.prints("a/../b --all", "a/../b true");
    dir.refuses("", "`file` is missing");
    assert!(
        dir.run("--help")
            .1
            .starts_with("Usage: rsh-run ../tool.rsh <file> [--all]\n\nCount\n")
    );

    let dir = Dir::new("plain", "use std::env; fn main() { print(env::args()); }");
    dir.prints("--help x", "[\"--help\", \"x\"]");
}

#[test]
fn main_runs_without_a_command() {
    let src = "/// Say hello\nfn main() { print(\"hello\"); }\n/// Leave\npub fn bye() { print(\"bye\"); }";
    let dir = Dir::tool("both", src);
    dir.prints("", "hello");
    dir.prints("bye", "bye");
    dir.prints("--help", "  bye  Leave\n\nWithout a command: Say hello");
    dir.refuses("by", "unknown command `by`: did you mean `bye`?");
    Dir::tool("nothing", "fn helper() {}").refuses(
        "",
        "there is nothing to run in `../tool.rsh`: it has no `fn main` and no `pub fn`",
    );
}

/// Only the commands of a project have a directory where they belong.
#[test]
fn other_scripts_run_where_the_user_is() {
    let src = "use std::{env, fs};
pub fn here() -> Result<()> { print(\"{fs::cwd()? == env::caller_dir()?} {fs::cwd()?.name().unwrap()}\"); Ok(()) }";
    Dir::tool("tool", src).prints("here", "true sub");
}

/// Other systems' commands are checked, but neither listed nor started, and
/// their programs may be missing.
#[test]
fn commands_for_some_systems() {
    let one = |system| {
        format!(
            "#[cfg(target_os = \"{system}\")]\npub fn on_{system}() {{ print(\"{system}\"); }}\n"
        )
    };
    let here = std::env::consts::OS;
    let other = if here == "windows" {
        "macos"
    } else {
        "windows"
    };
    let src = ["linux", "macos", "windows"].map(one).concat()
        + &format!(
            "#[cfg(target_os = \"{other}\")]
            fn helper() -> Result<()> {{ cmd!(\"rsh-no-such-program\").status()?.exit_ok() }}"
        );
    let dir = Dir::new("systems", &src);
    dir.prints(&format!("on-{here}"), here);
    dir.prints("--help", &format!("  on-{here}"));
    let message = format!("`on-{other}` is only for `{other}`");
    dir.refuses(&format!("on-{other}"), &message);
    let check = rsh_run()
        .args(["--check", "../run.rsh"])
        .current_dir(dir.0.join("sub"))
        .output()
        .expect("rsh-run");
    assert!(check.status.success(), "{check:?}");
}

#[test]
fn check_looks_for_all_programs() {
    let dir = Dir::new("check", PROJECT);
    let output = rsh_run()
        .args(["--check", "run.rsh"])
        .current_dir(&dir.0)
        .output()
        .expect("rsh-run");
    assert_eq!(output.status.code(), Some(2));
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("program `rsh-no-such-program` is not installed"));
}
