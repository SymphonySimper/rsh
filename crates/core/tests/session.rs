//! Lines typed one after another at the prompt.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use rsh_core::{Exit, Failed, Host, Outcome, Session, Step};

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

/// Records commands instead of running them.
#[derive(Default)]
struct Recorder(Vec<Vec<String>>, usize);

impl Host for Recorder {
    fn line(&mut self, steps: &[Step], _: &BTreeMap<String, String>) -> Result<(), Failed> {
        for step in steps {
            let mut words = vec![step.program.clone()];
            words.extend(step.args.iter().cloned());
            self.0.push(words);
        }
        Ok(())
    }

    fn status(
        &mut self,
        steps: &[Step],
        env: &BTreeMap<String, String>,
    ) -> Result<Option<Exit>, Failed> {
        self.line(steps, env).map(|()| None)
    }

    /// Only the second answer is good for anything.
    fn ask(&mut self, _: &str) -> Result<Option<String>, Failed> {
        self.1 += 1;
        let answers = ["maybe", "YES"];
        Ok(answers.get(self.1 - 1).map(|answer| (*answer).to_owned()))
    }

    fn choose(&mut self, _: &str, items: Vec<String>) -> Result<Option<String>, Failed> {
        Ok(items.last().cloned())
    }

    fn disable(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Runs lines and returns what each one printed, or its first error.
fn lines(session: &mut Session, lines: &[&str]) -> Vec<String> {
    let interrupt = Arc::new(AtomicBool::new(false));
    let run = |line: &&str| {
        let out = Output::default();
        let mut host = Recorder::default();
        match session.code(line, Box::new(out.clone()), &mut host, &interrupt) {
            Ok(Outcome::Failed(diag, _)) => format!("failed: {}", diag.message),
            Ok(_) => String::from_utf8_lossy(&std::mem::take(&mut *out.0.lock().expect("output")))
                .trim_end()
                .to_owned(),
            Err(rejected) if rejected.incomplete => "incomplete".to_owned(),
            Err(rejected) => rejected.diags[0].message.clone(),
        }
    };
    lines.iter().map(run).collect()
}

#[track_caller]
fn check(cases: &[(&str, &str)]) {
    let (input, expected): (Vec<&str>, Vec<&str>) = cases.iter().copied().unzip();
    assert_eq!(lines(&mut Session::default(), &input), expected);
}

#[test]
fn keeps_variables() {
    check(&[
        ("let mut l = [1]; let k = 2;", ""),
        ("l.push(k); l", "[1, 2]"),
        ("l.map(|x| x * k)", "[2, 4]"),
        ("l[5]", "failed: no item 5 in a list of 2"),
        ("let l = \"now text\";", ""),
        ("l", "now text"),
        ("k = 3;", "`k` cannot be changed"),
        ("let mut e = [];", "the type of `e` is not known"),
        ("let mut e: List<str> = [];", ""),
        ("e.push(\"a\"); e", "[\"a\"]"),
        ("e.push(1);", "expected `str`, found `int`"),
        (
            "let mut m = HashMap::new();",
            "the type of `m` is not known",
        ),
        ("let mut m = HashMap::from([(\"a\", 1)]);", ""),
        ("m.insert(\"b\", 2); m.len()", "2"),
    ]);
}

#[test]
fn keeps_functions_and_types() {
    check(&[
        ("enum E { A, B(int) }", ""),
        ("let e = E::B(4);", ""),
        ("struct P { x: int }", ""),
        ("let p = P { x: 1 };", ""),
        ("fn f(p: P) -> int { p.x + 1 }", ""),
        ("f(p)", "2"),
        ("fn f(p: P) -> int { p.x + 10 }", ""),
        ("f(p)", "11"),
        ("match e { E::A => 0, E::B(n) => n }", "4"),
        ("p", "P { x: 1 }"),
        ("struct P { y: int }", "type `P` is already defined"),
        ("let g = |x: int| x;", "`g` holds a function"),
    ]);
}

#[test]
fn keeps_values_of_items() {
    check(&[
        (
            "mod m { pub static A: int = { print(\"m\"); 7 }; pub enum E { X } }",
            "",
        ),
        ("m::A", "m\n7"),
        ("let e = m::E::X;", ""),
        ("e", "X"),
        ("m::A", "7"),
        ("static A: int = { print(\"once\"); 1 };", ""),
        ("A", "once\n1"),
        ("A + 1", "2"),
        ("fn f() -> int { A * 10 }", ""),
        ("f()", "10"),
        ("static A: int = \"x\";", "expected `int`, found `str`"),
        ("A", "1"),
        ("static A: int = 5;", ""),
        ("f()", "50"),
        ("static F: fn() -> int = f;", "`F` holds a function"),
    ]);
}

/// A function for each system is kept, and a new one only replaces those that
/// it stands for.
#[test]
fn keeps_functions_for_other_systems() {
    let other = "#[cfg(not(any(target_os = \"linux\", target_os = \"macos\")))]";
    let these = "#[cfg(any(target_os = \"linux\", target_os = \"macos\"))]";
    let both = |text: &str| {
        format!("{other} fn f() -> str {{ \"{text}\" }} {these} fn f() -> str {{ \"{text}\" }}")
    };
    check(&[
        (&both("one"), ""),
        ("fn g() -> str { f() }", ""),
        ("g()", "one"),
        (&both("two"), ""),
        ("g()", "two"),
        ("fn f() -> str { \"all\" }", ""),
        ("g()", "all"),
    ]);
}

#[test]
fn failures_keep_the_old_state() {
    check(&[
        ("let mut l = [[1]];", ""),
        (
            "l[0].push(2); let new = 1; l[9][0] = 1;",
            "failed: no item 9 in a list of 1",
        ),
        ("l", "[[1]]"),
        ("new", "unknown variable `new`"),
        ("[1][3]", "failed: no item 3 in a list of 1"),
        ("let x = \"5\".parse_int();", ""),
        ("x", "5"),
        ("Some(3)", "3"),
    ]);
}

#[test]
fn notices_unfinished_lines() {
    for line in ["if true {", "let x = 1 +", "print(\"a", "f(1,", "cmd!(\"ls"] {
        assert_eq!(
            lines(&mut Session::default(), &[line]),
            ["incomplete"],
            "{line}"
        );
    }
}

#[test]
fn stops_when_interrupted() {
    let mut session = Session::default();
    for line in ["loop {}", "for i in 0..9 {}", "fn f() { f(); } f();"] {
        let mut host = Recorder::default();
        let interrupt = Arc::new(AtomicBool::new(true));
        let result = session.code(line, Box::new(io::sink()), &mut host, &interrupt);
        assert!(matches!(result, Ok(Outcome::Exit(130))), "{line}");
    }
}

#[test]
fn runs_command_lines() {
    let mut session = Session::default();
    lines(&mut session, &["let name = \"a b\"; let n = 2;"]);
    let mut run = |line: &str| {
        let mut host = Recorder::default();
        let interrupt = Arc::new(AtomicBool::new(false));
        let mut start = Some(0);
        while let Some(at) = start {
            let out = Box::new(io::sink());
            match session.command(line, at, out, &mut host, &interrupt) {
                Ok((Outcome::Failed(diag, _), _)) => return Err(diag.message),
                Ok((_, next)) => start = next.map(|(_, at)| at),
                Err(rejected) => return Err(rejected.diags[0].message.clone()),
            }
        }
        Ok(host.0)
    };
    let words = |list: &[&[&str]]| -> Result<Vec<Vec<String>>, String> {
        let owned = |words: &&[&str]| words.iter().map(|w| (*w).to_owned()).collect();
        Ok(list.iter().map(owned).collect())
    };
    assert_eq!(
        run("echo {name} x{n + 1} 'q z'"),
        words(&[&["echo", "a b", "x3", "q z"]])
    );
    assert_eq!(
        run("a && b;c | d"),
        words(&[&["a"], &["b"], &["c"], &["d"]])
    );
    assert_eq!(
        run(r"dir C:\new\x a\ b"),
        words(&[&["dir", r"C:\new\x", "a b"]])
    );
    assert_eq!(
        run("echo f(x) https://a/?b=1"),
        words(&[&["echo", "f(x)", "https://a/?b=1"]])
    );
    let path = ["src", "patterns.rs"].join(std::path::MAIN_SEPARATOR_STR);
    assert_eq!(run("ls src/patt*.rs"), words(&[&["ls", &path]]));
    assert_eq!(run("ls *.nope"), Err("no files match `*.nope`".to_owned()));
    assert_eq!(
        run("a & b"),
        Err("`&` only works at the end of a line".to_owned())
    );
    assert_eq!(run("a )"), Err("unmatched `)`".to_owned()));
    for line in ["a 2>&1 | b", "a > f 2>&1", "a >& f"] {
        let other = run(line).expect_err("refused");
        assert!(
            other.ends_with("&` is from other shells"),
            "{line}: {other}"
        );
    }
    assert_eq!(
        run("a 1> f"),
        Err("only `2>` has a number, for errors".to_owned())
    );
    assert_eq!(
        run("a2>f 2 >f |& b 2>>f&>>f"),
        words(&[&["a2", "2"], &["b"]])
    );
    for line in ["!!", "sudo !!"] {
        let habit = "`!!` is from other shells".to_owned();
        assert_eq!(run(line), Err(habit), "{line}");
    }
    assert_eq!(run("a hi!! '!!'"), words(&[&["a", "hi!!", "!!"]]));
}

#[test]
fn nests_commands_in_arguments() {
    // Inside `{}` the rules are those of a script, and then change back.
    let line = "echo {cmd!(\"printf 'a; b'\").output()?.stdout} (x) ; echo two";
    let commands = Session::split(line).expect("valid");
    assert_eq!(commands.len(), 2);
}

#[test]
fn hands_variables_to_another_session() {
    let mut first = Session::default();
    let out = || Box::new(Output::default());
    let interrupt = Arc::default();
    let code = r#"
        fn twice(n: int) -> int { n * 2 }
        let text = "a \"b\" \\ \{c\}\n\té";
        let list: List<str> = [];
        let maybe = Some(-1.5);
        let place = path("a b/c");
        let numbers = ["1", "-2"];
        let ports = HashMap::from([("web", ["80", "443"])]);
        let odd = HashSet::from([path("x")]);
        struct Point { x: int }
        let work = Point { x: 1 };
    "#;
    let run = |session: &mut Session, code: &str| {
        let result = session.code(code, out(), &mut Recorder::default(), &interrupt);
        assert!(matches!(result, Ok(Outcome::Done)), "{result:?}");
    };
    run(&mut first, code);
    let line = "echo {text} {..list} {maybe.unwrap()} {place} {..numbers} {twice(4)} {..ports.get(\"web\").unwrap()} {odd.len()}";
    first.check(line).expect("valid");
    let source = first.source(line).expect("can be written");
    let mut commands = Vec::new();
    let mut second = Session::default();
    run(&mut second, &source);
    for session in [&mut first, &mut second] {
        let mut recorder = Recorder::default();
        let result = session.command(line, 0, out(), &mut recorder, &interrupt);
        assert!(matches!(result, Ok((Outcome::Done, _))), "{result:?}");
        commands.push(recorder.0);
    }
    assert_eq!(commands[0], commands[1]);
    // Only what the line uses.
    assert!(!first.source("echo hi").expect("nothing").contains("let"));
    assert_eq!(first.source("echo {work.x}"), Err("work".to_owned()));
    assert!(first.check("echo {nothing}").is_err());
}

#[test]
fn asks_the_user() {
    check(&[
        ("io::confirm(\"Go?\").unwrap()", "true"),
        ("io::input(\"Name:\").unwrap()", "maybe"),
        (
            "io::choose(\"Which?\", [1, 22]).unwrap().unwrap() + 1",
            "23",
        ),
        ("let none: List<str> = [];", ""),
        ("io::choose(\"Which?\", none).is_err()", "true"),
        (
            "task::spawn(|| io::confirm(\"Go?\")).wait().is_err()",
            "true",
        ),
        (
            "io::choose(\"Which?\", [|| 1])",
            "`List<fn() -> int>` cannot be shown as text",
        ),
    ]);
}
