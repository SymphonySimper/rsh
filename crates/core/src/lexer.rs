//! Splits source text into tokens, one at a time.
//!
//! Strings and commands contain expressions, so the lexer only reports where
//! they open. The parser then reads their contents itself.

use crate::diag::{Diag, Span};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Eof,
    Word,
    Int,
    Float,
    /// An opening `"`.
    Quote,
    /// A complete `r"..."` or `r#"..."#`.
    RawStr,
    /// An opening `$(`.
    Command,
    Punct,
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub struct Lexer<'s> {
    pub src: &'s str,
    pub pos: usize,
}

const PUNCT3: [&str; 1] = ["..="];
const PUNCT2: [&str; 14] = [
    "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "::",
];

impl<'s> Lexer<'s> {
    pub fn new(src: &'s str) -> Self {
        let pos = if src.starts_with("#!") {
            src.find('\n').unwrap_or(src.len())
        } else {
            0
        };
        Self { src, pos }
    }

    pub fn rest(&self) -> &'s str {
        &self.src[self.pos..]
    }

    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn eat_while(&mut self, accept: impl Fn(u8) -> bool) {
        let bytes = self.src.as_bytes();
        while bytes.get(self.pos).is_some_and(|&b| accept(b)) {
            self.pos += 1;
        }
    }

    fn skip_trivia(&mut self) -> Result<(), Diag> {
        loop {
            self.eat_while(|b| b.is_ascii_whitespace());
            let rest = self.rest();
            if rest.starts_with("//") {
                self.pos += rest.find('\n').unwrap_or(rest.len());
            } else if rest.starts_with("/*") {
                let Some(len) = rest.find("*/") else {
                    let span = Span::new(self.pos, self.pos + 2);
                    return Err(Diag::new(span, "this comment is never closed").incomplete());
                };
                self.pos += len + 2;
            } else {
                return Ok(());
            }
        }
    }

    pub fn next(&mut self) -> Result<Token, Diag> {
        self.skip_trivia()?;
        let start = self.pos;
        let tok = self.scan()?;
        Ok(Token {
            tok,
            span: Span::new(start, self.pos),
        })
    }

    fn scan(&mut self) -> Result<Tok, Diag> {
        let start = self.pos;
        let rest = self.rest();
        let Some(first) = rest.chars().next() else {
            return Ok(Tok::Eof);
        };
        if rest.starts_with("r\"") || rest.starts_with("r#") {
            return self.raw_string();
        }
        if first.is_ascii_digit() {
            return Ok(self.number());
        }
        if first.is_ascii_alphabetic() || first == '_' {
            self.eat_while(|b| b.is_ascii_alphanumeric() || b == b'_');
            return Ok(Tok::Word);
        }
        if first == '"' {
            self.pos += 1;
            return Ok(Tok::Quote);
        }
        if rest.starts_with("$(") {
            self.pos += 2;
            return Ok(Tok::Command);
        }
        for len in [3, 2] {
            let known: &[&str] = if len == 3 { &PUNCT3 } else { &PUNCT2 };
            if rest.get(..len).is_some_and(|text| known.contains(&text)) {
                self.pos += len;
                return Ok(Tok::Punct);
            }
        }
        if rest.starts_with("..") {
            self.pos += 2;
            return Ok(Tok::Punct);
        }
        if "+-*/%<>=!?.,;:|(){}[]".contains(first) {
            self.pos += 1;
            return Ok(Tok::Punct);
        }
        let span = Span::new(start, start + first.len_utf8());
        let diag = Diag::new(span, format!("unexpected character `{first}`"));
        Err(match first {
            '\'' => diag.help("strings use double quotes"),
            '$' => diag.help("run a program with `$(program args)`"),
            '&' => diag.help("rsh has no references: values are passed directly"),
            _ => diag,
        })
    }

    fn number(&mut self) -> Tok {
        if self.rest().starts_with("0x") {
            self.pos += 2;
            self.eat_while(|b| b.is_ascii_hexdigit() || b == b'_');
            return Tok::Int;
        }
        let digit = |b: u8| b.is_ascii_digit() || b == b'_';
        self.eat_while(digit);
        let mut after = self.rest().bytes();
        // `1.5` is a float, but `1.mb()` and `1..5` are not.
        if after.next() == Some(b'.') && after.next().is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
            self.eat_while(digit);
            return Tok::Float;
        }
        Tok::Int
    }

    fn raw_string(&mut self) -> Result<Tok, Diag> {
        let start = self.pos;
        self.pos += 1;
        self.eat_while(|b| b == b'#');
        let hashes = self.pos - start - 1;
        let close = format!("\"{}", "#".repeat(hashes));
        let body = self.rest().strip_prefix('"');
        let Some(len) = body.and_then(|body| body.find(&close)) else {
            let span = Span::new(start, self.pos + 1);
            return Err(Diag::new(span, "this raw string is never closed"));
        };
        self.pos += 1 + len + close.len();
        Ok(Tok::RawStr)
    }
}
