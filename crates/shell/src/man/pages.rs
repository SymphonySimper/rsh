//! Reads the two formats of manual pages.

use super::Flag;
use super::usage::arguments;

/// Finds the options described in a page.
pub fn parse(text: &str) -> Vec<Flag> {
    let mut flags: Vec<Flag> = Vec::new();
    // Option names whose description has not started yet.
    let mut names: Vec<String> = Vec::new();
    let mut help = String::new();
    // Whether the next text line is a heading.
    let mut heading = false;

    let mut finish = |names: &mut Vec<String>, help: &mut String| {
        let short = shorten(help);
        for name in names.drain(..) {
            if !flags.iter().any(|flag| flag.name == name) {
                let help = short.clone();
                flags.push(Flag { name, help });
            }
        }
        help.clear();
    };

    for line in text.lines() {
        let line = line.trim_end();
        let Some(request) = line.strip_prefix(['.', '\'']) else {
            let line = plain(line);
            if heading && !line.trim().is_empty() {
                heading = false;
                let found = option_names(&line);
                if !found.is_empty() {
                    if !help.is_empty() {
                        finish(&mut names, &mut help);
                    }
                    names.extend(found);
                    continue;
                }
                if names.is_empty() {
                    continue;
                }
            }
            if !names.is_empty() {
                help.push(' ');
                help.push_str(&line);
            }
            continue;
        };
        let request = request.trim_start();
        let (name, rest) = request.split_once([' ', '\t']).unwrap_or((request, ""));
        match name {
            "TP" | "TQ" | "PP" | "P" | "LP" | "HP" => {
                if !help.trim().is_empty() {
                    finish(&mut names, &mut help);
                }
                heading = true;
            }
            "IP" => {
                let first = arguments(rest).into_iter().next().unwrap_or_default();
                let found = option_names(&plain(&first));
                if found.is_empty() && names.is_empty() {
                    continue;
                }
                if !help.trim().is_empty() || found.is_empty() {
                    finish(&mut names, &mut help);
                }
                names.extend(found);
                heading = false;
            }
            "It" => {
                if !help.trim().is_empty() {
                    finish(&mut names, &mut help);
                }
                names.extend(mdoc_names(rest));
                heading = false;
            }
            "SH" | "SS" | "Sh" | "Ss" | "El" => {
                finish(&mut names, &mut help);
                heading = false;
            }
            // Text in another font.
            "B" | "I" | "BR" | "RB" | "BI" | "IB" | "IR" | "RI" | "SM" | "SB" => {
                let parts: Vec<String> = arguments(rest).iter().map(|a| plain(a)).collect();
                // `BR` and the like join their parts; `B` keeps the spaces.
                let line = parts.join(if name.len() == 2 && name != "SM" {
                    ""
                } else {
                    " "
                });
                let found = if heading {
                    option_names(&line)
                } else {
                    Vec::new()
                };
                if !found.is_empty() {
                    if !help.trim().is_empty() {
                        finish(&mut names, &mut help);
                    }
                    names.extend(found);
                    heading = false;
                } else if !names.is_empty() {
                    heading = false;
                    help.push(' ');
                    help.push_str(&line);
                }
            }
            "Pp" | "Bl" | "Bd" | "Ed" | "RS" | "RE" => {}
            // The words of an mdoc line, such as `.Ar file`.
            _ if name.len() == 2
                && name.starts_with(|c: char| c.is_ascii_uppercase())
                && !names.is_empty() =>
            {
                for word in rest.split_whitespace() {
                    let markup = word.len() == 2
                        && word.starts_with(|c: char| c.is_ascii_uppercase())
                        && word.ends_with(|c: char| c.is_ascii_lowercase());
                    if !markup {
                        let punctuation = matches!(word, "." | "," | ";" | ":" | ")");
                        if !punctuation {
                            help.push(' ');
                        }
                        help.push_str(&plain(word));
                    }
                }
            }
            _ => {}
        }
    }
    finish(&mut names, &mut help);
    flags
}

