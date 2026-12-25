# Values and variables

```rsh
let name = "world";
let mut count = 1;
count += 1;
print("hello {name}, {count + 1} times");
```
```output
hello world, 3 times
```

`{...}` in text is any expression. Write `{{` and `}}` for the braces themselves, and `r"..."` for text where nothing is special.

Only variables with `mut` can change. The type of a variable is what it starts with, and never changes. You can also write it: `let sizes: List<int> = [];`.

| Type | Values |
| --- | --- |
| `int` | Whole numbers, such as `42` |
| `float` | Numbers with a fraction, such as `0.5` |
| `bool` | `true` and `false` |
| `str` | Text |
| `path` | [Paths](paths.md) |
| `List<T>` | Several values of one type |
| [`HashMap<K, V>`](#maps-and-sets) | Values that are found by a key |
| [`HashSet<T>`](#maps-and-sets) | Values that are there once |
| `Option<T>` | `Some(value)` or `None` |
| `Result<T>` | `Ok(value)` or `Err(error)` |
| `Duration`, `Instant` | [How long something took](programs.md#how-long-it-took), and a moment to measure from |
| `Task<T>` | [Work in the background](async.md) |
| `fn(T) -> U` | A function |

Numbers are never converted silently: use `.to_float()`, `.to_int()`, or `.parse_int()` for text.

Assigning copies, so changing one variable never changes another:

```rsh
let a = [1, 2];
let mut b = a;
b.push(3);
print("{a} {b}");
```
```output
[1, 2] [1, 2, 3]
```

A list is not actually copied until it changes, so this is cheap.

## Maps and sets

A `HashMap` finds a value by its key, and works as in Rust. It needs no `use`:

```rsh
let mut ports = HashMap::from([("web", 80), ("db", 5432)]);
ports.insert("cache", 6379);
for (name, port) in ports {
    print("{name} is on {port}");
}
match ports.get("mail") {
    Some(port) => print("mail is on {port}"),
    None => print("there is no mail"),
}
```

The keys have no particular order. For one, sort them: `for name in ports.keys().sorted()`.

To count things, start from 0 where nothing is there yet:

```rsh
use std::fs;

let mut found = HashMap::new();
for file in fs::glob("**/*")? {
    let kind = file.extension().unwrap_or("none");
    found.insert(kind, found.get(kind).unwrap_or(0) + 1);
}
```

A `HashSet` holds each value once, and compares with others:

```rsh
let wanted = HashSet::from(["git", "just", "tmux"]);
let there = wanted.to_list().filter(|name| name != "just");
let missing = wanted.difference(HashSet::from(there));
print(missing);
```
```output
{"just"}
```

Keys can be text, paths, `int`, `bool`, and structs, enums and lists of these. A `float` cannot be one. Everything that they can do is in [Methods](methods.md).

## For the whole file

A `static` is there for all functions of the file:

```rsh
use std::env;

static CACHE: path = env::home() / ".cache" / "my-tool";
static COMMIT: str = cmd!("git rev-parse HEAD").output()?.exit_ok()?.stdout.trim_end();

/// Build it
pub fn build() -> Result<()> {
    cmd!("docker build --tag {"app:{COMMIT}"} .").status()?.exit_ok()
}

/// Where it keeps its files
pub fn cache() {
    print(CACHE);
}
```

Its value is computed when it is first used, and only once. So `cache` above never runs `git`, and neither does `--help`. If it fails, the script stops with that error. It always needs a type, and never changes.
