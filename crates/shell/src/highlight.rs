//! Colours for the line while it is typed.
//!
//! This runs for every key, so it only looks at the line and at names that
//! are in memory. What it cannot know, such as whether a file is there, has
//! no colour.

use rsh_core::KEYWORDS;

use crate::complete::WRAPPERS;

/// The style of the text from this place on.
pub type Change = (usize, &'static str);

const PLAIN: &str = "";
const GOOD: &str = "\x1b[32m";
const BAD: &str = "\x1b[31m";
const TEXT: &str = "\x1b[33m";
const SIGN: &str = "\x1b[35m";
const VALUE: &str = "\x1b[36m";
const COMMENT: &str = "\x1b[90m";

/// What is known about the name of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Known {
    Yes,
    /// Others start like this, so it may only be unfinished.
    Start,
    No,
    /// Nobody has looked yet.
    Unsure,
}

/// Colours a line of commands. `ended` if nothing more will be typed.
pub fn commands(line: &str, ended: bool, know: impl Fn(&str, bool) -> Known) -> Vec<Change> {
    let mut out = Changes::default();
    let mut at = 0;
    // Whether the next word is a program, and whether it must be known.
    let (mut program, mut strict) = (true, true);
    while let Some(c) = line[at..].chars().next() {
        let rest = &line[at..];
        if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        }
        let errors = usize::from(rest.starts_with("2>"));
        let signs = rest[errors..].trim_start_matches(['|', '&', ';', '<', '>']);
        let sign = rest.len() - signs.len();
        if sign > 0 {
            out.paint(at..at + sign, SIGN);
            at += sign;
            // What follows `<` and `>` is a file.
            if !rest[..sign].contains(['<', '>']) {
                (program, strict) = (true, true);
            }
            continue;
        }
        let start = at;
        let simple = word(line, &mut at, &mut out);
        if !std::mem::take(&mut program) || !simple {
            continue;
        }
        let external = line[start..at].starts_with('^');
        let name = &line[start + usize::from(external)..at];
        if name.contains(std::path::is_separator) || name.starts_with(['~', '-']) || name.is_empty()
        {
            continue;
        }
        let colour = match know(name, external) {
            Known::Yes => GOOD,
            Known::No if strict => BAD,
            Known::Start if strict && (ended || at < line.len()) => BAD,
            _ => PLAIN,
        };
        if colour != PLAIN {
            out.paint(start..at, colour);
        }
        // `sudo` has programs of its own, and `env` can set a `PATH`.
        program = WRAPPERS.contains(&name);
        strict = name == "time";
    }
    out.0
}

/// Goes to the end of a word, and colours what is quoted or in braces. Returns
/// whether there was nothing like that, so that the word means itself.
fn word(line: &str, at: &mut usize, out: &mut Changes) -> bool {
    let mut simple = true;
    while let Some(c) = line[*at..].chars().next() {
        match c {
            '"' => string(line, at, out),
            '\'' => {
                let len = line[*at + 1..].find('\'').map(|len| len + 2);
                let end = len.map_or(line.len(), |len| *at + len);
                out.paint(*at..end, TEXT);
                *at = end;
            }
            '{' => {
                let end = braces(line, *at);
                out.paint(*at..end, VALUE);
                *at = end;
            }
            '\\' => {
                let next = line[*at + 1..].chars().next();
                *at += 1 + next.map_or(0, char::len_utf8);
            }
            _ if c.is_whitespace() || "|&;<>".contains(c) => break,
            _ => {
                *at += c.len_utf8();
                continue;
            }
        }
        simple = false;
    }
    simple
}

/// Text in quotes, with values in it.
fn string(line: &str, at: &mut usize, out: &mut Changes) {
    let mut start = *at;
    *at += 1;
    while let Some(c) = line[*at..].chars().next() {
        match c {
            '{' if line[*at..].starts_with("{{") => *at += 2,
            '{' => {
                out.paint(start..*at, TEXT);
                let end = braces(line, *at);
                out.paint(*at..end, VALUE);
                (*at, start) = (end, end);
            }
            '\\' => {
                let next = line[*at + 1..].chars().next();
                *at += 1 + next.map_or(0, char::len_utf8);
            }
            '"' => {
                *at += 1;
                break;
            }
            _ => *at += c.len_utf8(),
        }
    }
    out.paint(start..*at, TEXT);
}

