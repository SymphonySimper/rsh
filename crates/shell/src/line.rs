//! Tells code from commands, and finds the word being typed.

const KEYWORDS: [&str; 13] = [
    "use", "pub", "let", "static", "mod", "fn", "struct", "enum", "if", "match", "for", "while",
    "loop",
];
/// What can follow a variable, with a space around it.
const OPERATORS: [&str; 18] = [
    "=", "+=", "-=", "*=", "/=", "%=", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "%",
    "&&",
];

/// Whether a line is code, such as `let x = 1;`, and not a command to run.
pub fn is_code(line: &str, is_variable: impl Fn(&str) -> bool) -> bool {
    let line = line.trim_start();
    let end = line.find(|c: char| !c.is_alphanumeric() && c != '_');
    let (word, rest) = line.split_at(end.unwrap_or(line.len()));
    if word.is_empty() {
        if let Some(text) = line.strip_prefix('"') {
            // `"text".len()` is code, but `"my program" x` is a command.
            let after = text.split_once('"').map(|(_, after)| after);
            return after.is_some_and(|after| after.is_empty() || after.starts_with('.'));
        }
        // `!!` alone is a habit from other shells, which a command explains.
        let habit = line.split_whitespace().next() == Some("!!");
        return !habit && line.starts_with(['(', '[', '{', '!'])
            || ["//", "/*", "#["]
                .iter()
                .any(|start| line.starts_with(start))
            || line.strip_prefix('-').is_some_and(starts_number);
    }
    if starts_number(word) {
        // Not `7z x file`.
        return word.chars().all(|c| c.is_ascii_digit() || c == '_');
    }
    let ends = rest.is_empty() || rest.starts_with(char::is_whitespace);
    if KEYWORDS.contains(&word) && (ends || rest.starts_with(['{', ';', '('])) {
        return true;
    }
    if rest.starts_with('(') || rest.starts_with("::") || word == "cmd" && rest.starts_with('!') {
        return true;
    }
    if !is_variable(word) {
        return false;
    }
    let next = rest.split_whitespace().next().unwrap_or_default();
    rest.trim().is_empty() || rest.starts_with(['.', '[', ';']) || OPERATORS.contains(&next)
}

fn starts_number(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
}

/// The command around the cursor, as far as it has been typed.
#[derive(Debug, Default, PartialEq)]
pub struct Partial {
    /// The finished words before the one being typed.
    pub words: Vec<String>,
    /// The word being typed, without quotes and escapes.
    pub word: String,
    /// Where that word starts in the line.
    pub start: usize,
    pub quote: Option<char>,
    /// `^` before the program: not a command of the shell. It is in no word.
    pub external: bool,
    /// The word names a file to read or write.
    pub redirect: bool,
    /// The cursor is in `{...}`, which starts here.
    pub code: Option<usize>,
}

pub fn partial(line: &str) -> Partial {
    let mut now = Partial::default();
    // Whether a word has started, as `""` is one too.
    let mut any = false;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c == '{' && now.quote != Some('\'') {
            let mut depth = 1;
            now.code = Some(at + 1);
            for (end, c) in chars.by_ref() {
                depth += i32::from(c == '{') - i32::from(c == '}');
                if depth == 0 {
                    now.word.push_str(&line[at..=end]);
                    now.code = None;
                    break;
                }
            }
            any = true;
            continue;
        }
        if let Some(quote) = now.quote {
            match c {
                _ if c == quote => now.quote = None,
                '\\' if quote == '"' => now.word.extend(chars.next().map(|(_, c)| c)),
                _ => now.word.push(c),
            }
            continue;
        }
        if c == '^' && !any && now.words.is_empty() && !now.external {
            now.external = true;
            now.start = at + 1;
            continue;
        }
        let ends = c.is_whitespace()
            || "|<>;".contains(c)
            || line[at..].starts_with("&&")
            || line[at..].starts_with("&>");
        if !ends {
            any = true;
            match c {
                '"' | '\'' => now.quote = Some(c),
                '\\' => match chars.next_if(|(_, next)| is_special(*next)) {
                    Some((_, next)) => now.word.push(next),
                    None => now.word.push(c),
                },
                _ => now.word.push(c),
            }
            continue;
        }
        let word = std::mem::take(&mut now.word);
        // A file to read or write is not an argument.
        let errors = c == '>' && line[..at].ends_with('2') && word == "2";
        if std::mem::take(&mut any) && !std::mem::take(&mut now.redirect) && !errors {
            now.words.push(word);
        }
        match c {
            '<' | '>' => now.redirect = true,
            '&' if line[at..].starts_with("&>") => {
                now.redirect = true;
                chars.next();
            }
            '|' | ';' | '&' => {
                now = Partial::default();
                // The second character of `&&`, `||` and `|&`.
                chars.next_if(|(_, next)| "&|".contains(*next));
            }
            _ => {}
        }
        now.start = chars.peek().map_or(line.len(), |(next, _)| *next);
    }
    now
}

