//! Strings, and what is in braces inside them.

use crate::ast::{Expr, StrPart};
use crate::diag::{Diag, Span};

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    /// Reads the expression after a `{`, leaving the lexer after the `}`.
    pub(super) fn interpolation(&mut self) -> PResult<Expr<'s>> {
        // The code in it is the same in a script and at the prompt.
        let line = std::mem::replace(&mut self.line, false);
        let expr = self.interpolated();
        self.line = line;
        expr
    }

    fn interpolated(&mut self) -> PResult<Expr<'s>> {
        let open = Span::new(self.lexer.pos - 1, self.lexer.pos);
        self.advance()?;
        if self.at("}") {
            return Err(Diag::new(open.to(self.token.span), "`{}` is empty")
                .help("put a value inside, or write `{{}}` in a string for plain braces"));
        }
        let expr = self.with_structs(true, Self::expr)?;
        if !self.at("}") {
            return Err(self.unexpected("`}`"));
        }
        Ok(expr)
    }

    fn escape(&mut self) -> PResult<char> {
        let start = self.lexer.pos - 1;
        let Some(c) = self.lexer.peek() else {
            return Err(Diag::new(Span::new(start, start + 1), "unfinished escape"));
        };
        self.lexer.pos += c.len_utf8();
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'e' => '\x1b',
            '\\' | '"' | '\'' | '{' | '}' => c,
            _ => {
                return Err(Diag::new(
                    Span::new(start, self.lexer.pos),
                    format!("unknown escape `\\{c}`"),
                )
                .help("write `\\\\` for a backslash, or use a raw string: `r\"...\"`"));
            }
        })
    }

    /// Reads the rest of a string, leaving the lexer after the closing quote.
    pub(super) fn string_parts(&mut self) -> PResult<Vec<StrPart<'s>>> {
        let open = Span::new(self.lexer.pos - 1, self.lexer.pos);
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            let Some(c) = self.lexer.peek() else {
                return Err(Diag::new(open, "this string is never closed").incomplete());
            };
            self.lexer.pos += c.len_utf8();
            match c {
                '"' => break,
                '\\' => text.push(self.escape()?),
                '{' | '}' if self.lexer.peek() == Some(c) => {
                    self.lexer.pos += 1;
                    text.push(c);
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(StrPart::Text(std::mem::take(&mut text)));
                    }
                    parts.push(StrPart::Expr(self.interpolation()?));
                }
                '}' => {
                    return Err(Diag::new(
                        Span::new(self.lexer.pos - 1, self.lexer.pos),
                        "unmatched `}` in a string",
                    )
                    .help("write `}}` for a plain brace"));
                }
                _ => text.push(c),
            }
        }
        if !text.is_empty() {
            parts.push(StrPart::Text(text));
        }
        Ok(parts)
    }
}
