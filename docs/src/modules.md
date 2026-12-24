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
fs::rm("old.log")?;
```

Only `print`, `eprint`, `exit` and `path` need no module. The prompt and `config.rsh` have all modules, so you never write `use` there.

See [every function](functions.md), or type `help fs` at the prompt.
