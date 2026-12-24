# Structs, enums and match

A struct is several named values. An enum is one of several kinds.

```rsh
struct Server { name: str, port: int }
enum State { Running(int), Failed(str), Stopped }

fn describe(state: State) -> str {
    match state {
        State::Running(id) => "running as {id}",
        State::Failed(why) => "failed: {why}",
        State::Stopped => "stopped",
    }
}

let server = Server { name: "api", port: 80 };
print("{server.name} is {describe(State::Running(7))}");
```
```output
api is running as 7
```

A `match` must cover every case. This one is refused before anything runs:

```rsh,refused
let answer: Option<int> = Some(1);
match answer {
    Some(n) => print(n),
}
```

If only one case matters, use `if let`:

```rsh
use std::env;

if let Some(user) = env::get("USER") {
    print("hello {user}");
}
```
