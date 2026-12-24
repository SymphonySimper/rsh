//! `$(...)`, and lines at the prompt.

use crate::ast::{Command, Redirect, Stage, StrPart, Word, WordPart};
use crate::diag::{Diag, Span};
use crate::lexer::{Lexer, Tok, Token};

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    /// Reads the rest of `$(...)`, leaving the lexer after the `)`.
    pub(super) fn command(&mut self, open: Span) -> PResult<Command<'s>> {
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
                if !self.line {
                    return Err(Diag::new(open, "this `$(` is never closed").incomplete());
                }
                if stage.words.is_empty() {
                    return Err(Diag::new(here, "expected a program here").incomplete());
                }
                stages.push(stage);
                return Ok(Command { stages });
            };
            if self.line {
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
            }
            match c {
                ')' if self.line => {
                    return Err(Diag::new(here, "unmatched `)`").help("quote it: `')'`"));
                }
                ')' | '|' => {
                    self.lexer.pos += 1;
                    if stage.words.is_empty() {
                        return Err(Diag::new(here, format!("expected a program before `{c}`")));
                    }
                    if rest.starts_with("||") {
                        return Err(Diag::new(here, "`||` does not work inside `$(...)`")
                            .help("use `if $(first).is_err() { ... }`"));
                    }
                    stages.push(std::mem::take(&mut stage));
                    if c == ')' {
                        return Ok(Command { stages });
                    }
                }
                '<' | '>' => {
                    let kind = if rest.starts_with(">>") {
                        self.lexer.pos += 1;
                        Redirect::Append
                    } else if rest.starts_with("<<<") {
                        self.lexer.pos += 2;
                        Redirect::Text
                    } else if c == '>' {
                        Redirect::Write
                    } else {
                        Redirect::Read
                    };
                    self.lexer.pos += 1;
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
                    if next.is_none_or(|c| c.is_whitespace() || ")|<>;&".contains(c)) {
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

    pub(super) fn word(&mut self) -> PResult<Word<'s>> {
        let start = self.lexer.pos;
        let mut parts = Vec::new();
        let mut text = String::new();
        // An empty `""` is still an argument.
        let mut quoted = false;
        let mut star = None;
        // At the prompt, `f(x)` in a word is just text.
        let mut open = 0;
        while let Some(c) = self.lexer.peek() {
            let at = self.lexer.pos;
            let here = Span::new(at, at + c.len_utf8());
            if c == '(' {
                open += 1;
            }
            let ends = match c {
                ')' if self.line && open > 0 => {
                    open -= 1;
                    false
                }
                ')' | '|' | '<' | '>' => true,
                ';' => self.line,
                '&' => self.line && self.lexer.rest().starts_with("&&"),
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
                '*' if self.line => {
                    star = Some(here);
                    text.push(c);
                }
                '*' => {
                    return Err(Diag::new(here, "`*` does not expand inside `$(...)`").help(
                        "use `{..glob(\"*.txt\")?}` for matching files, or quote it: `'*'`",
                    ));
                }
                '$' if self.line && self.lexer.peek() == Some('(') => {
                    return Err(Diag::new(here, "`$(...)` is code, which goes in `{}` here")
                        .help("write `{$(...)?}`"));
                }
                '$' => {
                    return Err(Diag::new(here, "`$` does not work inside `$(...)`")
                        .help("use `{name}` for a variable, or quote it: `'$'`"));
                }
                '&' if self.line => {
                    return Err(Diag::new(here, "`&` only works at the end of a line")
                        .help("it runs the whole line in the background, after a space; quote it in an argument: `'&'`"));
                }
                '&' | ';' | '`' => {
                    return Err(
                        Diag::new(here, format!("`{c}` does not work inside `$(...)`"))
                            .help(format!("quote it if it is part of an argument: `'{c}'`")),
                    );
                }
                _ => text.push(c),
            }
        }
        let span = Span::new(start, self.lexer.pos);
        let numbered = !quoted && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if numbered && parts.is_empty() && matches!(self.lexer.peek(), Some('<' | '>')) {
            return Err(
                Diag::new(span, "numbered redirects are not supported").help(
                    "error output always goes to the terminal; add a space if this is an argument",
                ),
            );
        }
        if !text.is_empty() || (quoted && parts.is_empty()) {
            parts.push(WordPart::Text(text));
        }
        if parts.len() > 1 && parts.iter().any(|p| matches!(p, WordPart::Splice(_))) {
            return Err(Diag::new(span, "`{..list}` must be an argument on its own"));
        }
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
            .help("use `{..glob(\"...\")?}`"));
        }
        Ok(Word {
            span,
            glob: star.is_some(),
            parts,
        })
    }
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
    parser.line = true;
    let command = parser.command(here)?;
    Ok((command, parser.link))
}
