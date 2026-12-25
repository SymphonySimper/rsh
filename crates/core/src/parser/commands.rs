//! Commands typed at the prompt.

use crate::ast::{Command, Redirect, Stage, StrPart, Stream, Word, WordPart};
use crate::diag::{Diag, Span};
use crate::lexer::{Lexer, Tok, Token};

use super::cmd::whole_splice;
use super::{PResult, Parser};

impl<'s> Parser<'s> {
    /// Reads one command, up to what joins it to the next.
    fn command(&mut self) -> PResult<Command<'s>> {
        let mut stages = Vec::new();
        let mut stage = Stage::default();
        loop {
            while self.lexer.peek().is_some_and(char::is_whitespace) {
                self.lexer.pos += 1;
            }
            let start = self.lexer.pos;
            let rest = self.lexer.rest();
            let here = Span::new(start, start + 1);
            let Some(c) = rest.chars().next() else {
                if stage.words.is_empty() {
                    return Err(Diag::new(here, "expected a program here").incomplete());
                }
                stages.push(stage);
                return Ok(Command { stages });
            };
            let link = [
                ("&&", Link::IfDone),
                ("||", Link::IfFailed),
                (";", Link::Always),
            ];
            let link = link.into_iter().find(|(text, _)| rest.starts_with(text));
            if let Some((text, link)) = link {
                if stage.words.is_empty() {
                    let message = format!("expected a program before `{text}`");
                    return Err(Diag::new(here, message));
                }
                stages.push(stage);
                let next = start + text.len();
                let more = !self.lexer.src[next..].trim().is_empty();
                if !more && link != Link::Always {
                    return Err(Diag::new(here, "expected a program after this").incomplete());
                }
                self.link = more.then_some((link, next));
                return Ok(Command { stages });
            }
            match c {
                ')' => return Err(Diag::new(here, "unmatched `)`").help("quote it: `')'`")),
                '|' => {
                    self.lexer.pos += 1;
                    if stage.words.is_empty() {
                        return Err(Diag::new(here, "expected a program before `|`"));
                    }
                    if self.lexer.peek() == Some('&') {
                        self.lexer.pos += 1;
                        stage.pipes_errors = true;
                    }
                    stages.push(std::mem::take(&mut stage));
                }
                _ if let Some((sign, kind)) = redirect(rest) => {
                    self.lexer.pos += sign.len();
                    if self.lexer.peek() == Some('&') {
                        return Err(Diag::new(here, format!("`{sign}&` is from other shells"))
                            .help("use `|&` to pipe errors too, or `&>` to write them to the same file"));
                    }
                    while self.lexer.peek() == Some(' ') {
                        self.lexer.pos += 1;
                    }
                    let word = self.word()?;
                    if word.parts.is_empty() {
                        return Err(Diag::new(here, "expected a file or text after this"));
                    }
                    stage.redirects.push((kind, word));
                }
                '^' if stage.words.is_empty() && !stage.external => {
                    self.lexer.pos += 1;
                    let next = self.lexer.peek();
                    if next.is_none_or(|c| c.is_whitespace() || "|<>;&".contains(c)) {
                        return Err(Diag::new(here, "expected a program right after `^`"));
                    }
                    stage.external = true;
                }
                _ => {
                    let word = self.word()?;
                    stage.words.push(word);
                }
            }
        }
    }

    fn word(&mut self) -> PResult<Word<'s>> {
        let start = self.lexer.pos;
        let mut parts = Vec::new();
        let mut text = String::new();
        // An empty `""` is still an argument.
        let mut quoted = false;
        let mut star = None;
        // `f(x)` in a word is just text.
        let mut open = 0;
        while let Some(c) = self.lexer.peek() {
            let at = self.lexer.pos;
            let here = Span::new(at, at + c.len_utf8());
            if c == '(' {
                open += 1;
            }
            let ends = match c {
                _ if redirect(self.lexer.rest())
                    .is_some_and(|(sign, _)| !sign.starts_with('2')) =>
                {
                    true
                }
                ')' if open > 0 => {
                    open -= 1;
                    false
                }
                ')' | '|' => true,
                ';' => true,
                '&' => self.lexer.rest().starts_with("&&"),
                _ => c.is_whitespace(),
            };
            if ends {
                break;
            }
            self.lexer.pos += c.len_utf8();
            match c {
                '"' => {
                    quoted = true;
                    for part in self.string_parts()? {
                        match part {
                            StrPart::Text(more) => text.push_str(&more),
                            StrPart::Expr(expr) => {
                                if !text.is_empty() {
                                    parts.push(WordPart::Text(std::mem::take(&mut text)));
                                }
                                parts.push(WordPart::Expr(expr));
                            }
                        }
                    }
                }
                '\'' => {
                    quoted = true;
                    let rest = self.lexer.rest();
                    let Some(len) = rest.find('\'') else {
                        return Err(Diag::new(here, "this quote is never closed"));
                    };
                    text.push_str(&rest[..len]);
                    self.lexer.pos += len + 1;
                }
                '\\' => {
                    // Only before something special, so that `C:\\dir` works.
                    match self.lexer.peek() {
                        Some(next) if next.is_whitespace() || "\"'{}()|<>*$&;`~".contains(next) => {
                            self.lexer.pos += next.len_utf8();
                            text.push(next);
                        }
                        _ => text.push(c),
                    }
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(WordPart::Text(std::mem::take(&mut text)));
                    }
                    if self.lexer.rest().starts_with("..") {
                        self.lexer.pos += 2;
                        parts.push(WordPart::Splice(self.interpolation()?));
                    } else {
                        parts.push(WordPart::Expr(self.interpolation()?));
                    }
                }
                '~' if at == start
                    && self
                        .lexer
                        .peek()
                        .is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '\\' | ')')) =>
                {
                    parts.push(WordPart::Home);
                }
                '*' => {
                    star = Some(here);
                    text.push(c);
                }
                '$' if self.lexer.peek() == Some('(') => {
                    return Err(Diag::new(here, "`$(...)` is from other shells").help(
                        "use the output of a program with `{cmd!(\"...\").output()?.stdout.trim()}`",
                    ));
                }
                '$' => {
                    return Err(Diag::new(here, "`$` does not work here")
                        .help("use `{name}` for a variable, or quote it: `'$'`"));
                }
                '&' => {
                    return Err(Diag::new(here, "`&` only works at the end of a line")
                        .help("it runs the whole line in the background, after a space; quote it in an argument: `'&'`"));
                }
                '`' => {
                    return Err(Diag::new(here, "a backtick does not work here")
                        .help("quote it if it is part of an argument"));
                }
                _ => text.push(c),
            }
        }
        let span = Span::new(start, self.lexer.pos);
        let numbered = !quoted && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if numbered && parts.is_empty() && matches!(self.lexer.peek(), Some('<' | '>')) {
            return Err(Diag::new(span, "only `2>` has a number, for errors")
                .help("add a space if this is an argument"));
        }
        if !quoted && self.lexer.src[span.start as usize..].starts_with("!!") && text == "!!" {
            return Err(Diag::new(span, "`!!` is from other shells")
                .help("press Up for the last line, or quote it: `'!!'`"));
        }
        if !text.is_empty() || (quoted && parts.is_empty()) {
            parts.push(WordPart::Text(text));
        }
        whole_splice(&parts, span)?;
        if let Some(star) = star
            && (quoted
                || parts
                    .iter()
                    .any(|p| matches!(p, WordPart::Expr(_) | WordPart::Splice(_))))
        {
            return Err(Diag::new(
                star,
                "`*` cannot be mixed with quotes or `{...}` in one argument",
            )
            .help("use `{..fs::glob(\"...\")?}`"));
        }
        Ok(Word {
            span,
            glob: star.is_some(),
            parts,
        })
    }
}

