# bash, fish and rsh

The same things in three shells. In rsh, most of what can fail gives a `Result`, so many of these end with `?`.

## Variables and text

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Set a variable | `name=world` | `set name world` | `let name = "world";` |
| Change it | `i=$((i + 1))` | `set i (math $i + 1)` | `i += 1;` |
| Set one for programs | `export EDITOR=hx` | `set -x EDITOR hx` | `env::set_var("EDITOR", "hx");` |
| Read one, or use another value | `${PORT:-80}` | `set -q PORT; or set PORT 80` | `env::var("PORT").unwrap_or("80")` |
| Use it in text | `"hi $name"` | `"hi $name"` | `"hi {name}"` |
| Calculate | `$((n * 2))` | `(math "$n * 2")` | `n * 2` |
| Length | `${#text}` | `string length $text` | `text.len()` |
| Replace | `${text//a/b}` | `string replace -a a b $text` | `text.replace("a", "b")` |
| Capital letters | `${text^^}` | `string upper $text` | `text.to_uppercase()` |
| Remove an ending | `${file%.txt}` | `string replace -r '\.txt$' '' $file` | `file.strip_suffix(".txt")` |
| Split | `IFS=, read -ra parts <<< "$text"` | `string split , $text` | `text.split(",")` |
| Show | `echo "$text"` | `echo $text` | `print(text);` |
| Show in colour | `printf '\033[31m%s\033[0m\n' "$text"` | `set_color red; echo $text; set_color normal` | `print(style::red(text));` |
| Show an error | `echo "$text" >&2` | `echo $text >&2` | `eprint(text);` |
| Read a line | `read -r line` | `read line` | `io::read_line()?` |
| Ask for text | `read -rp "Name: " name` | `read -P "Name: " name` | `let name = io::input("Name:")?;` |
| Ask yes or no | `read -rp "Go? " a; [[ $a == y ]]` | `read -P "Go? " a; test $a = y` | `io::confirm("Go?")?` |
| Choose one | `select f in *; do break; done` | `ls \| fzf` | `io::choose("File", fs::glob("*")?)?` |

## Lists and maps

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Make one | `items=(a b)` | `set items a b` | `let items = ["a", "b"];` |
| Add to it | `items+=(c)` | `set -a items c` | `items.push("c");` |
| Take one | `${items[0]}` | `$items[1]` | `items[0]` |
| Count | `${#items[@]}` | `count $items` | `items.len()` |
| Pass each as an argument | `git add "${list[@]}"` | `git add $list` | `cmd!("git add {..list}")` |
| Is something in it | `[[ " ${items[*]} " == *" a "* ]]` | `contains a $items` | `items.contains("a")` |
| Make a map | `declare -A ports=([web]=80)` | none | `let ports = HashMap::from([("web", 80)]);` |
| Look something up | `${ports[web]}` | none | `ports.get("web")` |
| Go through a map | `for k in "${!ports[@]}"; do ...; done` | none | `for (name, port) in ports { print("{name} {port}"); }` |

## Conditions and loops

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Compare text | `[[ $name == a ]]` | `test $name = a` | `name == "a"` |
| Compare numbers | `(( n > 3 ))` | `test $n -gt 3` | `n > 3` |
| Decide | `if [[ -z $text ]]; then ...; fi` | `if test -z "$text"; ...; end` | `if text.is_empty() { print("empty"); }` |
| Go through a list | `for x in "${list[@]}"; do ...; done` | `for x in $list; ...; end` | `for x in list { print(x); }` |
| Go through numbers | `for i in {1..3}; do ...; done` | `for i in (seq 3); ...; end` | `for i in 1..4 { print(i); }` |
| Go through lines | `while read -r l; do ...; done < "$file"` | `while read l; ...; end < $file` | `for l in fs::read_to_string(file)?.lines() { print(l); }` |
| Several cases | `case $name in a) ...;; esac` | `switch $name; case a; ...; end` | `match name { "a" => print(1), _ => print(2) }` |
| Repeat while | `while (( i < 3 )); do ...; done` | `while test $i -lt 3; ...; end` | `while i < 3 { i += 1; }` |
| Define a function | `greet() { echo "hi $1"; }` | `function greet; echo hi $argv[1]; end` | `fn greet(who: str) { print("hi {who}"); }` |
| Arguments of the script | `"$@"` | `$argv` | `env::args()` |
| Leave with a status | `exit 2` | `exit 2` | `exit(2);` |