/// Removes font changes and other escapes.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('f') | Some('F') => match chars.next() {
                Some('(') => {
                    chars.nth(1);
                }
                Some('[') => {
                    chars.by_ref().find(|c| *c == ']');
                }
                _ => {}
            },
            Some('(') => match (chars.next(), chars.next()) {
                (Some('a'), Some('q')) | (Some('c'), Some('q')) => out.push('\''),
                (Some('l' | 'r'), Some('q')) => out.push('"'),
                (Some('e' | 'h'), Some('m' | 'n' | 'y')) => out.push('-'),
                (Some('b'), Some('u')) => out.push('*'),
                _ => {}
            },
            Some('*') => match chars.next() {
                Some('(') => {
                    chars.nth(1);
                }
                Some('[') => {
                    chars.by_ref().find(|c| *c == ']');
                }
                _ => {}
            },
            // Something for the output device, such as a link: `\X'...'`.
            Some('X') => {
                let end = chars.next();
                chars.by_ref().find(|c| Some(*c) == end);
            }
            Some('s') => {
                // A size change: `\s-1`, `\s0`, `\s+2`.
                let mut rest = chars.clone();
                if matches!(rest.next(), Some('-' | '+')) {
                    chars.next();
                }
                chars.next();
            }
            Some('[') => {
                let name: String = chars.by_ref().take_while(|c| *c != ']').collect();
                match name.as_str() {
                    "aq" | "cq" => out.push('\''),
                    "lq" | "rq" => out.push('"'),
                    "en" | "em" | "hy" => out.push('-'),
                    _ => {}
                }
            }
            Some('-') => out.push('-'),
            Some('e') => out.push('\\'),
            Some(' ' | '~' | '0') => out.push(' '),
            Some('"') => break,
            Some('&' | '|' | '^' | '%' | ':' | '/' | ',' | 'c') | None => {}
            Some(c) => out.push(c),
        }
    }
    out
}

/// The options in a heading such as `-o, --output=FILE`.
pub(super) fn option_names(line: &str) -> Vec<String> {
    let line = line.trim();
    if !line.starts_with('-') {
        return Vec::new();
    }
    let mut names = Vec::new();
    for part in line.split([',', '|', ' ', '\t']) {
        // `--color[=WHEN]` and `--[no-]edit`.
        let both = part.strip_prefix("--[no-]");
        let part = both.map_or(part.to_owned(), |rest| format!("--{rest}"));
        let end = part.find(['=', '[', '<', ':', '(', ')', ';', '"', '\'']);
        let name = part[..end.unwrap_or(part.len())].trim_end_matches('.');
        if !is_option(name) {
            continue;
        }
        if both.is_some() {
            names.push(format!("--no-{}", &name[2..]));
        }
        names.push(name.to_owned());
    }
    names
}

fn is_option(name: &str) -> bool {
    let body = name.trim_start_matches('-');
    let dashes = name.len() - body.len();
    (1..=2).contains(&dashes)
        && body.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '?')
        && body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_?+.".contains(c))
        && name.len() < 40
}

/// The options in an mdoc item such as `Fl o , Fl -output Ar file`.
fn mdoc_names(rest: &str) -> Vec<String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let pairs = words.windows(2).filter(|pair| pair[0] == "Fl");
    let names = pairs.map(|pair| format!("-{}", plain(pair[1]).trim_matches(',')));
    names.filter(|name| is_option(name)).collect()
}

/// The first sentence, cut to fit on one line.
pub(super) fn shorten(help: &str) -> String {
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = help
        .match_indices(". ")
        .map(|(at, _)| at)
        .find(|at| !help[..*at].ends_with("e.g") && !help[..*at].ends_with("i.e"));
    let help = help[..end.unwrap_or(help.len())].trim_end_matches('.');
    if help.chars().count() <= 80 {
        return help.to_owned();
    }
    let cut: String = help.chars().take(79).collect();
    let cut = cut
        .rsplit_once(' ')
        .map_or(cut.as_str(), |(start, _)| start);
    format!("{cut}…")
}