/// The redirect that this starts with, and how it is written.
fn redirect(text: &str) -> Option<(&'static str, Redirect)> {
    let signs = [
        ("<<<", Redirect::Text),
        ("<", Redirect::Read),
        (">>", Redirect::Append(Stream::Output)),
        (">", Redirect::Write(Stream::Output)),
        ("2>>", Redirect::Append(Stream::Errors)),
        ("2>", Redirect::Write(Stream::Errors)),
        ("&>>", Redirect::Append(Stream::Both)),
        ("&>", Redirect::Write(Stream::Both)),
    ];
    signs.into_iter().find(|(sign, _)| text.starts_with(sign))
}

/// How a command at the prompt depends on the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Always,
    /// After `&&`.
    IfDone,
    /// After `||`.
    IfFailed,
}

/// Parses one command typed at the prompt, starting at `start`. Returns it
/// with what joins it to the next command, and where that starts.
pub fn parse_line(src: &str, start: usize) -> PResult<(Command<'_>, Option<(Link, usize)>)> {
    let mut lexer = Lexer::new(src);
    lexer.pos = start;
    let here = Span::new(start, start);
    let token = Token {
        tok: Tok::Eof,
        span: here,
    };
    let mut parser = Parser::new(lexer, token);
    let command = parser.command()?;
    Ok((command, parser.link))
}
