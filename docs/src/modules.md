# Modules

Everything built in that touches files, programs or the system is in a module of `std`. Say which ones a script uses at the top, and write the module before the function:

```rsh
use std::fs;

for file in fs::ls(".")? {
    print("{file.name}: {file.size}");
}
```

So you can always see what is part of rsh, and `read`, `ls` or `spawn` are free for functions of your own.

| Write | To use |
| --- | --- |
| `use std::fs;` | one module |
| `use std::{env, fs};` | several |
| `use std::*;` | all of them |

`use` brings in modules, never single functions. A script that forgets one does not start:

```rsh,refused
fs::remove_file("old.log")?;
```

Only `print`, `eprint`, `exit` and `path` need no module. The prompt has all modules, so you never write `use` there.

## Your own

`mod` puts what belongs together under one name. Only what is `pub` can be used from outside:

```rsh
mod image {
    pub enum Size { Small, Large }

    pub fn tag(name: str, size: Size) -> str {
        "{name}:{suffix(size)}"
    }

    fn suffix(size: Size) -> str {
        match size {
            Size::Small => "slim",
            Size::Large => "full",
        }
    }
}

fn main() {
    print(image::tag("app", image::Size::Small));
}
```
```output
app:slim
```

A module does not see what is around it. As in Rust, `super::name` is something in the module around this one, and `crate::name` something in the script itself, `pub` or not. Each module says itself what it uses of `std`. Unlike in Rust, the fields of a `pub struct` need no `pub`.

### In other files

`mod image;` reads the module from `image.rsh`, or from `image/main.rsh`, next to the script. A module in `image.rsh` that has modules itself finds them in `image/`. Everything else is the same as above.

```text
run.rsh             mod image; pub mod web;
image.rsh
web/main.rsh        mod assets;
web/assets.rsh
```

If the script is a link, as is usual in `~/bin`, this is about the file that it leads to.

The whole script is checked before it starts, with all of its files.

With `pub mod`, the [commands](arguments.md#in-several-files) of a module are also commands of the script.

See [every function](functions.md), or type `help fs` at the prompt.