## Programs

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Run one | `make all` | `make all` | `cmd!("make all").status()?.exit_ok()?;` |
| Keep its output | `out=$(date)` | `set out (date)` | `let out = cmd!("date").output()?.stdout.trim_end();` |
| Pass a variable as one argument | `less "$file"` | `less $file` | `cmd!("less {file}")` |
| Stop at the first failure | `set -euo pipefail` | no such option | always, as the check finds each status that nobody looks at |
| Go on after a failure | `make \|\| true` | `make; or true` | `let _status = cmd!("make").status()?;` |
| The exit status | `$?` | `$status` | `cmd!("make").status()?.code()` |
| Pipe | `git log \| wc -l` | `git log \| wc -l` | `cmd!("git log").pipe(cmd!("wc -l"))` |
| Pass text to a program | `tr a-z A-Z <<< "$text"` | `echo $text \| tr a-z A-Z` | `cmd!("tr a-z A-Z").input(text)` |
| Write output to a file | `date > "$file"` | `date > $file` | `cmd!("date").write(file)` |
| Measure how long it takes | `time make` | `time make` | `cmd!("make").output()?.elapsed` |
| Is it installed | `command -v git` | `type -q git` | `program::has("git")` |
| Run in the background | `make &` | `make &` | `let _t = task::spawn(\|\| cmd!("make").status());` |
| Wait for it | `wait` | `wait` | `task::spawn(\|\| cmd!("make").status()).wait()?.exit_ok()?;` |
| Many at once | `xargs -P8 -n1 gzip` | `xargs -P8 -n1 gzip` | `list.par_map(\|f\| cmd!("gzip {f}").status())` |

A `Command` does nothing until `.status()?` or `.output()?` runs it. See [Running programs](programs.md).

## Files and paths

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Join | `"$dir/$name"` | `"$dir/$name"` | `dir / name` |
| The home directory | `~` | `~` | `env::home()` |
| The last part | `basename "$file"` | `path basename $file` | `path(file).file_name()` |
| The directory | `dirname "$file"` | `path dirname $file` | `path(file).parent()` |
| Change the extension | `"${file%.*}.md"` | `path change-extension md $file` | `path(file).with_extension("md")` |
| Follow all links | `realpath "$file"` | `path resolve $file` | `path(file).canonicalize()?` |
| Where a link leads | `readlink "$file"` | `readlink $file` | `path(file).read_link()?` |
| Does it exist | `[[ -e $file ]]` | `test -e $file` | `dir.exists()` |
| Is it a directory | `[[ -d $dir ]]` | `test -d $dir` | `dir.is_dir()` |
| Read a file | `text=$(< "$file")` | `set text (cat $file \| string collect)` | `let text = fs::read_to_string(file)?;` |
| Write a file | `printf %s "$text" > "$file"` | `printf %s $text > $file` | `fs::write(file, text)?;` |
| Files that match | `*.txt` | `*.txt` | `fs::glob("*.txt")?` |
| In all directories | `shopt -s globstar; **/*.txt` | `**.txt` | `fs::glob("**/*.txt")?` |
| Open with its usual program | `xdg-open "$file"` | `open $file` | `os::open(file)?;` |
| Create a directory | `mkdir -p "$dir"` | `mkdir -p $dir` | `fs::create_dir_all(dir)?;` |
| Delete with everything in it | `rm -rf "$dir"` | `rm -rf $dir` | `fs::remove_dir_all(dir)?;` |

## At the prompt

Here you type commands as they are, as in the others.

| To | bash | fish | rsh |
| --- | --- | --- | --- |
| Run a program | `git status` | `git status` | `git status` |
| Run a program, not a built-in | `command ls -Z` | `command ls -Z` | `^ls -Z` |
| Use a variable | `ls "$name"` | `ls $name` | `ls {name}` |
| Use output as an argument | `cd "$(git rev-parse --show-toplevel)"` | `cd (git rev-parse --show-toplevel)` | `cd {cmd!("git rev-parse --show-toplevel").output()?.stdout.trim_end()}` |
| Only if it worked | `make && ./app` | `make && ./app` | `make && ./app` |
| Only if it failed | `make \|\| git status` | `make \|\| git status` | `make \|\| git status` |
| Files that match | `ls *.txt` | `ls *.txt` | `ls *.txt` |
| Hide errors | `make 2>/dev/null` | `make 2>/dev/null` | `make 2>/dev/null` |
| Search in errors too | `make 2>&1 \| grep warn` | `make &\| grep warn` | `make \|& search warn` |
| Everything to a file | `make &> log.txt` | `make &> log.txt` | `make &> log.txt` |
| How long it takes | `time make` | `time make` | `time make` |
| Go back | `cd -` | `cd -` | `cd -` |
| Jump to a directory | with zoxide: `z api` | with zoxide: `z api` | `z api` |
| Search in files | `grep -rn text .` | `grep -rn text .` | `search text .` |
| Run in the background | `make &` | `make &` | `make &` |
| Run a task of the project | `just build` | `just build` | `run build` |
| See what runs there | `jobs` | `jobs` | `tasks` |
| See its output | goes to the screen | goes to the screen | `tasks 1` |
| Stop it | `kill %1` | `kill %1` | `tasks -k 1` |
| Exit status of the last line | `echo $?` | `echo $status` | `shell::status()` |
| Find an earlier line | Ctrl+R | Ctrl+R | Ctrl+R |
| Edit the line in an editor | Ctrl+X Ctrl+E | Alt+E | Alt+E |
| Settings | `~/.bashrc` | `~/.config/fish/config.fish` | ~/.config/rsh/config.rsh |
