//! `#[cfg(...)]`: the systems that a function is for.

use crate::compile::{closest, list};
use crate::diag::{Diag, Span};
use crate::lexer::Tok;
use crate::systems::{NAMES, Systems};

use super::{PResult, Parser};

impl Parser<'_> {
    /// Reads each `#[cfg(...)]` before a function. All of them must hold.
    pub(super) fn cfg(&mut self) -> PResult<Systems> {
        let mut systems = Systems::ALL;
        while self.at("#") {
            let start = self.token.span;
            self.advance()?;
            self.expect("[")?;
            if !self.at("cfg") && self.token.tok != Tok::Eof {
                let diag = Diag::new(self.token.span, "unknown attribute");
                return Err(diag.help("only `#[cfg(...)]` can be before a function"));
            }
            self.expect("cfg")?;
            self.expect("(")?;
            systems = systems.and(self.condition()?);
            self.expect(")")?;
            self.expect("]")?;
            if systems.is_empty() {
                return Err(Diag::new(self.since(start), "this is true on no system"));
            }
        }
        Ok(systems)
    }

    fn condition(&mut self) -> PResult<Systems> {
        self.nested(|p| {
            if p.eat("not")? {
                p.expect("(")?;
                let systems = p.condition()?;
                p.expect(")")?;
                return Ok(Systems::ALL.without(systems));
            }
            if p.eat("any")? {
                p.expect("(")?;
                let all = p.list(")", Self::condition)?;
                return Ok(all.into_iter().fold(Systems::NONE, Systems::or));
            }
            if p.eat("target_os")? {
                p.expect("=")?;
                return p.system();
            }
            let help = "write `target_os = \"windows\"`, `not(...)` or `any(...)`";
            Err(p.unexpected("a condition").help(help))
        })
    }

    /// The name of a system in quotes.
    fn system(&mut self) -> PResult<Systems> {
        if self.token.tok != Tok::Quote {
            return Err(self.unexpected("a name in quotes"));
        }
        let start = self.lexer.pos;
        let rest = self.lexer.rest();
        let Some(len) = rest.find('"') else {
            return Err(Diag::new(self.token.span, "this text is never closed").incomplete());
        };
        let name = &rest[..len];
        let Some(system) = Systems::named(name) else {
            let span = Span::new(start, start + len);
            let diag = Diag::new(span, format!("unknown system `{name}`"));
            return Err(diag.help(match closest(name, NAMES) {
                Some(near) => format!("did you mean `{near}`?"),
                None => format!("the names are {}", list(&NAMES)),
            }));
        };
        self.lexer.pos += len + 1;
        self.advance()?;
        Ok(system)
    }
}
