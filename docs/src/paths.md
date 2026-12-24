# Paths

Paths have a type of their own. Write them with `/` on every system, and join them with `/`:

```rsh
use std::{env, fs};

let config = env::home() / ".config" / "app" / "settings.toml";
if !config.exists() {
    if let Some(dir) = config.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(config, "theme = \"light\"\n")?;
}
```

A path can be used wherever text can: as an argument, in `"{config}"`, or in a function that takes a `str`. The other way needs `path(text)`, which is where it is checked.

## What cannot go wrong

In other shells, `rm -rf "$dir/$name"` deletes the whole directory if `name` is empty. Here, joining an empty part stops the script, and so does joining a part that starts at the root:

```rsh,refused
use std::env;

let cache = env::home() / ".cache" / "";
```

`~` only means the home directory in commands. In code, the checker points you to `env::home()`.

## Links

Questions such as `exists`, `is_file` and `size` follow links. For the link itself, use `is_symlink` and `read_link`.

| To get | Use | Follows links |
| --- | --- | --- |
| A full path | `p.absolute()?` | no |
| The real place | `p.canonicalize()?` | yes |
| Where one link leads | `p.read_link()?` | one step |
| A path without `.` and `..` | `p.normalize()` | no, only looks at the text |

`fs::symlink(target, link)` makes one.

## Between systems

```rsh
let p = path("docs/guide.md");
print(p.to_windows());
print(p.with_extension("html").to_unix());
```
```output
docs\guide.md
docs/guide.html
```

`to_unix()` is for things that always use `/`, such as URLs and configuration files. `check_portable()` finds names that another system would refuse.

See [every method of a path](methods.md#paths).
