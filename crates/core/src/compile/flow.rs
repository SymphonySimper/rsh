//! Statements, blocks, conditions and loops.

use crate::ast::{BinOp, Block, Cond, Expr, ExprKind, Iter, Name, Stmt};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::ids::Builtin;
use crate::signatures;
use crate::types::Type;

use super::{Compiler, DISCARD, Local, Loop};

impl<'s> Compiler<'s> {
    pub(super) fn block(&mut self, block: &Block<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let next = self.frame().next;
        let locals = self.frame().locals.len();
        let mut never = false;
        for stmt in &block.stmts {
            never |= self.stmt(stmt);
        }
        let ty = match &block.tail {
            Some(tail) => self.expr(tail, want, dst),
            None => {
                if dst != DISCARD && !never {
                    self.emit(Op::Unit { dst }, block.span);
                }
                Type::Unit
            }
        };
        let frame = self.frame();
        frame.locals.truncate(locals);
        frame.next = next;
        if never { Type::Never } else { ty }
    }

    /// Returns whether the statement never finishes.
    pub(super) fn stmt(&mut self, stmt: &Stmt<'s>) -> bool {
        match stmt {
            Stmt::Let {
                name,
                mutable,
                ty,
                value,
            } => {
                let reg = self.alloc(name.span);
                let ty = match ty {
                    Some(ty) => {
                        let want = self.type_expr(ty);
                        let got = self.expr(value, Some(&want), reg);
                        self.expect(value.span, &want, &got);
                        want
                    }
                    None => self.expr(value, None, reg),
                };
                let never = self.types.resolve(&ty) == Type::Never;
                self.frame().locals.push(Local {
                    name: name.text,
                    reg,
                    ty,
                    mutable: *mutable,
                });
                never
            }
            Stmt::Expr { expr, semicolon } => {
                let ty = self.expr(expr, None, DISCARD);
                let ty = self.types.resolve(&ty);
                match ty {
                    Type::Never => return true,
                    Type::Unit | Type::Unknown => {}
                    Type::Result(_) | Type::Command | Type::ExitStatus => {
                        self.unused(expr.span, &ty);
                    }
                    ty if ty == signatures::OUTPUT && !is_exit_ok(expr) => {
                        self.unused(expr.span, &ty);
                    }
                    _ if !semicolon => self.unused(expr.span, &ty),
                    _ => {}
                }
                false
            }
        }
    }

