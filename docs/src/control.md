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

A parameter can have a default, for calls that leave it out. It is a plain value, and parameters without one come first:

```rsh
fn greet(name: str, greeting: str = "Hello", times: int = 1) {
    for _i in 0..times {
        print("{greeting}, {name}!");
    }
}

greet("Ada");
greet("Linus", "Hi", 2);
```
```output
Hello, Ada!
Hi, Linus!
Hi, Linus!
```

A script is either plain statements, or has `fn main()`, or `fn main() -> Result<()>` if it uses `?`. `main` can also [take arguments](arguments.md).