/// The line without the `&` at its end that runs it in the background.
pub fn in_background(line: &str) -> Option<&str> {
    let rest = line.trim_end().strip_suffix('&')?;
    let command = rest.trim_end();
    let now = partial(rest);
    let real = command.len() < rest.len() && now.quote.is_none() && now.code.is_none();
    (real && !command.is_empty()).then_some(command)
}

/// Where the command after `time` starts, if one starts at `start`. An option
/// is for the program of that name.
pub fn timed(line: &str, start: usize) -> Option<usize> {
    let rest = line[start..].trim_start().strip_prefix("time")?;
    let command = rest.trim_start();
    let real = command.len() < rest.len() && !command.starts_with(['-', '|', '&', ';', '<', '>']);
    (real && !command.is_empty()).then_some(line.len() - command.len())
}

/// Characters that need a `\` before them outside quotes.
fn is_special(c: char) -> bool {
    c.is_whitespace() || "\"'{}()|<>*$&;`~".contains(c)
}

/// Writes text so that it is read back as the same single word.
pub fn escape(text: &str, quote: Option<char>) -> String {
    let mut out = String::from_iter(quote);
    for (at, c) in text.char_indices() {
        let escape = match quote {
            None => is_special(c) && !(c == '~' && at == 0),
            Some('"') => "\"{}\\".contains(c),
            Some(_) => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_to_time() {
        assert_eq!(timed("time  make", 0), Some(6));
        assert_eq!(timed("a; time b", 2), Some(8));
        for line in ["time", "time ", "time -p a", "time | a", "timer a", "make"] {
            assert_eq!(timed(line, 0), None, "{line}");
        }
    }

    #[test]
    fn tells_code_from_commands() {
        let is_code = |line| is_code(line, |name| name == "x" || name == "ls");
        for line in [
            "let y = 1;",
            "x",
            "x + 1",
            "x.len()",
            "x = 2;",
            "f(1)",
            "1 + 2",
            "-4",
            "\"a\".len()",
            "cmd!(\"ls\").status()?",
            "if x { }",
            "E::A",
            "[1, 2]",
            "loop { }",
            "// note",
            "!!x",
            "#[cfg(any())] fn f() {}",
        ] {
            assert!(is_code(line), "{line}");
        }
        for line in [
            "ls -la",
            "y",
            "git status",
            "7z x a",
            "./run",
            "\"my program\" a",
            "ls src",
            "a.exe",
            "~/bin/x",
            "let-go",
            "false || x",
            "-x",
            "/bin/ls",
            "!!",
            "!! x",
        ] {
            assert!(!is_code(line), "{line}");
        }
    }

    #[test]
    fn finds_background_lines() {
        assert_eq!(in_background("make && ./a & "), Some("make && ./a"));
        for line in [
            "make",
            "make &&",
            "echo a&",
            "&",
            " &",
            "echo 'a &",
            "echo {a &",
        ] {
            assert_eq!(in_background(line), None, "{line}");
        }
    }

    #[test]
    fn finds_the_word_being_typed() {
        let check = |line: &str, words: &[&str], word: &str, start: usize| {
            let found = partial(line);
            assert_eq!(
                (found.words, found.word, found.start),
                (
                    words.iter().map(|w| w.to_string()).collect(),
                    word.to_owned(),
                    start
                ),
                "{line}"
            );
        };
        check("git com", &["git"], "com", 4);
        check("a | b x", &["b"], "x", 6);
        check("a && b;c ", &["c"], "", 9);
        check("cat my\\ fi", &["cat"], "my fi", 4);
        check("cat \"my fi", &["cat"], "my fi", 4);
        check("a > out b", &["a"], "b", 8);
        check("echo {x} é", &["echo", "{x}"], "é", 9);
        check(r"dir C:\new", &["dir"], r"C:\new", 4);
        check("a | ^ls -", &["ls"], "-", 8);
        check("^gi", &[], "gi", 1);
        check("git show HEAD^", &["git", "show"], "HEAD^", 9);
        assert!(partial("a | ^ls -").external && !partial("^a | ls").external);
        assert!(partial("a > o").redirect);
        assert_eq!(partial("echo a{x.le").code, Some(7));
    }

    #[test]
    fn escapes_can_be_read_back() {
        for text in ["my file", "a{b}'\"", "~x", r"a\b"] {
            for quote in [None, Some('"')] {
                let line = escape(text, quote);
                assert_eq!(partial(&line).word, text, "{line}");
            }
        }
    }
}