    pub(super) fn scoped<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let next = self.frame().next;
        let result = run(self);
        self.frame().next = next;
        result
    }

    /// Compiles a condition. Returns the jumps taken when it is false.
    pub(super) fn cond(&mut self, cond: &Cond<'s>) -> Vec<usize> {
        match cond {
            Cond::Expr(expr) => self.jump_unless(expr),
            Cond::Let(pat, value) => {
                let reg = self.alloc(value.span);
                let ty = self.expr(value, None, reg);
                let mut fails = Vec::new();
                self.pattern(pat, reg, &ty, &mut fails);
                fails
            }
        }
    }

    pub(super) fn jump_unless(&mut self, expr: &Expr<'s>) -> Vec<usize> {
        if let ExprKind::Binary(BinOp::And, left, right) = &expr.kind {
            let mut jumps = self.jump_unless(left);
            jumps.extend(self.jump_unless(right));
            return jumps;
        }
        self.scoped(|c| {
            let (cond, ty) = c.operand(expr);
            c.expect(expr.span, &Type::Bool, &ty);
            // Merge a comparison with the jump after it.
            if matches!(expr.kind, ExprKind::Binary(..)) {
                let fused = match c.frame().code.last().copied() {
                    Some(Op::LtInt { a, b, .. }) => Some(Op::UnlessLt { a, b, to: 0 }),
                    Some(Op::LeInt { a, b, .. }) => Some(Op::UnlessLe { a, b, to: 0 }),
                    Some(Op::LtImm { a, imm, .. }) => Some(Op::UnlessLtImm { a, imm, to: 0 }),
                    Some(Op::GtImm { a, imm, .. }) => Some(Op::UnlessGtImm { a, imm, to: 0 }),
                    Some(Op::EqImm { a, imm, .. }) => Some(Op::UnlessEqImm { a, imm, to: 0 }),
                    Some(Op::NeImm { a, imm, .. }) => Some(Op::UnlessNeImm { a, imm, to: 0 }),
                    _ => None,
                };
                // `a || b < c` ends in a comparison too, but not only in one.
                let whole = !matches!(expr.kind, ExprKind::Binary(BinOp::Or, ..));
                if let Some(fused) = fused.filter(|_| whole) {
                    let at = c.here() - 1;
                    c.frame().code[at] = fused;
                    return vec![at];
                }
            }
            vec![c.emit(Op::JumpUnless { cond, to: 0 }, expr.span)]
        })
    }

    pub(super) fn loop_body(&mut self, body: &Block<'s>) {
        let ty = self.block(body, None, DISCARD);
        if let Some(tail) = &body.tail {
            self.expect_unit(tail.span, &ty);
        }
    }

    /// Returns whether the loop had a `break`.
    pub(super) fn end_loop(&mut self, next: usize) -> bool {
        let Some(current) = self.frame().loops.pop() else {
            return false;
        };
        let breaks = !current.breaks.is_empty();
        self.patch(current.continues, next);
        self.patch_here(current.breaks);
        breaks
    }

    pub(super) fn for_loop(
        &mut self,
        name: Name<'s>,
        value: Option<Name<'s>>,
        iter: &Iter<'s>,
        body: &Block<'s>,
        span: Span,
    ) {
        // Where a map is, to look up the value of each key.
        let map = self.alloc(span);
        let base = self.alloc(span);
        let second = self.alloc(span);
        let item = self.alloc(span);
        let mut values = Type::Unknown;
        let (ty, op) = match iter {
            Iter::List(list) => {
                let ty = self.expr(list, None, base);
                let ty = match (self.types.resolve(&ty), value) {
                    (Type::Map(of), Some(_)) => {
                        self.emit(
                            Op::Copy {
                                dst: map,
                                src: base,
                            },
                            span,
                        );
                        values = of.1.clone();
                        self.keys(base, span);
                        of.0.clone()
                    }
                    (Type::Set(key), None) => {
                        self.keys(base, span);
                        Type::clone(&key)
                    }
                    (Type::Map(_), None) => {
                        let diag = Diag::new(name.span, "a map has keys and values");
                        self.diags
                            .push(diag.help("write `for (key, value) in map`, or use `.keys()`"));
                        Type::Unknown
                    }
                    (Type::Unknown, _) => Type::Unknown,
                    (ty, Some(_)) => {
                        let ty = self.show(&ty);
                        let message = format!("`{ty}` has one value at a time, not two");
                        self.error(name.span, message);
                        Type::Unknown
                    }
                    (ty, None) => self.item_type(&ty, list.span),
                };
                self.int(0, second, span);
                (ty, Op::ForList { base, to: 0 })
            }
            Iter::Range {
                from,
                to,
                inclusive,
            } => {
                if let Some(name) = value {
                    self.error(
                        name.span,
                        "a range has one value at a time, not two".to_owned(),
                    );
                }
                let ty = self.expr(from, None, base);
                self.expect(from.span, &Type::Int, &ty);
                let ty = self.expr(to, None, second);
                self.expect(to.span, &Type::Int, &ty);
                if *inclusive {
                    let op = Op::AddImm {
                        dst: second,
                        a: second,
                        imm: 1,
                    };
                    self.emit(op, to.span);
                }
                (Type::Int, Op::ForInt { base, to: 0 })
            }
        };
        let enter = self.emit(Op::Jump { to: 0 }, span);
        let start = self.here();
        self.frame().loops.push(Loop::default());
        self.frame().locals.push(Local {
            name: name.text,
            reg: item,
            ty,
            mutable: false,
        });
        let locals = self.frame().locals.len();
        if let Some(name) = value {
            let reg = self.alloc(span);
            let args = self.alloc(span);
            let key = self.alloc(span);
            self.emit(
                Op::Copy {
                    dst: args,
                    src: map,
                },
                span,
            );
            self.emit(
                Op::Copy {
                    dst: key,
                    src: item,
                },
                span,
            );
            let op = Op::Builtin {
                dst: reg,
                base: args,
                id: Builtin::MapGet,
            };
            self.emit(op, span);
            let name = name.text;
            self.frame().locals.push(Local {
                name,
                reg,
                ty: values,
                mutable: false,
            });
        }
        self.loop_body(body);
        self.frame().locals.truncate(locals - 1);
        let next = self.here();
        self.patch(vec![enter], next);
        let again = self.emit(op, span);
        self.patch(vec![again], start);
        self.end_loop(next);
        if value.is_some() {
            // Let go of the map, so that changing it is cheap.
            self.emit(Op::Unit { dst: map }, span);
        }
    }

    /// Replaces a map or a set with a list of its keys.
    fn keys(&mut self, reg: Reg, span: Span) {
        let id = Builtin::MapKeys;
        self.emit(
            Op::Builtin {
                dst: reg,
                base: reg,
                id,
            },
            span,
        );
    }
}

/// `output()?.exit_ok()?`, which has looked at the status.
fn is_exit_ok(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Try(inner)
        if matches!(&inner.kind, ExprKind::Method(_, name, _) if name.text == "exit_ok"))
}
