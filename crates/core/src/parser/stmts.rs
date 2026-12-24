//! Statements and blocks.

use crate::ast::{BinOp, Block, Expr, ExprKind, Stmt};
use crate::diag::Diag;
use crate::lexer::Tok;

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    pub(super) fn block(&mut self) -> PResult<Block<'s>> {
        let start = self.token.span;
        self.expect("{")?;
        self.nested(|p| {
            p.with_structs(true, |p| {
                let mut stmts = Vec::new();
                let mut tail = None;
                while !p.at("}") {
                    if tail.is_some() {
                        return Err(p.unexpected("`;`"));
                    }
                    if p.token.tok == Tok::Eof {
                        return Err(Diag::new(start, "this `{` is never closed").incomplete());
                    }
                    if ["pub", "fn", "struct", "enum", "static", "mod"]
                        .iter()
                        .any(|item| p.at(item))
                    {
                        return Err(Diag::new(
                            p.token.span,
                            format!("`{}` is only allowed at the top level", p.text()),
                        ));
                    }
                    p.stmt(&mut stmts, &mut tail)?;
                }
                p.advance()?;
                Ok(Block {
                    span: p.since(start),
                    stmts,
                    tail,
                })
            })
        })
    }

    pub(super) fn stmt(
        &mut self,
        stmts: &mut Vec<Stmt<'s>>,
        tail: &mut Option<Box<Expr<'s>>>,
    ) -> PResult<()> {
        if self.eat(";")? {
            return Ok(());
        }
        if self.eat("let")? {
            let mutable = self.eat("mut")?;
            let name = self.name("a variable name")?;
            let ty = if self.eat(":")? {
                Some(self.type_expr()?)
            } else {
                None
            };
            self.expect("=")?;
            let value = self.expr()?;
            self.expect(";")?;
            stmts.push(Stmt::Let {
                name,
                mutable,
                ty,
                value,
            });
            return Ok(());
        }

        let starts_block = ["if", "match", "while", "loop", "for", "{"]
            .iter()
            .any(|word| self.at(word));
        let start = self.token.span;
        let mut expr = if starts_block {
            let expr = self.primary()?;
            // `if a { b } else { c }.len()` continues; anything else is over.
            if self.at(".") || self.at("?") {
                self.postfix(expr, start)?
            } else {
                let semicolon = self.eat(";")?;
                if !semicolon && (self.at("}") || self.token.tok == Tok::Eof) {
                    *tail = Some(Box::new(expr));
                } else {
                    stmts.push(Stmt::Expr { expr, semicolon });
                }
                return Ok(());
            }
        } else {
            self.expr()?
        };

        let op = match self.text() {
            _ if self.token.tok != Tok::Punct => None,
            "=" => Some(None),
            "+=" => Some(Some(BinOp::Add)),
            "-=" => Some(Some(BinOp::Sub)),
            "*=" => Some(Some(BinOp::Mul)),
            "/=" => Some(Some(BinOp::Div)),
            "%=" => Some(Some(BinOp::Rem)),
            _ => None,
        };
        if let Some(op) = op {
            self.advance()?;
            let value = Box::new(self.expr()?);
            expr = Expr {
                span: self.since(start),
                kind: ExprKind::Assign {
                    target: Box::new(expr),
                    op,
                    value,
                },
            };
        }
        if self.eat(";")? {
            stmts.push(Stmt::Expr {
                expr,
                semicolon: true,
            });
        } else {
            *tail = Some(Box::new(expr));
        }
        Ok(())
    }
}
