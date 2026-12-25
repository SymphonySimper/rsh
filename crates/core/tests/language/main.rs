//! Runs scripts and compares what they print, or the errors they give.

mod maps;

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use rsh_core::{Outcome, check, check_loose, run};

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

/// Modules only matter to the test for them.
fn with_modules(src: &str) -> String {
    format!("use std::*; {src}")
}

fn execute(src: &str) -> (String, Outcome) {
    let src = &with_modules(src);
    let program = check_loose(src).unwrap_or_else(|diags| {
        let text: String = diags.iter().map(|d| d.render("test", src)).collect();
        panic!("{text}");
    });
    let out = Output::default();
    let args = vec!["one".to_owned(), "two".to_owned()];
    let outcome = run(&program, args, Box::new(out.clone()), false);
    let text = String::from_utf8(std::mem::take(&mut *out.0.lock().expect("output")))
        .expect("output is text");
    (text, outcome)
}

#[track_caller]
fn prints(src: &str, expected: &str) {
    let (text, outcome) = execute(src);
    assert!(matches!(outcome, Outcome::Done), "{outcome:?}");
    assert_eq!(text.trim_end(), expected);
}

/// The script passes its checks but stops with this message.
#[track_caller]
fn fails(src: &str, expected: &str) {
    match execute(src).1 {
        Outcome::Failed(diag, _) => assert_eq!(diag.message, expected),
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// The script is refused with exactly these messages.
#[track_caller]
fn refuses(src: &str, expected: &[&str]) {
    assert_eq!(mistakes(&with_modules(src)), expected);
}

fn mistakes(src: &str) -> Vec<String> {
    let diags = check_loose(src).err().unwrap_or_default();
    diags.into_iter().map(|d| d.message).collect()
}

#[test]
fn modules() {
    for fine in [
        "use std::fs; print(fs::ls(\"/\").is_ok());",
        "use std::{env, fs}; print(env::home() / \"x\"); print(fs::ls(\"/\").is_ok());",
        "use std::*; time::sleep(0.0);",
        // Names of functions and variables are the user's own.
        "use std::fs; fn read(n: int) -> int { n } let fs = 1; print(read(fs)); fs::remove_file(\"x\")?;",
    ] {
        assert_eq!(mistakes(fine), [""; 0], "{fine}");
    }
    let bad = |src, message| assert_eq!(mistakes(src), [message], "{src}");
    // Once for each module.
    bad(
        "fs::remove_file(\"x\")?; fs::remove_file(\"y\")?;",
        "the script does not use the module `fs`",
    );
    bad(
        "use std::fs; fs::raed(\"x\");",
        "`fs` has no function `raed`",
    );
    bad(
        "use std::*; let f = env::current_dir;",
        "`env::current_dir` is a built-in and must be called",
    );
    bad("use std::nope;", "unknown module `nope`");
    bad("nope::x();", "unknown enum or module `nope`");
    bad("use fs;", "unknown library `fs`");
    bad("use std::fs::read;", "`use` brings in whole modules");
    let old = check_loose("spawn(|| 1);").expect_err("it is in a module");
    let help = old[0].help.as_deref();
    assert_eq!(help, Some("it is `task::spawn`, after `use std::task;`"));
}

#[test]
fn arithmetic() {
    prints("print(1 + 2 * 3 - 4 / 2);", "5");
    prints(
        "print(-7 % 3); print(7.5 / 2.5); print(0xff);",
        "-1\n3.0\n255",
    );
    prints("print(-9223372036854775808);", "-9223372036854775808");
    prints(
        "print((1 + 2) * 3); print(2 - -1); print(1_000);",
        "9\n3\n1000",
    );
    fails(
        "let mut x = 9223372036854775807; x += 1;",
        "`9223372036854775807 + 1` does not fit in an `int`",
    );
    fails("let x = 0; print(1 / x);", "cannot divide by zero");
}

#[test]
fn comparisons() {
    for (a, b) in [(1, 2), (2, 2), (3, 2)] {
        // Once with the number built in, once from a variable, and as a jump.
        let src = format!(
            "let a = {a}; let b = {b}; \
             print([a < {b}, a <= {b}, a > {b}, a >= {b}, a == {b}, a != {b}]); \
             print([a < b, a <= b, a > b, a >= b, a == b, a != b]); \
             let mut s = \"\"; \
             if a < {b} {{ s += \"1\"; }} if a <= {b} {{ s += \"2\"; }} \
             if a > {b} {{ s += \"3\"; }} if a >= {b} {{ s += \"4\"; }} \
             if a == {b} {{ s += \"5\"; }} if a != {b} {{ s += \"6\"; }} \
             if a < b {{ s += \"1\"; }} if a <= b {{ s += \"2\"; }} \
             if a > b {{ s += \"3\"; }} if a >= b {{ s += \"4\"; }} \
             if a == b {{ s += \"5\"; }} if a != b {{ s += \"6\"; }} print(s);"
        );
        let list = [a < b, a <= b, a > b, a >= b, a == b, a != b];
        let digits: String = (1..=6)
            .zip(list)
            .filter(|(_, yes)| *yes)
            .map(|(i, _)| i.to_string())
            .collect();
        prints(&src, &format!("{list:?}\n{list:?}\n{digits}{digits}"));
    }
    prints(
        r#"print("a" < "b"); print(1.5 >= 1.5); print([1] == [1]);"#,
        "true\ntrue\ntrue",
    );
}

#[test]
fn logic_stops_early() {
    let src = r#"
        fn say(x: bool) -> bool { print("said {x}"); x }
        print(say(false) && say(true));
        print(say(true) || say(false));
        if say(true) && say(false) || say(true) { print("yes"); }
        let mut a = true; let b = false;
        a = b && a; print(a);
        a = !b || a; print(a);
    "#;
    prints(
        src,
        "said false\nfalse\nsaid true\ntrue\nsaid true\nsaid false\nsaid true\nyes\nfalse\ntrue",
    );
}

#[test]
fn strings() {
    prints(
        r#"let n = 3; print("{n} {"in {n + 1}"} {{x}} \t|");"#,
        "3 in 4 {x} \t|",
    );
    prints(
        r##"print(r"C:\new{x}"); print(r#"say "hi""#);"##,
        "C:\\new{x}\nsay \"hi\"",
    );
    prints(
        r#"print("a,b,,c".split(",")); print(" x ".trim());"#,
        "[\"a\", \"b\", \"\", \"c\"]\nx",
    );
    prints(
        r#"print("héllo".len()); print("ab".repeat(2) + "!");"#,
        "6\nabab!",
    );
    prints(
        r#"print("k=v".find("=").unwrap_or(-1)); print("x".find("y").is_none());"#,
        "1\ntrue",
    );
    fails(
        r#"print("ab".repeat(9223372036854775807));"#,
        "the repeated text is too long",
    );
}

#[test]
fn values_do_not_share_changes() {
    let src = "
        struct Box { items: List<int> }
        let mut a = [1];
        let b = a;
        a.push(2);
        print(\"{a} {b}\");
        let mut x = Box { items: a };
        let y = x;
        x.items.push(3);
        x.items[0] = x.items[1] + x.items.len();
        print(\"{x.items} {y.items} {a}\");
        fn change(mut l: List<int>) -> List<int> { l.push(9); l }
        print(\"{change(a)} {a}\");
    ";
    prints(src, "[1, 2] [1]\n[5, 2, 3] [1, 2] [1, 2]\n[1, 2, 9] [1, 2]");
}

#[test]
fn changes_in_place() {
    let src = "
        struct In { v: List<List<int>> }
        struct Out { a: In, n: int }
        let mut o = Out { a: In { v: [[1], [2]] }, n: 1 };
        o.a.v[o.a.v.len() - 1].push(o.a.v[0][0]);
        o.a.v[0][0] += 5;
        o.n *= 4;
        print(o);
        print(o.a.v[1].pop());
        let last = o.a.v.pop();
        print(o.a.v.len());
    ";
    refuses(src, &["`Option<int>` cannot be shown as text"]);
    let src = src.replace(".pop());", ".pop().unwrap());");
    prints(&src, "Out { a: In { v: [[6], [2, 1]] }, n: 4 }\n1\n1");
}

#[test]
fn loops() {
    prints("for i in 0..3 { print(i); }", "0\n1\n2");
    prints(
        "for i in 3..=3 { print(i); } for i in 3..3 { print(i); }",
        "3",
    );
    prints(
        "let mut l = [1, 2]; for x in l { l.push(x); } print(l);",
        "[1, 2, 1, 2]",
    );
    let src = "
        let mut n = 0;
        for i in 0..10 { if i % 2 == 0 { continue; } if i > 6 { break; } n += i; }
        while n > 5 { n -= 1; if n == 7 { break; } }
        loop { n += 1; if n >= 20 { break; } else { continue; } }
        print(n);
    ";
    prints(src, "20");
    prints(
        "let mut l = [3, 2, 1]; while let Some(x) = l.pop() { print(x); }",
        "1\n2\n3",
    );
}

#[test]
fn matching() {
    let src = r#"
        enum Op { Add(int, int), Neg(int), Nop }
        fn eval(op: Op) -> str {
            match op {
                Op::Add(0, x) | Op::Add(x, 0) => "none",
                Op::Add(a, b) if a == b => "double {a}",
                Op::Add(a, b) => "{a + b}",
                Op::Neg(-1 | 1) => "unit",
                Op::Neg(n) => "{-n}",
                Op::Nop => "nop",
            }
        }
    "#;
    refuses(
        src,
        &[
            "a pattern with `|` cannot name values",
            "a pattern with `|` cannot name values",
        ],
    );
    let src = src.replace(
        "Op::Add(0, x) | Op::Add(x, 0)",
        "Op::Add(0, _) | Op::Add(_, 0)",
    ) + "for op in [Op::Add(0, 4), Op::Add(2, 2), Op::Add(1, 2), Op::Neg(1), Op::Neg(5), Op::Nop] \
           { print(eval(op)); }";
    prints(&src, "none\ndouble 2\n3\nunit\n-5\nnop");
    prints(r#"print(match "b" { "a" => 1, "b" => 2, _ => 3 });"#, "2");
    prints(
        "print(match 100000 { 100000 => true, _ => false });",
        "true",
    );
}

#[test]
fn match_must_cover_everything() {
    let head = "enum E { A, B(bool), C(Option<E>) } fn f(e: E) -> int { match e ";
    let missing = |arms: &str, example: &str| {
        let message = format!("this `match` does not handle `{example}`");
        refuses(&format!("{head}{{ {arms} }} }}"), &[&message]);
    };
    missing("E::A => 1, E::B(_) => 2", "E::C(_)");
    missing("E::A => 1, E::B(true) => 2, E::C(_) => 3", "E::B(false)");
    missing("E::A => 1, E::B(_) => 2, E::C(None) => 3", "E::C(Some(_))");
    missing(
        "E::A | E::B(_) | E::C(None) => 1, E::C(Some(E::A)) => 2, E::C(Some(E::C(_))) => 4",
        "E::C(Some(E::B(_)))",
    );
    refuses(
        "print(match 1 { 1 => 2 });",
        &["this `match` does not handle `_`"],
    );
    refuses(
        "print(match 1 { x if x > 0 => 2 });",
        &["this `match` does not handle `_`"],
    );
}

#[test]
fn closures() {
    prints(
        "let k = 10; let f = |x: int| { let g = |y| x + y + k; g(1) }; print(f(100));",
        "111",
    );
    prints(
        "fn twice(f: fn(int) -> int, x: int) -> int { f(f(x)) } \
            fn inc(x: int) -> int { x + 1 } \
            print(twice(inc, 1)); print(twice(|x| x * x, 3));",
        "3\n81",
    );
    prints(
        "let k = 2; print([1, 2].map(|x| [x].map(|y| y * k)));",
        "[[2], [4]]",
    );
    prints(
        "struct S { n: str, v: int } \
         let l = [S { n: \"b\", v: 1 }, S { n: \"a\", v: 2 }]; \
         print(l.sorted_by(|s| s.n).map(|s| s.v)); print(l.find(|s| s.v == 2).unwrap().n);",
        "[2, 1]\na",
    );
    prints(
        "print([1, 2].any(|x| x > 1)); print([1, 2].all(|x| x > 1));",
        "true\nfalse",
    );
    refuses(
        "let mut n = 0; let f = |x: int| { n += x; };",
        &["a closure cannot change `n`: it has its own copy"],
    );
}

#[test]
fn errors_are_values() {
    let src = r#"
        fn half(n: int) -> Result<int> {
            if n % 2 != 0 { return Err("{n} is odd"); }
            Ok(n / 2)
        }
        fn quarter(n: int) -> Result<int> { half(half(n)?).context("quarter") }
        print(quarter(8)?);
        match quarter(6) { Ok(_) => print("no"), Err(e) => print("{e.message} {e.code}") }
        print(half(3).unwrap_or(0));
        print(half(3).ok().is_none());
        let n = half(5)?;
        print("not reached {n}");
    "#;
    let (text, outcome) = execute(src);
    assert_eq!(text, "2\nquarter: 3 is odd 1\n0\ntrue\n");
    assert!(matches!(outcome, Outcome::Failed(d, 1) if d.message == "5 is odd"));
    fails(
        "let x: Option<int> = None; x.unwrap();",
        "unwrapped a `None`",
    );
    fails("let l = [1]; print(l[1]);", "no item 1 in a list of 1");
    fails("let l = [1]; print(l[-1]);", "no item -1 in a list of 1");
}

#[test]
fn values_for_the_whole_file() {
    prints(
        "static DOUBLE: int = { print(\"once\"); half() * 4 };
        static LIST: List<str> = [\"a\", \"b{DOUBLE}\"];
        static ADD: fn(int) -> int = |x| x + 1;
        fn half() -> int { 21 }
        fn show() { print(DOUBLE); }
        print(\"first\");
        show();
        print(\"{LIST} {LIST[1]} {ADD(1)}\");
        let mut copy = LIST;
        copy.push(\"c\");
        print(LIST.len() + copy.len());",
        "first\nonce\n84\n[\"a\", \"b84\"] b84 2\n5",
    );
    // Tasks share it, also what one of them has computed.
    prints(
        "static A: int = { print(\"a\"); 1 };
        static B: int = { print(\"b\"); 2 };
        print(A);
        let tasks = [1, 2, 3, 4, 5, 6, 7, 8].map(|_x| task::spawn(|| A + B));
        let mut sum = 0;
        for t in tasks { sum += t.wait(); }
        print(sum + B);
        print([1, 2].par_map(|x| x + A));",
        "a\n1\nb\n26\n[2, 3]",
    );
    // Never used, so it never runs.
    prints("static BAD: int = \"x\".parse_int()?; print(1);", "1");
    fails(
        "static BAD: int = \"x\".parse_int()?; fn f() -> int { BAD } f();",
        "`x` is not a whole number",
    );
    let circle = "static A: int = f(); static B: int = A; fn f() -> int { [1].map(|x| x + B)[0] }";
    refuses(circle, &["`A` needs itself", "`B` needs itself"]);
    for (src, message) in [
        ("static A: int = \"x\";", "expected `int`, found `str`"),
        (
            "static A: Result<int> = Ok(1);",
            "a `static` cannot be a `Result`",
        ),
        (
            "static A: int = 1; fn f() { A = 2; }",
            "`A` cannot be changed",
        ),
        (
            "static A: List<int> = []; A.push(1);",
            "`A` cannot be changed",
        ),
        (
            "static A: int = 1; static A: int = 1;",
            "`A` is already defined",
        ),
        ("static f: int = 1; fn f() {}", "`f` is already defined"),
        ("const A: int = 1;", "rsh has no `const`"),
        (
            "fn f() { static A: int = 1; }",
            "`static` is only allowed at the top level",
        ),
    ] {
        refuses(src, &[message]);
    }
}

#[test]
fn modules_of_a_script() {
    let web = "mod web {
        use std::fs;
        pub enum Os { Linux, Other(str) }
        pub struct Page { name: str, os: Os }
        pub static HOME: Page = Page { name: \"home\", os: Os::Linux };
        static LOG: str = \"log\";
        pub fn page(name: str) -> Page {
            private();
            Page { name, os: Os::Other(super::suffix(LOG)) }
        }
        fn private() { print(fs::ls(\"/\").is_ok()); }
        pub mod deep {
            pub fn name(page: super::Page) -> str {
                super::private();
                page.name + crate::suffix(self::end()) + crate::web::LOG
            }
            fn end() -> str { \"!\" }
        }
        mod hidden { pub fn f() {} }
    }
    fn suffix(text: str) -> str { text + \".\" }
    ";
    prints(
        &format!(
            "{web} let page = web::page(\"a\");
            match page.os {{ web::Os::Linux => print(\"linux\"), web::Os::Other(x) => print(x) }}
            print(web::deep::name(page));
            let own: web::Page = web::Page {{ name: \"own\", os: web::Os::Linux }};
            print([own, web::HOME].map(web::deep::name));"
        ),
        "true\nlog.\ntrue\na!.log\ntrue\ntrue\n[\"own!.log\", \"home!.log\"]",
    );
    for (code, message) in [
        ("web::private();", "`web::private` is private"),
        ("print(web::LOG);", "`web::LOG` is private"),
        ("web::hidden::f();", "`web::hidden` is private"),
        ("web::pag(\"\");", "`web` has no `pag`"),
        ("wbe::page(\"\");", "unknown enum or module `wbe`"),
        ("web::HOME.name = \"x\";", "`HOME` cannot be changed"),
        ("let p: web::Pge = 1;", "unknown type `Pge`"),
        ("super::f();", "there is no module around this one"),
        ("print(web::Os::Mac);", "`Os` has no variant `Mac`"),
    ] {
        refuses(&format!("{web} {code}"), &[message]);
    }
    // Each module uses `std` itself.
    let diags = mistakes("use std::fs; mod a { fn f() -> bool { fs::ls(\"/\").is_ok() } }");
    assert_eq!(diags, ["the script does not use the module `fs`"]);
    refuses("mod a { print(1); }", &["code belongs in a function"]);
    refuses("mod a {} mod a {}", &["module `a` is already defined"]);
    refuses("mod fs {}", &["`fs` is a module of `std`"]);
    refuses("mod a;", &["only a file can have modules in other files"]);
    refuses(
        "pub let x = 1;",
        &["expected a definition after `pub`, found `let`"],
    );
}

/// The same function for each system. `SYSTEM` is its name.
fn on_each(function: &str) -> String {
    let one = |system| {
        let function = function.replace("SYSTEM", system);
        format!("#[cfg(target_os = \"{system}\")]\n{function}\n")
    };
    ["linux", "macos", "windows"].map(one).concat()
}

#[test]
fn functions_for_some_systems() {
    let here = std::env::consts::OS;
    let each = on_each("fn f(n: int) -> str { \"SYSTEM {n}\" }");
    prints(&format!("{each} print(f(1));"), &format!("{here} 1"));
    prints(
        &format!("{each} print([1].map(f));"),
        &format!("[\"{here} 1\"]"),
    );
    prints(
        "#[cfg(not(any(target_os = \"windows\", target_os = \"macos\")))]
        fn f() -> bool { true }
        #[cfg(any(target_os = \"windows\", target_os = \"macos\"))]
        fn f() -> bool { true }
        print(f());",
        "true",
    );
    // All of them are checked, wherever this runs.
    let wrong = on_each("fn f() -> int { \"SYSTEM\" }");
    refuses(&wrong, &["expected `int`, found `str`"; 3]);
    // A caller for some systems can call what exists on those.
    let chain = on_each("fn a_SYSTEM() { b_SYSTEM(); }") + &on_each("fn b_SYSTEM() {}");
    prints(&(chain + "print(1);"), "1");
    let linux = "#[cfg(target_os = \"linux\")] fn f() {} ";
    let missing = "`f` does not exist on `macos` and `windows`";
    refuses(&format!("{linux} fn g() {{ f(); }}"), &[missing]);
    refuses(
        &format!("{linux} fn g() {{ [1].map(|_x| f()); }}"),
        &[missing],
    );
    refuses(&format!("{linux} f();"), &[missing]);
    refuses(
        &format!("{linux} #[cfg(not(target_os = \"macos\"))] fn f() {{}}"),
        &["function `f` is already defined for `linux`"],
    );
    refuses(
        &format!("{linux} #[cfg(target_os = \"macos\")] fn f(n: int) {{}}"),
        &["`f` differs between systems"],
    );
    for (attribute, message) in [
        ("cfg(target_os = \"win\")", "unknown system `win`"),
        ("cfg(unix)", "expected a condition, found `unix`"),
        (
            "cfg(target_os = linux)",
            "expected a name in quotes, found `linux`",
        ),
        ("cfg(any())", "this is true on no system"),
        ("test", "unknown attribute"),
    ] {
        refuses(&format!("#[{attribute}] fn f() {{}}"), &[message]);
    }
    refuses(
        "#[cfg(target_os = \"linux\")] struct A { x: int }",
        &["expected a function after `#[cfg(...)]`, found `struct`"],
    );
}

#[test]
fn main_function() {
    prints(
        "fn main() -> Result<()> { print(env::args()); Ok(()) }",
        "[\"one\", \"two\"]",
    );
    assert!(matches!(
        execute("fn main() { exit(4); }").1,
        Outcome::Exit(4)
    ));
    fails("fn main() -> Result<()> { Err(\"no\") }", "no");
    refuses("fn main() -> int { 1 }", &["`main` has the wrong type"]);
    refuses("pub fn f() -> int { 1 }", &["`f` has the wrong type"]);
    let loose = "code belongs in a function";
    refuses("pub fn f() {} print(1);", &[loose]);
    refuses("fn main() {} print(1);", &[loose]);
    refuses(
        "pub fn f() {} fn main(a: int) {}",
        &["`main` takes nothing in a script with commands"],
    );
    // A file always has functions.
    let diags = check("let x = 1; print(x);").expect_err("no function");
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].message, loose);
    assert!(check("fn helper() {}").is_ok());
    refuses(
        "enum E { A(int) } pub fn f(a: E, b: List<bool>, help: bool) {}",
        &[
            "an argument cannot be `E`",
            "an argument cannot be `List<bool>`",
            "`--help` already shows the help: choose another name",
        ],
    );
    refuses(
        "pub fn f(a: List<str>, b: int) {}",
        &["nothing is left for `b`"],
    );
}

#[test]
fn endless_recursion_stops() {
    fails(
        "fn f(n: int) -> int { f(n + 1) + 1 } print(f(0));",
        "too many calls inside each other: does this function ever stop?",
    );
    fails(
        "fn f(n: int) -> int { [n].map(|x| f(x)).len() } print(f(0));",
        "functions are nested too deeply",
    );
}

#[test]
fn refuses_wrong_types() {
    refuses("let x: int = \"a\";", &["expected `int`, found `str`"]);
    refuses("print(1 + \"a\");", &["cannot combine `int` and `str`"]);
    refuses("print(1 + 1.0);", &["cannot combine `int` and `float`"]);
    refuses("if 1 { }", &["expected `bool`, found `int`"]);
    refuses("let l = [1, \"a\"];", &["expected `int`, found `str`"]);
    refuses(
        "fn f(x: int) {} f(\"a\"); f();",
        &[
            "expected `int`, found `str`",
            "`f` takes 1 argument, but got 0",
        ],
    );
    refuses("fn f() -> int { \"a\" }", &["expected `int`, found `str`"]);
    refuses(
        "fn f() -> int { if true { return 1; } }",
        &["expected `int`, found `()`"],
    );
    refuses(
        "let x = if true { 1 } else { \"a\" };",
        &["expected `int`, found `str`"],
    );
    refuses(
        "\"abc\".foo(); [1].join(\",\");",
        &[
            "`str` has no method `foo`",
            "`List<int>` has no method `join`",
        ],
    );
    refuses(
        "struct P { x: int } let p = P { y: 1 };",
        &["`P` is missing `x`", "`P` has no field `y`"],
    );
    refuses(
        "let f = |x| x; print([f] == [f]);",
        &["functions cannot be compared"],
    );
    refuses(
        "let x = Some(Some(1));",
        &["`Option<Option<int>>` is nested, which rsh does not support"],
    );
}

#[test]
fn refuses_unhandled_errors() {
    let message = "this `Result` is not handled: it may be an error";
    refuses("fs::remove_file(\"x\");", &[message]);
    refuses("cmd!(\"true\").status();", &[message]);
    refuses("fn f() { fs::create_dir_all(\"x\"); } f();", &[message]);
    refuses(
        "print(fs::read_to_string(\"x\"));",
        &["`Result<str>` cannot be shown as text"],
    );
    refuses(
        "let n: int = \"5\".parse_int();",
        &["expected `int`, found `Result<int>`"],
    );
    refuses(
        "fn f() -> int { \"5\".parse_int()? }",
        &["`?` on a `Result` cannot return from here"],
    );
}

#[test]
fn refuses_unknown_names() {
    refuses("let name = 1; print(nmae);", &["unknown variable `nmae`"]);
    refuses("prnt(1);", &["unknown function `prnt`"]);
    refuses("let x: Foo = 1;", &["unknown type `Foo`"]);
    refuses(
        "fn f() { print(x); } let x = 1; f();",
        &["unknown variable `x`"],
    );
    refuses("let x = 1; x = 2;", &["`x` cannot be changed"]);
    let diags = check_loose("let name = 1; print(nmae);")
        .err()
        .unwrap_or_default();
    assert_eq!(diags[0].help.as_deref(), Some("did you mean `name`?"));
}

#[test]
fn reports_every_mistake_at_once() {
    refuses(
        "let a: int = \"x\";\nlet b = a + missing;\nprint(b);\nexit(\"no\");",
        &[
            "expected `int`, found `str`",
            "unknown variable `missing`",
            "expected `int`, found `str`",
        ],
    );
}

#[test]
fn syntax_errors() {
    refuses("let x = 1", &["expected `;`, found the end of the script"]);
    refuses("print(\"a);", &["this string is never closed"]);
    refuses("print(\"{}\");", &["`{}` is empty"]);
    refuses("println!(\"a\");", &["rsh has no macros"]);
    refuses("print(1 < 2 < 3);", &["comparisons cannot be chained"]);
    refuses("if true {", &["this `{` is never closed"]);
    refuses("fn f(a: int = 1) {}", &["a parameter has no default value"]);
    let deep = format!("print({}1{});", "(".repeat(5000), ")".repeat(5000));
    refuses(&deep, &["this is nested too deeply"]);
}

#[test]
fn refuses_what_commands_cannot_do() {
    let cases = [
        ("gcc *.o", "`*` does not work in `cmd!`"),
        ("printf $HOME", "`$` does not work in `cmd!`"),
        ("ls ~/x", "`~` does not work in `cmd!`"),
        ("make 2> log", "`>` does not work in `cmd!`"),
        ("a || b", "`|` does not work in `cmd!`"),
        (
            "git commit -m \\\"x\\\"",
            "`\"` does not group words in `cmd!`",
        ),
        ("echo 'x", "this quote is never closed"),
        ("  ", "there is no program in this"),
        ("docker ps --format {{json}}", "braces here hold a value"),
        ("awk {0}", "this is just `0`"),
        (
            "git add a{..[\"x\"]}",
            "`{..list}` must be an argument on its own",
        ),
        ("git add {[\"x\"]}", "a list is not one argument"),
        (
            "cat {cmd!(\"ls\")}",
            "`ls` is a command of the shell, not for scripts",
        ),
        (
            "sort {cmd!(\"git log\")}",
            "`Command` cannot be an argument",
        ),
    ];
    for (text, message) in cases {
        let src = format!("cmd!(\"{text}\").status()?.exit_ok()?;");
        let src = &with_modules(&src);
        let diags = check_loose(src).expect_err(text);
        let found = diags.iter().any(|diag| diag.message == message);
        assert!(found, "{text}: {diags:?}");
    }
    refuses(
        "let text = \"make\"; cmd!(text).status()?.exit_ok()?;",
        &["`cmd!` needs its text in place"],
    );
    refuses("cmd!(\"make", &["this text is never closed"]);
    refuses(
        "cmd!(\"a\").write(\"x\").pipe(cmd!(\"b\").input(\"y\")).status()?.exit_ok()?;",
        &[
            "nothing is left for the pipe: the output goes to a file",
            "this program already reads from the pipe",
        ],
    );
}

#[test]
fn refuses_to_ignore_a_program() {
    refuses("cmd!(\"make\");", &["this command never runs"]);
    refuses(
        "cmd!(\"make\").env(\"A\", \"b\");",
        &["this command never runs"],
    );
    refuses(
        "cmd!(\"make\").status()?;",
        &["nobody looks at this `ExitStatus`"],
    );
    refuses(
        "cmd!(\"make\").output()?;",
        &["nobody looks at the status in this `Output`"],
    );
    refuses("cmd!(\"make\").output()?.exit_ok()?;", &[]);
    refuses(
        "fn f() -> Result<()> { cmd!(\"make\").status() } f()?;",
        &["expected `Result<()>`, found `Result<ExitStatus>`"],
    );
    refuses(
        "print(cmd!(\"make\"));",
        &["`Command` cannot be shown as text"],
    );
    // A name that only starts the same way.
    refuses("let cmd = 1; print(cmd != 2);", &[]);
}

/// What a program wrote.
#[cfg(unix)]
const READ: &str = "fn read(c: Command) -> Result<str> { Ok(c.output()?.exit_ok()?.stdout) }";

#[cfg(unix)]
#[test]
fn commands() {
    let reads = |command: &str, expected: &str| {
        prints(&format!("{READ} print(read({command})?);"), expected);
    };
    prints(
        r#"let x = "a b; $c"; print(cmd!("printf '[%s]' {x} pre-{x} 'as {x}'").output()?.stdout);"#,
        "[a b; $c][pre-a b; $c][as {x}]",
    );
    reads(r#"cmd!("printf '[%s]' {..["a", "b c"]} ''")"#, "[a][b c][]");
    reads(r##"cmd!(r#"printf '"%s"\n' {"x" + "y"}"#)"##, "\"xy\"");
    reads(r#"cmd!("printf 'b\na\n'").pipe(cmd!("sort"))"#, "a\nb");
    reads(r#"cmd!("yes").pipe(cmd!("head -n 1"))"#, "y");
    reads(
        r#"cmd!("sh -c 'echo $A$B'").env("A", "1").env("B", "2")"#,
        "12",
    );
    reads(r#"cmd!("sh -c pwd").current_dir("/")"#, "/");
    fails(
        r#"cmd!("false").pipe(cmd!("true")).status()?.exit_ok()?;"#,
        "`false` failed with status 1",
    );
    fails(
        "cmd!(\"sh -c 'kill -9 $$'\").status()?.exit_ok()?;",
        "`sh` was stopped by signal 9",
    );
    fails(
        "cmd!(\"rsh-no-such-program\").status()?.exit_ok()?;",
        "program `rsh-no-such-program` not found",
    );
    fails(
        "cmd!(\"sh -c 'echo no such branch >&2; exit 3'\").output()?.exit_ok()?;",
        "`sh` failed with status 3: no such branch",
    );
    prints(
        r#"env::set_var("RSH_X", "v"); print(cmd!("sh -c 'echo $RSH_X'").output()?.stdout);"#,
        "v",
    );
}

#[cfg(unix)]
#[test]
fn how_programs_end() {
    prints(
        r#"let status = cmd!("sh -c 'exit 7'").status()?;
        print(status);
        print(status.success());
        print(status.code() == Some(7));
        match status.exit_ok() { Ok(_) => print(0), Err(e) => print(e.code) }
        print(cmd!("true").status()?.code() == Some(0));
        print(cmd!("sh -c 'kill -9 $$'").status()?.code().is_none());
        let both = cmd!("sh -c 'echo out; echo err >&2; exit 2'").output()?;
        print("{both.stdout.trim()} {both.stderr.trim()} {both.status}");"#,
        "exit status: 7\nfalse\ntrue\n7\ntrue\ntrue\nout err exit status: 2",
    );
    // More than fits in a pipe, from both at once and from several programs.
    prints(
        r#"let make = "yes 0123456789 | head -c 300000 | tee /dev/stderr";
        let one = cmd!("sh -c {make}").output()?;
        print("{one.stdout.len()} {one.stderr.len()}");
        let two = cmd!("sh -c {make}").pipe(cmd!("sh -c {"tee /dev/stderr"}")).output()?;
        print("{two.stdout.len()} {two.stderr.len()}");"#,
        "300000 300000\n300000 600000",
    );
    prints(
        r#"let c = cmd!("sh -c 'echo $A'"); let with = c.env("A", "x");
        print("[{c.output()?.stdout.trim()}] [{with.output()?.stdout.trim()}]");
        let work = task::spawn(|| with.output()); print(work.wait()?.stdout);"#,
        "[] [x]\nx",
    );
}

#[cfg(unix)]
#[test]
fn text_for_programs() {
    prints(
        "print(cmd!(\"tr ab xy\").input(\"b a\").output()?.stdout);",
        "y x",
    );
    let large = "let t = \"0123456789\".repeat(50000);
        print(cmd!(\"wc -c\").input(t).output()?.stdout.trim());";
    prints(large, "500000");
    // One that does not read it all.
    prints(
        "cmd!(\"true\").input(\"x\".repeat(500000)).status()?.exit_ok()?;",
        "",
    );
    let file = std::env::temp_dir().join(format!("rsh-out-{}", std::process::id()));
    let src = format!(
        "let file = path(\"{}\");
        cmd!(\"printf one\").pipe(cmd!(\"tr o 0\")).write(file).status()?.exit_ok()?;
        cmd!(\"printf two\").append(file).status()?.exit_ok()?;
        print(fs::read_to_string(file)?);
        fs::remove_file(file)?;",
        file.display()
    );
    prints(&src, "0netwo");
}

#[test]
fn keeps_the_shell_module_out() {
    refuses(
        "print(shell::path());",
        &["the module `shell` is not for scripts"],
    );
}

#[test]
fn keeps_shell_commands_out() {
    refuses(
        "let _a = [cmd!(\"cp a b\"), cmd!(\"git log\").pipe(cmd!(\"cat\"))];",
        &[
            "`cp` is a command of the shell, not for scripts",
            "`cat` is a command of the shell, not for scripts",
        ],
    );
    // With `^` it is the program.
    refuses("let _a = [cmd!(\"^cp a b\"), cmd!(\"^cat\")];", &[]);
}

#[test]
fn files() {
    let dir = std::env::temp_dir().join(format!("rsh-test-{}", std::process::id()));
    let src = format!(
        r##"
        let dir = r#"{}"#;
        fs::create_dir_all("{{dir}}/sub/deep")?;
        env::set_current_dir(dir)?;
        fs::write("a.txt", "one\n")?;
        fs::append("a.txt", "two\n")?;
        print(fs::read_to_string("a.txt")?.lines());
        print(fs::copy("a.txt", "sub").is_err());
        print(fs::copy("a.txt", "sub/a.txt")?);
        fs::rename("a.txt", "b.txt")?;
        print(fs::copy("b.txt", "b.txt").is_err());
        for e in fs::ls(".")? {{ print("{{e.name}} {{e.is_dir}}"); }}
        print(fs::glob("**/*.txt")?.len());
        print(fs::remove_file("sub").is_err() && fs::remove_dir_all("b.txt").is_err());
        fs::copy_dir_all("sub", "more")?;
        fs::rename("more", "sub/more")?;
        print(path("sub/more/a.txt").is_file() && fs::copy_dir_all("sub", "sub/deep").is_err());
        env::set_current_dir("..")?;
        fs::remove_dir_all(dir)?;
        print(path(dir).exists());
        print(fs::read_to_string("nope").is_err());
        "##,
        dir.display()
    );
    prints(
        &src,
        "[\"one\", \"two\"]\ntrue\n8\ntrue\nb.txt false\nsub true\n2\ntrue\ntrue\nfalse\ntrue",
    );
}

#[test]
fn paths() {
    prints(
        r#"
        let file = path("src//lib/") / "main.rs";
        print(file.to_unix());
        print([file.file_name(), file.file_stem(), file.extension()] == [Some("main.rs"), Some("main"), Some("rs")]);
        print(file.with_extension("txt").with_file_name("a.md").to_unix());
        print(file.components());
        print(file.to_windows());
        print(file.starts_with("src"));
        if let Some(dir) = file.parent() { print(dir.relative_to("src/x")?.to_unix()); }
        print((path("a") / ".." / "b").normalize());
        let text: str = file;
        print(text.len());
        print(path("con.txt").check_portable().is_err());
        let all = ["b", "a"].map(|name| path(name));
        print(all.sorted().join(","));
        fn show(p: path) -> str { "<{p}>" }
        print(show(path("x")));
        "#,
        "src/lib/main.rs\ntrue\nsrc/lib/a.md\n[\"src\", \"lib\", \"main.rs\"]\n\
         src\\lib\\main.rs\ntrue\n../lib\nb\n15\ntrue\na,b\n<x>",
    );
    fails(
        "let name = \"\"; fs::remove_dir_all(path(\"a\") / name)?;",
        "a path cannot be empty",
    );
    fails(
        "let x = \"/b\"; print(path(\"a\") / x);",
        "`/b` starts at the root, so nothing can be before it",
    );
}

#[test]
fn path_mistakes() {
    refuses("print(path(\"\"));", &["a path cannot be empty"]);
    refuses("print(path(\"~/x\"));", &["`~` is only a name here"]);
    refuses(
        "print(path(\"a\") / \"/b\");",
        &["a path that starts at the root cannot be joined to another"],
    );
    refuses(
        "let p: path = \"a\"; print(p);",
        &["expected `path`, found `str`"],
    );
    refuses(
        "print(path(\"a\") + \"b\");",
        &["cannot combine `path` and `str`"],
    );
    refuses(
        "print(path(\"a\").ends_with(\"b\"));",
        &["`path` has no method `ends_with`"],
    );
    refuses(
        "print(\"a\" / \"b\");",
        &["`str` values cannot be combined like this"],
    );
}

#[test]
#[cfg(unix)]
fn links() {
    let dir = std::env::temp_dir().join(format!("rsh-links-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("directory");
    let src = r#"
        let dir = path("DIR").canonicalize()?;
        fs::write(dir / "real.txt", "12345")?;
        let link = dir / "link";
        fs::symlink("real.txt", link)?;
        fs::symlink("gone", dir / "broken")?;
        print(link.is_symlink() && link.is_file() && link.size()? == 5);
        print(link.read_link()?);
        print(link.canonicalize()? == dir / "real.txt");
        print(link.absolute()? == link);
        let broken = dir / "broken";
        print(broken.is_symlink() && !broken.exists() && broken.canonicalize().is_err());
        for entry in fs::ls(dir)? { print(entry.path.relative_to(dir)?); }
        print(cmd!("printf %s {dir / "real.txt"}").output()?.stdout == (dir / "real.txt").to_str());
        fs::remove_dir_all(dir)?;
    "#;
    prints(
        &src.replace("DIR", dir.to_str().expect("text")),
        "true\nreal.txt\ntrue\ntrue\ntrue\nbroken\nlink\nreal.txt\ntrue",
    );
}

#[test]
fn measures_time() {
    prints(
        r#"
        let start = Instant::now();
        time::sleep(0.02);
        let took: Duration = start.elapsed();
        print(took.as_millis() >= 20 && took.as_secs_f64() < 10.0);
        // A later look sees more, and they compare.
        print(start.elapsed() > took && took == took);
        let slow = cmd!("sh -c 'sleep 0.03; echo x'").output()?;
        let fast = cmd!("true").output()?;
        print(slow.elapsed.as_millis() >= 30);
        print([slow, fast].sorted_by(|o| o.elapsed).map(|o| o.stdout.trim()));
        // Tasks get copies of both.
        print(task::spawn(|| start.elapsed() > took).wait());
        "#,
        "true\ntrue\ntrue\n[\"\", \"x\"]\ntrue",
    );
    refuses(
        "print(\"{Instant::now()}\");",
        &["`Instant` cannot be shown as text"],
    );
    refuses(
        "struct Duration { n: int }",
        &["type `Duration` is already defined"],
    );
}

#[test]
fn tasks() {
    prints(
        r#"
        struct Page { name: str, words: List<int> }
        let base = 10;
        let task = task::spawn(|| Page { name: "a", words: [base, 2] });
        let other = task::spawn(|| { time::sleep(0.02); Some("x") });
        print(task.wait());
        print(task.wait().words.len());
        print(other.wait() == Some("x") && other.is_done());
        // Tasks change copies.
        let mut list = [1];
        let grown = task::spawn(|| { let mut mine = list; mine.push(2); mine.len() });
        list.push(5);
        list.push(6);
        print("{grown.wait()} {list.len()}");
        // Several at once, in order.
        print([5, 3, 1].par_map(|n| { time::sleep(n.to_float() / 200.0); n * base }));
        let failed = task::spawn(|| cmd!("false").status());
        print(!failed.wait()?.success());
        fn twice(x: int) -> int { x * 2 }
        print([1, 2].par_map(twice));
        "#,
        "Page { name: \"a\", words: [10, 2] }\n2\ntrue\n2 3\n[50, 30, 10]\ntrue\n[2, 4]",
    );
}

#[test]
fn tasks_that_fail() {
    // Nobody asked, but a failure is never lost.
    fails(
        "fn f() -> Result<()> { Err(\"broken\") } let _t = task::spawn(f);",
        "broken",
    );
    fails(
        "let t = task::spawn(|| 1 / [0][0]); print(t.wait());",
        "cannot divide by zero",
    );
    fails(
        "print([1, 0, 2].par_map(|n| 10 / n));",
        "cannot divide by zero",
    );
    fails(
        "fn f() -> Result<()> { env::set_current_dir(\"/\")?; Ok(()) } task::spawn(f).wait()?;",
        "a task cannot change the directory, as all share it",
    );
    refuses(
        "let t = task::spawn(|| 1); print(\"{t}\");",
        &["`Task<int>` cannot be shown as text"],
    );
}

#[test]
fn tasks_run_at_the_same_time() {
    let start = std::time::Instant::now();
    prints(
        "let ts = [1, 2, 3, 4].map(|n| task::spawn(|| { time::sleep(0.2); n })); for t in ts { print(t.wait()); }",
        "1\n2\n3\n4",
    );
    assert!(start.elapsed().as_millis() < 600, "{:?}", start.elapsed());
}

#[test]
fn tasks_print_whole_lines() {
    let src =
        "for _i in 0..8 { let _t = task::spawn(|| for n in 0..500 { print(\"line {n} end\"); }); }";
    let (text, outcome) = execute(src);
    assert!(matches!(outcome, Outcome::Done), "{outcome:?}");
    assert_eq!(text.lines().count(), 4000);
    assert!(
        text.lines()
            .all(|l| l.starts_with("line ") && l.ends_with(" end"))
    );
}

#[test]
fn the_computer() {
    let here = std::env::consts::OS;
    prints(
        "print(os::name());
        print(os::hostname() != \"\" && os::user() != \"\" && !os::hostname().contains(\"\\n\"));
        print(os::distro().is_some() == (os::name() == \"linux\"));
        let _version: Option<str> = os::version();
        print(env::config_dir().is_absolute());",
        &format!("{here}\ntrue\ntrue\ntrue"),
    );
    prints("print(env::rsh_version());", env!("CARGO_PKG_VERSION"));
}
