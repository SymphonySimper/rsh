//! A recursive-descent parser. It stops at the first syntax error.
//!
//! Strings and commands read characters straight from the lexer, and go back to
//! tokens for each `{...}`.

mod cfg;
mod cmd;
mod commands;
mod exprs;
mod items;
mod patterns;
mod stmts;
mod text;

use crate::ast::{Name, Path, Script};
use crate::diag::{Diag, Span};
use crate::lexer::{Lexer, Tok, Token};
pub use commands::Link;
pub use commands::parse_line;

type PResult<T> = Result<T, Diag>;

/// Nesting allowed before the parser gives up, so that a hostile or broken
/// script cannot overflow the stack.
const MAX_DEPTH: u32 = 120;

/// The words of the language, which cannot be names.
pub const KEYWORDS: [&str; 21] = [
    "use", "pub", "mod", "static", "let", "mut", "fn", "struct", "enum", "if", "else", "match",
    "for", "in", "while", "loop", "break", "continue", "return", "true", "false",
];
/// These cannot be names either, although they have no meaning yet.
const RESERVED: [&str; 3] = ["impl", "trait", "const"];

pub fn parse(src: &str) -> PResult<Script<'_>> {
    let mut lexer = Lexer::new(src);
    let token = lexer.next()?;
    Parser::new(lexer, token).script()
}

struct Parser<'s> {
    lexer: Lexer<'s>,
    token: Token,
    prev_end: u32,
    depth: u32,
    /// Whether `Name {` starts a struct literal. Not in `if Name {`.
    struct_ok: bool,
    link: Option<(Link, usize)>,
}

impl<'s> Parser<'s> {
    fn new(lexer: Lexer<'s>, token: Token) -> Self {
        Self {
            lexer,
            token,
            prev_end: 0,
            depth: 0,
            struct_ok: true,
            link: None,
        }
    }

    fn text(&self) -> &'s str {
        let span = self.token.span;
        &self.lexer.src[span.start as usize..span.end as usize]
    }

    fn advance(&mut self) -> PResult<()> {
        self.prev_end = self.token.span.end;
        self.token = self.lexer.next()?;
        Ok(())
    }

    fn at(&self, text: &str) -> bool {
        matches!(self.token.tok, Tok::Word | Tok::Punct) && self.text() == text
    }

    fn eat(&mut self, text: &str) -> PResult<bool> {
        let found = self.at(text);
        if found {
            self.advance()?;
        }
        Ok(found)
    }

    fn expect(&mut self, text: &str) -> PResult<()> {
        if self.eat(text)? {
            Ok(())
        } else {
            Err(self.unexpected(&format!("`{text}`")))
        }
    }

    fn unexpected(&self, wanted: &str) -> Diag {
        let found = match self.token.tok {
            Tok::Eof => "the end of the script".to_owned(),
            Tok::Quote => "a string".to_owned(),
            _ => format!("`{}`", self.text()),
        };
        // A missing `;` or `)` belongs after the previous token.
        let span = if matches!(wanted, "`;`" | "`)`" | "`,`") {
            Span {
                start: self.prev_end.saturating_sub(1),
                end: self.prev_end,
            }
        } else {
            self.token.span
        };
        let diag = Diag::new(span, format!("expected {wanted}, found {found}"));
        if self.token.tok == Tok::Eof {
            diag.incomplete()
        } else {
            diag
        }
    }

    fn since(&self, start: Span) -> Span {
        Span {
            start: start.start,
            end: self.prev_end,
        }
    }

    /// Reads the rest of `web::build`, after its first name.
    fn path(&mut self, first: Name<'s>) -> PResult<Path<'s>> {
        let mut path = Path {
            outer: Vec::new(),
            name: first,
        };
        while self.eat("::")? {
            path.outer.push(path.name);
            path.name = self.name("a name")?;
        }
        Ok(path)
    }

    fn name(&mut self, what: &str) -> PResult<Name<'s>> {
        let text = self.text();
        if self.token.tok != Tok::Word {
            return Err(self.unexpected(what));
        }
        if KEYWORDS.contains(&text) || RESERVED.contains(&text) {
            return Err(self
                .unexpected(what)
                .help(format!("`{text}` is a reserved word")));
        }
        let span = self.token.span;
        self.advance()?;
        Ok(Name { text, span })
    }

    /// Parses items up to `close`, separated by commas.
    fn list<T>(
        &mut self,
        close: &str,
        mut item: impl FnMut(&mut Self) -> PResult<T>,
    ) -> PResult<Vec<T>> {
        let mut items = Vec::new();
        while !self.at(close) {
            items.push(item(self)?);
            if !self.eat(",")? && !self.at(close) {
                return Err(self.unexpected(&format!("`,` or `{close}`")));
            }
        }
        self.advance()?;
        Ok(items)
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth == MAX_DEPTH {
            return Err(Diag::new(self.token.span, "this is nested too deeply"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn with_structs<T>(
        &mut self,
        allowed: bool,
        parse: impl FnOnce(&mut Self) -> PResult<T>,
    ) -> PResult<T> {
        let before = std::mem::replace(&mut self.struct_ok, allowed);
        let result = parse(self);
        self.struct_ok = before;
        result
    }
}
