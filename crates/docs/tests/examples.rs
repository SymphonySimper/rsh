//! Checks every example in the documentation, and runs those with output.

#![expect(clippy::disallowed_methods, reason = "nobody waits for a test")]

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use rsh_core::reference::groups;
use rsh_core::{Outcome, Session, check, check_config, check_loose, run};

#[derive(Clone, Default)]
struct Output(Arc<Mutex<Vec<u8>>>);

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("output").extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn pages() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/src");
    let files = fs::read_dir(dir).expect("the pages").flatten();
    // Written from the comments, which are checked themselves.
    let generated = ["commands.md", "functions.md", "methods.md"];
    let files = files.filter(|file| {
        let name = file.file_name().to_string_lossy().into_owned();
        name.ends_with(".md") && !generated.contains(&name.as_str())
    });
    files
        .map(|file| {
            let text = fs::read_to_string(file.path()).expect("a page");
            (file.file_name().to_string_lossy().into_owned(), text)
        })
        .collect()
}

/// The blocks of a page: what kind each is, and the text in it.
fn blocks(page: &str) -> Vec<(&str, String)> {
    let mut found = Vec::new();
    let mut open: Option<(&str, String)> = None;
    for line in page.lines() {
        match (&mut open, line.strip_prefix("```")) {
            (None, Some(kind)) => open = Some((kind, String::new())),
            (Some(_), Some(_)) => found.extend(open.take()),
            (Some((_, text)), None) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, None) => {}
        }
    }
    found
}

/// The prompt has every module, and one that scripts lack.
fn mistakes(name: &str, src: &str) -> String {
    let diags = if src.contains("shell::") && src.contains("fn main()") {
        check_config(src).err()
    } else if name == "shell.md" || src.contains("shell::") {
        let result = Session::default().check_code(src);
        result.err().map(|rejected| rejected.diags)
    } else {
        check_loose(src).err()
    };
    let diags = diags.unwrap_or_default();
    diags.iter().map(|d| d.render("example", src)).collect()
}

#[test]
fn examples_are_right() {
    let items = groups().flat_map(|g| g.items.iter().map(move |i| (g, i)));
    let items = items.map(|(g, i)| (format!("{}.{}", g.owner, i.name), i.text()));
    let mut count = 0;
    for (name, text) in pages().into_iter().chain(items) {
        let blocks = blocks(&text);
        for (at, (kind, src)) in blocks.iter().enumerate() {
            match *kind {
                "rsh" => assert_eq!(mistakes(&name, src), "", "in {name}"),
                "rsh,refused" => assert_ne!(mistakes(&name, src), "", "in {name}:\n{src}"),
                _ => continue,
            }
            count += 1;
            let Some(("output", wanted)) = blocks.get(at + 1) else {
                continue;
            };
            let program = check_loose(src).expect("checked above");
            let out = Output::default();
            let outcome = run(&program, Vec::new(), Box::new(out.clone()), false);
            assert!(
                matches!(outcome, Outcome::Done),
                "in {name}: {outcome:?}\n{src}"
            );
            let bytes = std::mem::take(&mut *out.0.lock().expect("output"));
            let shown = String::from_utf8(bytes).expect("text");
            assert_eq!(&shown, wanted, "in {name}:\n{src}");
        }
    }
    assert!(count > 40, "only {count} examples were found");
}

/// The scripts that do something. Their programs need not be installed.
#[test]
fn scripts_are_right() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let files = fs::read_dir(dir).expect("the examples").flatten();
    let mut count = 0;
    for file in files {
        let name = file.path().display().to_string();
        let text = fs::read_to_string(file.path()).expect("a script");
        let diags = check(&text).err().unwrap_or_default();
        let shown: String = diags.iter().map(|d| d.render(&name, &text)).collect();
        assert_eq!(shown, "");
        count += 1;
    }
    assert!(count > 4, "only {count} scripts were found");
}

/// What the snippets in the cheat sheet use.
const BEFORE: &str = r#"
    use std::*;
    let name = "a"; let file = "b"; let dir = path("c"); let list = ["x"];
    let text = "t"; let n = 1; let mut i = 0; let mut items = [""];
    let ports = HashMap::from([("web", 80)]);
    i += 1; items.push(text); print("{name}{file}{dir}{list}{n}{i}{items}{ports}");
"#;

#[test]
fn cheat_sheet_is_right() {
    let pages = pages();
    let (_, page) = pages
        .iter()
        .find(|(name, _)| name == "cheat-sheet.md")
        .expect("the page");
    let mut at_prompt = false;
    let mut count = 0;
    for line in page.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            at_prompt = title.starts_with("At the prompt");
        }
        // A `|` in a cell is written `\|`.
        let line = line.replace("\\|", "\0");
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let [_, _, _, _, rsh, _] = cells.as_slice() else {
            assert!(!line.starts_with('|'), "wrong number of cells: {line}");
            continue;
        };
        for code in rsh.replace('\0', "|").split('`').skip(1).step_by(2) {
            count += 1;
            if at_prompt {
                // The shell takes the `&` off before `core` sees the line.
                let line = code.strip_suffix(" &").unwrap_or(code);
                let command = Session::split(line).is_ok();
                assert!(
                    command || mistakes("", &format!("{code};")).is_empty(),
                    "{code}"
                );
                continue;
            }
            let alone = mistakes("", &format!("{BEFORE}{code}"));
            let ended = mistakes("", &format!("{BEFORE}{code};"));
            // A command that is still to be run.
            let kept = mistakes("", &format!("{BEFORE}let _c = {code};"));
            let right = [&alone, &ended, &kept].iter().any(|m| m.is_empty());
            assert!(right, "{code}\n{ended}");
        }
    }
    assert!(count > 60, "only {count} snippets were found");
}
