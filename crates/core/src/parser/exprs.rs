//! Expressions.

use crate::ast::{BinOp, Cond, Expr, ExprKind, Iter, Param, StrPart};
use crate::diag::{Diag, Span};
use crate::lexer::Tok;

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    pub(super) fn expr(&mut self) -> PResult<Expr<'s>> {
        self.nested(|p| p.binary(0))
    }

    fn binary(&mut self, min: u8) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let mut left = self.unary()?;
        while self.token.tok == Tok::Punct {
            let (op, level) = match self.text() {
                "||" => (BinOp::Or, 1),
                "&&" => (BinOp::And, 2),
                "==" => (BinOp::Eq, 3),
                "!=" => (BinOp::Ne, 3),
                "<" => (BinOp::Lt, 3),
                "<=" => (BinOp::Le, 3),
                ">" => (BinOp::Gt, 3),
                ">=" => (BinOp::Ge, 3),
                "+" => (BinOp::Add, 4),
                "-" => (BinOp::Sub, 4),
                "*" => (BinOp::Mul, 5),
                "/" => (BinOp::Div, 5),
                "%" => (BinOp::Rem, 5),
                _ => break,
            };
            if level <= min {
                break;
            }
            self.advance()?;
            let right = self.binary(level)?;
            left = Expr {
                span: self.since(start),
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
            if level == 3
                && ["==", "!=", "<", "<=", ">", ">="]
                    .iter()
                    .any(|op| self.at(op))
            {
                return Err(Diag::new(self.token.span, "comparisons cannot be chained")
                    .help("join two comparisons with `&&`"));
            }
        }
        Ok(left)
    }

    fn unary(&mut self) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let negate = self.at("-");
        if !negate && !self.at("!") {
            let expr = self.primary()?;
            return self.postfix(expr, start);
        }
        self.advance()?;
        // Read `-9223372036854775808` whole: its positive half does not fit.
        if negate && self.token.tok == Tok::Int {
            let value = self.int(true)?;
            let literal = Expr {
                span: self.since(start),
                kind: ExprKind::Int(value),
            };
            return self.postfix(literal, start);
        }
        let inner = Box::new(self.nested(Self::unary)?);
        Ok(Expr {
            span: self.since(start),
            kind: if negate {
                ExprKind::Neg(inner)
            } else {
                ExprKind::Not(inner)
            },
        })
    }

    pub(super) fn int(&mut self, negative: bool) -> PResult<i64> {
        let text = self.text().replace('_', "");
        let sign = if negative { "-" } else { "" };
        let value = match text.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(&format!("{sign}{hex}"), 16),
            None => format!("{sign}{text}").parse(),
        }
        .map_err(|_| Diag::new(self.token.span, "this number does not fit in an `int`"))?;
        self.advance()?;
        Ok(value)
    }

    pub(super) fn postfix(&mut self, mut expr: Expr<'s>, start: Span) -> PResult<Expr<'s>> {
        loop {
            let kind = if self.eat("?")? {
                ExprKind::Try(Box::new(expr))
            } else if self.eat(".")? {
                let name = self.name("a field or method name")?;
                if self.eat("(")? {
                    let args = self.args(")")?;
                    ExprKind::Method(Box::new(expr), name, args)
                } else {
                    ExprKind::Field(Box::new(expr), name)
                }
            } else if self.eat("(")? {
                let args = self.args(")")?;
                ExprKind::Call(Box::new(expr), args)
            } else if self.eat("[")? {
                let index = self.with_structs(true, Self::expr)?;
                self.expect("]")?;
                ExprKind::Index(Box::new(expr), Box::new(index))
            } else {
                return Ok(expr);
            };
            expr = Expr {
                span: self.since(start),
                kind,
            };
        }
    }

    pub(super) fn args(&mut self, close: &str) -> PResult<Vec<Expr<'s>>> {
        self.with_structs(true, |p| p.list(close, Self::expr))
    }

    pub(super) fn primary(&mut self) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let kind = match self.token.tok {
            Tok::Int => ExprKind::Int(self.int(false)?),
            Tok::Float => {
                let text = self.text().replace('_', "");
                let value = text
                    .parse()
                    .map_err(|_| Diag::new(start, "invalid number"))?;
                self.advance()?;
                ExprKind::Float(value)
            }
            Tok::Quote => {
                let parts = self.string_parts()?;
                self.advance()?;
                ExprKind::Str(parts)
            }
            Tok::RawStr => {
                let text = self.text().trim_start_matches('r').trim_matches('#');
                let body = text[1..text.len() - 1].to_owned();
                self.advance()?;
                ExprKind::Str(vec![StrPart::Text(body)])
            }
            Tok::Eof => return Err(self.unexpected("an expression")),
            Tok::Word if self.at_cmd() => self.cmd()?,
            Tok::Word => self.word_expr()?,
            Tok::Punct => self.punct_expr()?,
        };
        Ok(Expr {
            span: self.since(start),
            kind,
        })
    }

    fn punct_expr(&mut self) -> PResult<ExprKind<'s>> {
        Ok(match self.text() {
            "(" => {
                self.advance()?;
                if self.eat(")")? {
                    return Ok(ExprKind::Unit);
                }
                let inner = self.with_structs(true, Self::expr)?;
                if self.eat(",")? {
                    let second = self.with_structs(true, Self::expr)?;
                    self.eat(",")?;
                    self.expect(")")?;
                    return Ok(ExprKind::Pair(Box::new(inner), Box::new(second)));
                }
                self.expect(")")?;
                inner.kind
            }
            "[" => {
                self.advance()?;
                ExprKind::List(self.args("]")?)
            }
            "{" => ExprKind::Block(self.block()?),
            "||" => {
                self.advance()?;
                ExprKind::Closure(Vec::new(), Box::new(self.expr()?))
            }
            "|" => {
                self.advance()?;
                let params = self.list("|", |p| {
                    let mutable = p.eat("mut")?;
                    let name = p.name("a parameter name")?;
                    let ty = if p.eat(":")? {
                        Some(p.type_expr()?)
                    } else {
                        None
                    };
                    Ok(Param { name, mutable, ty })
                })?;
                ExprKind::Closure(params, Box::new(self.expr()?))
            }
            _ => return Err(self.unexpected("an expression")),
        })
    }

    fn word_expr(&mut self) -> PResult<ExprKind<'s>> {
        let span = self.token.span;
        Ok(match self.text() {
            "true" => {
                self.advance()?;
                ExprKind::Bool(true)
            }
            "false" => {
                self.advance()?;
                ExprKind::Bool(false)
            }
            "if" => {
                self.advance()?;
                let cond = Box::new(self.cond()?);
                let then = self.block()?;
                let otherwise = if !self.eat("else")? {
                    None
                } else if self.at("if") {
                    Some(Box::new(self.nested(Self::primary)?))
                } else {
                    let block = self.block()?;
                    Some(Box::new(Expr {
                        span: block.span,
                        kind: ExprKind::Block(block),
                    }))
                };
                ExprKind::If(cond, then, otherwise)
            }
            "while" => {
                self.advance()?;
                let cond = Box::new(self.cond()?);
                ExprKind::While(cond, self.block()?)
            }
            "loop" => {
                self.advance()?;
                ExprKind::Loop(self.block()?)
            }
            "for" => {
                self.advance()?;
                let pair = self.eat("(")?;
                let name = self.name("a variable name")?;
                let mut second = None;
                if pair {
                    self.expect(",")?;
                    second = Some(self.name("a variable name")?);
                    self.expect(")")?;
                }
                self.expect("in")?;
                let iter = self.with_structs(false, |p| {
                    let from = p.expr()?;
                    let inclusive = p.at("..=");
                    if !inclusive && !p.at("..") {
                        return Ok(Iter::List(from));
                    }
                    p.advance()?;
                    Ok(Iter::Range {
                        from,
                        to: p.expr()?,
                        inclusive,
                    })
                })?;
                ExprKind::For(name, second, Box::new(iter), self.block()?)
            }
            "match" => {
                self.advance()?;
                let value = Box::new(self.with_structs(false, Self::expr)?);
                ExprKind::Match(value, self.arms()?)
            }
            "return" => {
                self.advance()?;
                let empty = [";", "}", ",", ")"].iter().any(|end| self.at(end));
                ExprKind::Return(if empty || self.token.tok == Tok::Eof {
                    None
                } else {
                    Some(Box::new(self.expr()?))
                })
            }
            "break" => {
                self.advance()?;
                ExprKind::Break
            }
            "continue" => {
                self.advance()?;
                ExprKind::Continue
            }
            _ => {
                let name = self.name("an expression")?;
                let path = self.path(name)?;
                let is_type = path.name.text.starts_with(|c: char| c.is_ascii_uppercase());
                if self.struct_ok && self.at("{") && is_type {
                    self.advance()?;
                    let fields = self.list("}", |p| {
                        let field = p.name("a field name")?;
                        let value = if p.eat(":")? {
                            p.expr()?
                        } else {
                            Expr {
                                span: field.span,
                                kind: ExprKind::Name(field.text),
                            }
                        };
                        Ok((field, value))
                    })?;
                    ExprKind::StructLit(path, fields)
                } else if !path.outer.is_empty() {
                    let args = if self.eat("(")? {
                        Some(self.args(")")?)
                    } else {
                        None
                    };
                    ExprKind::Path(path, args)
                } else if self.at("!") && self.token.span.start == span.end {
                    return Err(
                        Diag::new(name.span.to(self.token.span), "rsh has no macros")
                            .help("call it without the `!`, such as `print(\"hi {name}\")`"),
                    );
                } else {
                    ExprKind::Name(name.text)
                }
            }
        })
    }

    fn cond(&mut self) -> PResult<Cond<'s>> {
        self.with_structs(false, |p| {
            if p.eat("let")? {
                let pat = p.pattern()?;
                p.expect("=")?;
                Ok(Cond::Let(pat, p.expr()?))
            } else {
                Ok(Cond::Expr(p.expr()?))
            }
        })
    }
}