/// The end of what is in the braces that open here.
fn braces(line: &str, at: usize) -> usize {
    let mut depth = 0;
    for (offset, c) in line[at..].char_indices() {
        depth += i32::from(c == '{') - i32::from(c == '}');
        if depth == 0 {
            return at + offset + 1;
        }
    }
    line.len()
}

/// Colours code.
pub fn code(line: &str) -> Vec<Change> {
    let mut out = Changes::default();
    let mut at = 0;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    while let Some(c) = line[at..].chars().next() {
        let rest = &line[at..];
        let end = at + rest.find(|c| !is_word(c)).unwrap_or(rest.len());
        if c == '"' {
            string(line, &mut at, &mut out);
        } else if rest.starts_with("//") {
            let end = at + rest.find('\n').unwrap_or(rest.len());
            out.paint(at..end, COMMENT);
            at = end;
        } else if end > at {
            let word = &line[at..end];
            if KEYWORDS.contains(&word) {
                out.paint(at..end, SIGN);
            } else if c.is_ascii_digit() {
                out.paint(at..end, VALUE);
            }
            at = end;
        } else {
            at += c.len_utf8();
        }
    }
    out.0
}

#[derive(Default)]
struct Changes(Vec<Change>);

impl Changes {
    fn paint(&mut self, part: std::ops::Range<usize>, style: &'static str) {
        if part.is_empty() {
            return;
        }
        // What ends right here goes on in another style.
        self.0.pop_if(|(at, _)| *at == part.start);
        self.0.extend([(part.start, style), (part.end, PLAIN)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes each coloured part as `colour(text)`.
    fn show(line: &str, changes: &[Change]) -> String {
        let mut out = String::new();
        for (i, (at, style)) in changes.iter().enumerate() {
            let before = if i == 0 { 0 } else { changes[i - 1].0 };
            if i == 0 {
                out += &line[before..*at];
            }
            let end = changes.get(i + 1).map_or(line.len(), |(end, _)| *end);
            let name = match *style {
                GOOD => "good",
                BAD => "bad",
                TEXT => "text",
                SIGN => "sign",
                VALUE => "value",
                COMMENT => "comment",
                _ => "",
            };
            let text = &line[*at..end];
            out += &match name {
                "" => text.to_owned(),
                name => format!("{name}({text})"),
            };
        }
        if changes.is_empty() {
            line.to_owned()
        } else {
            out
        }
    }

    #[test]
    fn colours_commands() {
        let know = |name: &str, _: bool| match name {
            "git" | "cat" | "sudo" | "time" => Known::Yes,
            "gi" => Known::Start,
            "new" => Known::Unsure,
            _ => Known::No,
        };
        for (line, shown) in [
            ("git log", "good(git) log"),
            // It may still become `git`.
            ("gi", "gi"),
            ("gi ", "bad(gi) "),
            ("gti", "bad(gti)"),
            ("new x", "new x"),
            ("./gti", "./gti"),
            ("^git", "good(^git)"),
            ("cat a|gti", "good(cat) asign(|)bad(gti)"),
            (
                "git && cat > gti",
                "good(git) sign(&&) good(cat) sign(>) gti",
            ),
            ("git 2>x |& git", "good(git) sign(2>)x sign(|&) good(git)"),
            ("sudo gti", "good(sudo) gti"),
            ("time gti", "good(time) bad(gti)"),
            (
                "git \"a {x} b\" 'c",
                "good(git) text(\"a )value({x})text( b\") text('c)",
            ),
            ("git a\\ b{c", "good(git) a\\ bvalue({c)"),
            ("\"git\" é", "text(\"git\") é"),
        ] {
            assert_eq!(show(line, &commands(line, false, know)), shown);
        }
        assert_eq!(show("gi", &commands("gi", true, know)), "bad(gi)");
    }

    #[test]
    fn colours_code() {
        for (line, shown) in [
            ("let x = 1; // é", "sign(let) x = value(1); comment(// é)"),
            (
                "print(\"{{a} {x}\")",
                "print(text(\"{{a} )value({x})text(\"))",
            ),
            ("x1.len()", "x1.len()"),
        ] {
            assert_eq!(show(line, &code(line)), shown);
        }
    }
}
