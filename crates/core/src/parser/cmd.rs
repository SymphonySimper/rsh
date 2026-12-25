//! `cmd!("...")`: a program and its arguments, written as one text.

use crate::ast::{ExprKind, Stage, Word, WordPart};
use crate::diag::{Diag, Span};
use crate::lexer::Tok;

use super::{PResult, Parser};

/// What ends the text: a quote, or this place if it is a raw string.
type End = Option<usize>;

impl<'s> Parser<'s> {
    /// Whether the macro starts at this name, and not a comparison.
    pub(super) fn at_cmd(&self) -> bool {
        let rest = self.lexer.rest();
        self.at("cmd") && rest.starts_with('!') && !rest.starts_with("!=")
    }

    pub(super) fn cmd(&mut self) -> PResult<ExprKind<'s>> {
        self.advance()?;
        self.advance()?;
        self.expect("(")?;
        let open = self.token.span;
        let end = match self.token.tok {
            Tok::Quote => None,
            Tok::RawStr => {
                let text = self.text();
                let hashes = text[1..].find('"').unwrap_or_default();
                self.lexer.pos = open.start as usize + 2 + hashes;
                Some(open.end as usize - 1 - hashes)
            }
            _ => {
                let diag = Diag::new(open, "`cmd!` needs its text in place");
                return Err(diag.help(
                    "write `cmd!(\"program {argument}\")`: what is in braces stays one argument, which text made before could not do",
                ));
            }
        };
        let external = self.lexer.rest().starts_with('^');
        self.lexer.pos += usize::from(external);
        let mut words = Vec::new();
        loop {
            while self.lexer.peek().is_some_and(char::is_whitespace) {
                self.lexer.pos += 1;
            }
            if self.cmd_ends(end, open)? {
                break;
            }
            words.push(self.cmd_word(end, open)?);
        }
        self.lexer.pos = end.map_or(self.lexer.pos + 1, |_| open.end as usize);
        if words.is_empty() {
            let here = Span::new(open.start as usize, self.lexer.pos);
            return Err(Diag::new(here, "there is no program in this"));
        }
        self.prev_end = self.lexer.pos as u32;
        self.advance()?;
        self.expect(")")?;
        Ok(ExprKind::Cmd(Stage {
            external,
            words,
            redirects: Vec::new(),
            pipes_errors: false,
        }))
    }

    fn cmd_ends(&self, end: End, open: Span) -> PResult<bool> {
        match (end, self.lexer.peek()) {
            (Some(end), _) => Ok(self.lexer.pos >= end),
            (None, None) => Err(Diag::new(open, "this text is never closed").incomplete()),
            (None, Some(c)) => Ok(c == '"'),
        }
    }

    fn cmd_word(&mut self, end: End, open: Span) -> PResult<Word<'s>> {
        let start = self.lexer.pos;
        let mut parts = Vec::new();
        let mut text = String::new();
        // An empty `''` is still an argument.
        let mut quoted = false;
        while !self.cmd_ends(end, open)? {
            let at = self.lexer.pos;
            let Some(c) = self.lexer.peek().filter(|c| !c.is_whitespace()) else {
                break;
            };
            let here = Span::new(at, at + c.len_utf8());
            self.lexer.pos += c.len_utf8();
            match c {
                '\'' => {
                    quoted = true;
                    loop {
                        if self.cmd_ends(end, open)? {
                            return Err(Diag::new(here, "this quote is never closed"));
                        }
                        let Some(c) = self.lexer.peek() else { break };
                        self.lexer.pos += c.len_utf8();
                        match c {
                            '\'' => break,
                            '\\' if end.is_none() => text.push(self.escape()?),
                            _ => text.push(c),
                        }
                    }
                }
                '{' => {
                    let rest = self.lexer.rest();
                    if rest.starts_with('{') {
                        return Err(Diag::new(here, "braces here hold a value")
                            .help("quote them if they are text: `'{{...}}'`"));
                    }
                    if !text.is_empty() {
                        parts.push(WordPart::Text(std::mem::take(&mut text)));
                    }
                    if rest.starts_with("..") {
                        self.lexer.pos += 2;
                        parts.push(WordPart::Splice(self.interpolation()?));
                        continue;
                    }
                    let expr = self.interpolation()?;
                    if let ExprKind::Int(value) = expr.kind {
                        let diag = Diag::new(expr.span, format!("this is just `{value}`"));
                        return Err(diag.help("quote the braces if they are text: `'{0}'`"));
                    }
                    parts.push(WordPart::Expr(expr));
                }
                '\\' if end.is_none() => match self.escape()? {
                    '"' => return Err(double_quote(here)),
                    c => text.push(c),
                },
                '"' => return Err(double_quote(here)),
                '~' if at == start => return Err(means_nothing(c, here)),
                '|' | '<' | '>' | '&' | ';' | '*' | '$' | '`' => {
                    return Err(means_nothing(c, here));
                }
                _ => text.push(c),
            }
        }
        if !text.is_empty() || (quoted && parts.is_empty()) {
            parts.push(WordPart::Text(text));
        }
        let span = Span::new(start, self.lexer.pos);
        whole_splice(&parts, span)?;
        Ok(Word {
            span,
            glob: false,
            parts,
        })
    }
}

/// A list cannot be a part of an argument.
pub(super) fn whole_splice(parts: &[WordPart], span: Span) -> PResult<()> {
    if parts.len() > 1 && parts.iter().any(|p| matches!(p, WordPart::Splice(_))) {
        return Err(Diag::new(span, "`{..list}` must be an argument on its own"));
    }
    Ok(())
}

fn double_quote(here: Span) -> Diag {
    let diag = Diag::new(here, "`\"` does not group words in `cmd!`");
    diag.help("use single quotes, as in `'two words'`, or a value in braces")
}

/// It means something in other shells, so nobody should wonder.
fn means_nothing(c: char, here: Span) -> Diag {
    let instead = match c {
        '|' => "send the output on with `.pipe(cmd!(\"...\"))`",
        '>' => "send the output to a file with `.write(file)` or `.append(file)`",
        '<' => "give it text with `.input(text)`",
        '&' | ';' => "run each command by itself",
        '*' => "use `{..fs::glob(\"*.txt\")?}` for matching files",
        '$' => "use `{name}` for a value",
        '~' => "use `{env::home()}`",
        _ => "use a value in braces",
    };
    let diag = Diag::new(here, format!("`{c}` does not work in `cmd!`"));
    diag.help(format!("{instead}, or quote it if it is text: `'{c}'`"))
}
