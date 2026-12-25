//! What to say about a command that does not exist.
//!
//! This only uses what is in memory, and starts nothing: the message must not
//! come any later because of it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use rsh_core::closest;

use crate::commands::{COMMANDS, FILES};
use crate::line;
use crate::programs::Programs;

/// How long to look for a directory, which may be on a drive that hangs.
const PATIENCE: Duration = Duration::from_millis(20);

/// What other shells have, and what to use instead.
const OTHERS: [(&str, &str); 15] = [
    (
        ".",
        "put code into `config.rsh`, which is read at the start",
    ),
    (
        "alias",
        "write a `pub fn` in `config.rsh`, which is a command",
    ),
    ("cls", "use `clear`"),
    ("copy", "use `cp`"),
    ("del", "use `rm`"),
    ("dir", "use `ls`"),
    ("echo", "use `print(...)`, or `program <<< {text}`"),
    ("export", "use `env::set_var(\"NAME\", \"value\")`"),
    ("jobs", "use `tasks`"),
    ("la", "use `ls -a`"),
    ("ll", "use `ls -l`"),
    ("move", "use `mv`"),
    ("set", "use `let name = value;`"),
    (
        "source",
        "put code into `config.rsh`, which is read at the start",
    ),
    ("type", "use `which`"),
];

/// What the user may have meant. `used` are earlier lines, and `functions` the
/// commands that they have written themselves.
pub fn hint(
    name: &str,
    args: &[String],
    used: &[String],
    functions: &[String],
    programs: &Programs,
) -> Option<String> {
    if let Some((variable, value)) = name.split_once('=') {
        return Some(match args {
            [] => format!("use `let {variable} = {value:?};`"),
            _ => format!("use `cmd!(\"...\").env({variable:?}, {value:?}).status()?`"),
        });
    }
    if let Some(("=", value)) = args
        .split_first()
        .map(|(sign, value)| (sign.as_str(), value))
    {
        return Some(format!("use `let {name} = {};`", value.join(" ")));
    }
    let set = args.first().and_then(|arg| arg.split_once('='));
    if let ("export", Some((variable, value))) = (name, set) {
        return Some(format!("use `env::set_var({variable:?}, {value:?})`"));
    }
    if let Some((_, instead)) = OTHERS.iter().find(|(other, _)| *other == name) {
        return Some((*instead).to_owned());
    }
    if name.trim_matches('.').is_empty() || is_dir(name) {
        // More dots are more directories in some shells.
        let dir = match name.len() {
            dots @ 3.. if name.trim_matches('.').is_empty() => vec![".."; dots - 1].join("/"),
            _ => name.to_owned(),
        };
        return Some(format!("use `cd {}`", line::escape(&dir, None)));
    }
    let near = similar(name, used, functions, programs)?;
    Some(format!("did you mean `{near}`?"))
}

/// The command most like this one. Those that the user has run before come
/// first, as there are thousands of programs, and most are never used.
fn similar(
    name: &str,
    used: &[String],
    functions: &[String],
    programs: &Programs,
) -> Option<String> {
    let programs = programs.known().unwrap_or_default();
    let own = COMMANDS.iter().chain(&FILES).map(|(own, ..)| *own);
    let own: BTreeSet<&str> = own.chain(functions.iter().map(String::as_str)).collect();
    let exists = |word: &&str| own.contains(word) || programs.contains(*word);
    let used = used.iter().filter_map(|line| line.split(' ').next());
    // Any three letters are close to some program.
    let letters = sorted(name);
    let likely = |other: &&str| name.len() > 3 || sorted(other) == letters;
    let near = closest(name, used.filter(exists))
        .or_else(|| closest(name, own.iter().copied()))
        .or_else(|| closest(name, programs.iter().map(String::as_str).filter(likely)));
    near.map(str::to_owned)
}

fn sorted(text: &str) -> Vec<u8> {
    let mut letters = text.as_bytes().to_vec();
    letters.sort_unstable();
    letters
}

/// Whether this is a directory, if that is known at once.
#[expect(clippy::disallowed_methods, reason = "nobody waits for this thread")]
fn is_dir(name: &str) -> bool {
    let (sender, answer) = channel();
    let name = name.to_owned();
    let look = move || sender.send(Path::new(&name).is_dir());
    let started = std::thread::Builder::new().spawn(look);
    started.is_ok() && answer.recv_timeout(PATIENCE).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(line: &str, used: &[&str]) -> Option<String> {
        let words: Vec<String> = line.split(' ').map(str::to_owned).collect();
        let used: Vec<String> = used.iter().map(|line| (*line).to_owned()).collect();
        let functions = ["greet-all".to_owned()];
        hint(
            &words[0],
            &words[1..],
            &used,
            &functions,
            &Programs::default(),
        )
    }

    #[test]
    fn knows_other_shells() {
        for (line, hint) in [
            ("..", "use `cd ..`"),
            ("...", "use `cd ../..`"),
            ("src", "use `cd src`"),
            ("ll", "use `ls -l`"),
            ("a = 1", "use `let a = 1;`"),
            ("A=b", "use `let A = \"b\";`"),
            ("export A=b", "use `env::set_var(\"A\", \"b\")`"),
            (
                "A=b make",
                "use `cmd!(\"...\").env(\"A\", \"b\").status()?`",
            ),
        ] {
            assert_eq!(ask(line, &[]).as_deref(), Some(hint), "{line}");
        }
        for (other, _) in OTHERS {
            let own = COMMANDS.iter().chain(&FILES);
            assert!(own.into_iter().all(|(name, ..)| *name != other), "{other}");
        }
    }

    #[test]
    fn finds_what_was_meant() {
        let near = |line: &str, used: &[&str]| ask(line, used);
        assert_eq!(
            near("histroy", &[]).as_deref(),
            Some("did you mean `history`?")
        );
        assert_eq!(
            near("gret-all", &[]).as_deref(),
            Some("did you mean `greet-all`?")
        );
        assert_eq!(near("xyzzy", &[]), None);
        // `cp` and `cd` are as close, but only one is in use.
        assert_eq!(
            near("cq", &["cp a b"]).as_deref(),
            Some("did you mean `cp`?")
        );
        assert_eq!(near("cq", &["cd a"]).as_deref(), Some("did you mean `cd`?"));
        // Old mistakes are not worth repeating.
        assert_eq!(near("nopee", &["nope"]), None);
    }
}
