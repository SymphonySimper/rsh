#!/usr/bin/env rsh-run
// A tour.
use std::env;
use std::fs;

struct Release { name: str, size: int, tags: List<str> }
enum Shape { Circle(float), Rect(float, float), Empty }

fn area(s: Shape) -> float {
    match s {
        Shape::Circle(r) => 3.14 * r * r,
        Shape::Rect(w, h) => w * h,
        Shape::Empty => 0.0,
    }
}

fn first_word(text: str) -> Option<str> {
    let word = text.split(" ").first()?;
    if word.is_empty() { None } else { Some(word) }
}

fn load(path: str) -> Result<int> {
    let text = fs::read_to_string(path).context("loading config")?;
    Ok(text.trim().parse_int()?)
}

fn fib(n: int) -> int { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }

fn main() -> Result<()> {
    print("fib {fib(20)}");
    print(area(Shape::Rect(2.0, 3.5)));
    print([Shape::Circle(1.0), Shape::Empty]);
    print(first_word("hello world").unwrap_or("?"));
    let mut r = Release { name: "v1", size: 3.kb(), tags: [] };
    r.tags.push("a");
    r.tags.push("b{1 + 1}");
    r.size += 1;
    print(r);
    let mut grid = [[1, 2], [3, 4]];
    grid[1][0] = 9;
    grid[0].push(grid[1].len());
    print(grid);
    let offset = 10;
    print([3, 1, 2].map(|x| x + offset).sorted().filter(|x| x > 11));
    match load("/nope") {
        Ok(n) => print(n),
        Err(e) => print("failed: {e.message} ({e.code})"),
    }
    let name = "two words; $(rm)";
    cmd!("printf '<%s>\n' {name} {..["x", "y z"]} 'lit*' {env::home() / "q"}").status()?.exit_ok()?;
    let up = cmd!("tr a-z A-Z").input(name).output()?.exit_ok()?.stdout;
    print("got {up}");
    if let Some(rest) = up.strip_prefix("TWO ") { print(rest); }
    let code = cmd!("sh -c 'exit 3'").status()?.code().unwrap_or(1);
    print("code {code}");
    let mut i = 0;
    while true { i += 1; if i % 2 == 0 { continue; } if i > 6 { break; } print(i); }
    for e in fs::ls("crates")? { print("{e.name} {e.is_dir}"); }
    print(fs::glob("crates/**/*.toml")?);
    print("{{braces}} {"nested {1 + 2}"}");
    let f = |a: int, b: int| a * b;
    print(f(6, 7));
    Ok(())
}
