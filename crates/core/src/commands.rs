//! Starts other programs.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};

use crate::ast::Redirect;
use crate::bytecode::{CommandPlan, PlanPart, StagePlan};
use crate::value::Value;

/// A message and an exit status.
type Failed = (String, i32);

/// Runs programs joined by pipes. Fails if any of them does.
pub fn run(
    plan: &CommandPlan,
    args: &[Value],
    env: &BTreeMap<String, String>,
) -> Result<String, Failed> {
    let mut children: Vec<(String, Child)> = Vec::with_capacity(plan.stages.len());
    let result = start(plan, args, env, &mut children);

    // Wait for whatever started, even if a later program did not.
    let mut failed = None;
    let last = children.len().saturating_sub(1);
    let complete = children.len() == plan.stages.len();
    for (i, (name, child)) in children.iter_mut().enumerate() {
        match child.wait() {
            Ok(status) => {
                // `yes | head` stops `yes` early, which is not a failure.
                let early = !(complete && i == last) && stopped_by_pipe(status);
                if !status.success() && !early {
                    failed = Some(describe(name, status));
                }
            }
            Err(e) => failed = Some((format!("cannot wait for `{name}`: {e}"), 1)),
        }
    }
    let mut text = result?;
    if let Some(failed) = failed {
        return Err(failed);
    }
    text.truncate(text.trim_end_matches(['\n', '\r']).len());
    Ok(text)
}

fn start(
    plan: &CommandPlan,
    args: &[Value],
    env: &BTreeMap<String, String>,
    children: &mut Vec<(String, Child)>,
) -> Result<String, Failed> {
    let mut input = None;
    let count = plan.stages.len();
    for (i, stage) in plan.stages.iter().enumerate() {
        let (name, mut command) = prepare(stage, args)?;
        command.envs(env);
        if let Some(output) = input.take() {
            command.stdin(Stdio::from(output));
        }
        if i + 1 < count || plan.capture {
            command.stdout(Stdio::piped());
        }
        for (kind, word) in &stage.redirects {
            let path = build(word, args)?;
            let opened = match kind {
                Redirect::Read => File::open(&path),
                Redirect::Write => File::create(&path),
                Redirect::Append => OpenOptions::new().append(true).create(true).open(&path),
            };
            let file = opened.map_err(|e| (format!("cannot open `{path}`: {}", reason(&e)), 1))?;
            if *kind == Redirect::Read {
                command.stdin(file);
            } else {
                command.stdout(file);
            }
        }
        let mut child = command.spawn().map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                (format!("program `{name}` not found"), 127)
            } else {
                (format!("cannot run `{name}`: {}", reason(&e)), 126)
            }
        })?;
        input = child.stdout.take();
        children.push((name, child));
    }
    let mut text = Vec::new();
    if let Some(mut output) = input {
        output
            .read_to_end(&mut text)
            .map_err(|e| (format!("cannot read output: {e}"), 1))?;
    }
    String::from_utf8(text).map_err(|_| ("the output is not valid text".to_owned(), 1))
}

fn prepare(stage: &StagePlan, args: &[Value]) -> Result<(String, Command), Failed> {
    let mut words = Vec::with_capacity(stage.words.len());
    for word in &stage.words {
        if let [PlanPart::Splice(arg)] = word.as_slice() {
            if let Value::List(items) = &args[*arg as usize] {
                for item in items.iter() {
                    words.push(text(item));
                }
            }
        } else {
            words.push(build(word, args)?);
        }
    }
    let mut words = words.into_iter();
    let name = words
        .next()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| ("there is no program to run".to_owned(), 127))?;
    let mut command = Command::new(&name);
    command.args(words);
    Ok((name, command))
}

fn build(word: &[PlanPart], args: &[Value]) -> Result<String, Failed> {
    let mut out = String::new();
    for part in word {
        match part {
            PlanPart::Text(text) => out.push_str(text),
            PlanPart::Arg(arg) | PlanPart::Splice(arg) => out.push_str(&text(&args[*arg as usize])),
            PlanPart::Home => {
                let home = std::env::home_dir().ok_or(("there is no home directory".into(), 1))?;
                out.push_str(&home.to_string_lossy());
            }
        }
    }
    Ok(out)
}

fn text(value: &Value) -> String {
    let mut out = String::new();
    // Arguments are never structs or enums, so there are no names to look up.
    value.show(&[], &mut out);
    out
}

/// An I/O error without the `(os error 2)` at the end.
pub fn reason(error: &std::io::Error) -> String {
    let text = error.to_string();
    let end = text.find(" (os error").unwrap_or(text.len());
    let mut text = text[..end].to_owned();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_lowercase();
    }
    text
}

fn describe(name: &str, status: ExitStatus) -> Failed {
    match status.code() {
        Some(code) => (format!("`{name}` failed with status {code}"), code),
        None => {
            let signal = signal(status).unwrap_or(0);
            (
                format!("`{name}` was stopped by signal {signal}"),
                128 + signal,
            )
        }
    }
}

#[cfg(unix)]
fn signal(status: ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

#[cfg(not(unix))]
fn signal(_: ExitStatus) -> Option<i32> {
    None
}

fn stopped_by_pipe(status: ExitStatus) -> bool {
    const SIGPIPE: i32 = 13;
    signal(status) == Some(SIGPIPE)
}

/// Finds a program the way running it would, without starting it.
pub fn find_program(name: &str, path: Option<&str>) -> Option<PathBuf> {
    if name.contains(std::path::is_separator) {
        return is_program(Path::new(name)).then(|| name.into());
    }
    let path = match path {
        Some(path) => path.into(),
        None => std::env::var_os("PATH")?,
    };
    std::env::split_paths(&path).find_map(|dir| {
        let file = dir.join(name);
        if cfg!(windows) && file.extension().is_none() {
            let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE".to_owned());
            return extensions
                .split(';')
                .map(|ext| dir.join(format!("{name}{ext}")))
                .find(|file| is_program(file));
        }
        is_program(&file).then_some(file)
    })
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}
