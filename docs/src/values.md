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
| `Option<T>` | `Some(value)` or `None` |
| `Result<T>` | `Ok(value)` or `Err(error)` |
| `Task<T>` | [Work in the background](tasks.md) |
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
