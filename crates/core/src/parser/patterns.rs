//! `match` arms and patterns.

use crate::ast::{Arm, ExprKind, Pat, PatKind, StrPart};
use crate::diag::Diag;
use crate::lexer::Tok;

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    pub(super) fn arms(&mut self) -> PResult<Vec<Arm<'s>>> {
        self.expect("{")?;
        self.with_structs(true, |p| {
            let mut arms = Vec::new();
            while !p.eat("}")? {
                let pat = p.pattern()?;
                let guard = if p.eat("if")? { Some(p.expr()?) } else { None };
                p.expect("=>")?;
                let start = p.token.span;
                let body = if p.at("{") {
                    let block = p.primary()?;
                    p.postfix(block, start)?
                } else {
                    p.expr()?
                };
                let is_block = matches!(body.kind, ExprKind::Block(_));
                arms.push(Arm { pat, guard, body });
                if !p.eat(",")? && !is_block && !p.at("}") {
                    return Err(p.unexpected("`,` or `}`"));
                }
            }
            Ok(arms)
        })
    }

    pub(super) fn pattern(&mut self) -> PResult<Pat<'s>> {
        self.nested(|p| {
            let start = p.token.span;
            let first = p.single_pattern()?;
            if !p.at("|") {
                return Ok(first);
            }
            let mut choices = vec![first];
            while p.eat("|")? {
                choices.push(p.single_pattern()?);
            }
            Ok(Pat {
                span: p.since(start),
                kind: PatKind::Or(choices),
            })
        })
    }

    fn single_pattern(&mut self) -> PResult<Pat<'s>> {
        let start = self.token.span;
        let kind = match self.token.tok {
            Tok::Int => PatKind::Int(self.int(false)?),
            Tok::Punct if self.at("-") => {
                self.advance()?;
                if self.token.tok != Tok::Int {
                    return Err(self.unexpected("a number"));
                }
                PatKind::Int(self.int(true)?)
            }
            Tok::Quote | Tok::RawStr => match self.primary()?.kind {
                ExprKind::Str(mut parts) if parts.len() < 2 => match parts.pop() {
                    None => PatKind::Str(String::new()),
                    Some(StrPart::Text(text)) => PatKind::Str(text),
                    Some(StrPart::Expr(e)) => {
                        return Err(Diag::new(e.span, "patterns cannot contain `{...}`"));
                    }
                },
                _ => {
                    return Err(Diag::new(
                        self.since(start),
                        "patterns cannot contain `{...}`",
                    ));
                }
            },
            Tok::Word if self.at("true") || self.at("false") => {
                let value = self.at("true");
                self.advance()?;
                PatKind::Bool(value)
            }
            Tok::Word if self.at("_") => {
                self.advance()?;
                PatKind::Wild
            }
            _ => {
                let name = self.name("a pattern")?;
                let (owner, variant) = if self.eat("::")? {
                    (Some(name), self.name("a variant name")?)
                } else {
                    (None, name)
                };
                let has_args = self.eat("(")?;
                let args = if has_args {
                    self.list(")", Self::pattern)?
                } else {
                    Vec::new()
                };
                let known = matches!(variant.text, "Some" | "None" | "Ok" | "Err");
                if owner.is_some() || has_args || known {
                    PatKind::Variant(owner, variant, args)
                } else {
                    PatKind::Bind(name.text)
                }
            }
        };
        Ok(Pat {
            span: self.since(start),
            kind,
        })
    }
}
