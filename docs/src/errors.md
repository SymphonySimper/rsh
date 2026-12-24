# When things fail

What can fail returns a `Result`, and what can be missing an `Option`. The checker refuses a script that ignores a `Result`:

```rsh,refused
use std::fs;

fs::read_to_string("notes.txt")
```

There are three things to do with one.

**Pass it on** with `?`. The function ends, and returns the error. At the top of a script, that ends the script with a message.

```rsh
use std::fs;

fn first_line(file: str) -> Result<str> {
    let text = fs::read_to_string(file).context("looking for the first line")?;
    text.lines().first().ok_or("{file} is empty")
}
```

**Handle it** with `match`, or give another value:

```rsh
use std::env;

let port = env::var("PORT").unwrap_or("8080");
match port.parse_int() {
    Ok(number) => print("port {number}"),
    Err(e) => print("bad port: {e.message}"),
}
```

**Stop** with `unwrap()`, if it cannot fail unless the script is wrong.

An error has a `message` and a `code`. For a program that failed, the code is its exit status. Make your own with `Err("message")`.
