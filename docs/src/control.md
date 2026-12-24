# Conditions, loops and functions

`if`, `match` and blocks are expressions: they have a value.

```rsh
let size = 700;
let kind = if size > 500 { "large" } else { "small" };
print(kind);

for i in 0..3 {
    if i == 1 { continue; }
    print(i);
}
for word in ["a", "b"] {
    print(word);
}

let mut left = 3;
while left > 0 {
    left -= 1;
}
```
```output
large
0
2
a
b
```

`loop` goes on until `break`.

A function says which types it takes and returns. Its last expression is the result.

```rsh
fn area(width: int, height: int) -> int {
    width * height
}

let double = |x: int| x * 2;
print(area(double(2), 3));
```
```output
12
```

`|x| ...` is a function without a name, which can use the variables around it. Types can be left out where they are clear:

```rsh
print([3, 1, 2].filter(|n| n > 1).sorted());
```
```output
[2, 3]
```

Each call gives all arguments. For one that is optional, use an `Option`:

```rsh
fn greet(name: str, greeting: Option<str>) {
    print("{greeting.unwrap_or("Hello")}, {name}!");
}

greet("Ada", None);
greet("Linus", Some("Hi"));
```
```output
Hello, Ada!
Hi, Linus!
```

All code of a script is in functions, and `main` runs when it starts. It is `fn main() -> Result<()>` if it uses `?`, and can also [take arguments](arguments.md):

```rsh
use std::fs;

fn main() -> Result<()> {
    print("{fs::ls(".")?.len()} files");
    Ok(())
}
```

Only what you type at the prompt, or after `rsh-run -c`, needs no function. The shorter examples on these pages leave it out too.
