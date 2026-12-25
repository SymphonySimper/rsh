//! Operators, including `/` for paths and `?`.

use crate::ast::{BinOp, Expr, ExprKind, StrPart};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::ids::Builtin;
use crate::types::Type;

use super::Compiler;
use super::expr::has_block;

impl<'s> Compiler<'s> {
    pub(super) fn binary(
        &mut self,
        op: BinOp,
        left: &Expr<'s>,
        right: &Expr<'s>,
        dst: Reg,
        span: Span,
    ) -> Type {
        // Reading a variable in place is only safe if the right side cannot
        // change it first, which takes a block.
        let (a, left_ty) = if has_block(right) {
            let reg = self.alloc(left.span);
            let ty = self.expr(left, None, reg);
            (reg, ty)
        } else {
            self.operand(left)
        };
        let compares = !matches!(
            op,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem
        );

        // `x + 1` and `x < 1` have instructions with the number built in.
        if let ExprKind::Int(value) = right.kind
            && self.types.unify(&left_ty, &Type::Int)
            && let Some(op) = immediate(op, dst, a, value)
        {
            self.emit(op, span);
            return if compares { Type::Bool } else { Type::Int };
        }

        if op == BinOp::Div && self.types.resolve(&left_ty) == Type::Path {
            return self.join_path(a, right, dst, span);
        }

        let (b, right_ty) = self.operand(right);
        let (l, r) = (self.types.resolve(&left_ty), self.types.resolve(&right_ty));
        if !self.types.unify(&l, &r) {
            let (l_name, r_name) = (self.show(&l), self.show(&r));
            let verb = if compares { "compare" } else { "combine" };
            let diag = Diag::new(span, format!("cannot {verb} `{l_name}` and `{r_name}`"));
            self.diags.push(match (&l, &r) {
                (Type::Option(_) | Type::Result(_), _) | (_, Type::Option(_) | Type::Result(_)) => {
                    diag.help("use the value inside with `?`, `match` or `unwrap_or`")
                }
                (Type::Path, Type::Str) | (Type::Str, Type::Path) if compares => {
                    diag.help("make the text a path with `path(...)`")
                }
                (Type::Path, _) if op == BinOp::Add => diag.help("join paths with `/`"),
                (Type::Str, Type::Path) if op == BinOp::Div => {
                    diag.help("start with a path: `path(...) / ...`")
                }
                (Type::Str, _) | (_, Type::Str) if !compares => {
                    diag.help("build text with `\"{a}{b}\"`")
                }
                (Type::Int, Type::Float) | (Type::Float, Type::Int) => {
                    diag.help("convert the `int` with `.to_float()`")
                }
                _ => diag,
            });
            return if compares { Type::Bool } else { Type::Unknown };
        }
        let ty = self.types.resolve(&l);
        let code = match (op, &ty) {
            (_, Type::Unknown | Type::Never) => None,
            (BinOp::Eq | BinOp::Ne, _) => {
                self.compare_later.push((span, ty.clone()));
                Some(if op == BinOp::Eq {
                    Op::Eq { dst, a, b }
                } else {
                    Op::Ne { dst, a, b }
                })
            }
            (BinOp::Add, Type::Int) => Some(Op::AddInt { dst, a, b }),
            (BinOp::Sub, Type::Int) => Some(Op::SubInt { dst, a, b }),
            (BinOp::Mul, Type::Int) => Some(Op::MulInt { dst, a, b }),
            (BinOp::Div, Type::Int) => Some(Op::DivInt { dst, a, b }),
            (BinOp::Rem, Type::Int) => Some(Op::RemInt { dst, a, b }),
            (BinOp::Add, Type::Float) => Some(Op::AddFloat { dst, a, b }),
            (BinOp::Sub, Type::Float) => Some(Op::SubFloat { dst, a, b }),
            (BinOp::Mul, Type::Float) => Some(Op::MulFloat { dst, a, b }),
            (BinOp::Div, Type::Float) => Some(Op::DivFloat { dst, a, b }),
            (BinOp::Rem, Type::Float) => Some(Op::RemFloat { dst, a, b }),
            (BinOp::Add, Type::Str) => Some(Op::AddStr { dst, a, b }),
            (BinOp::Lt, Type::Int) => Some(Op::LtInt { dst, a, b }),
            (BinOp::Le, Type::Int) => Some(Op::LeInt { dst, a, b }),
            (BinOp::Gt, Type::Int) => Some(Op::LtInt { dst, a: b, b: a }),
            (BinOp::Ge, Type::Int) => Some(Op::LeInt { dst, a: b, b: a }),
            (BinOp::Lt, Type::Float | Type::Str | Type::Duration) => Some(Op::Lt { dst, a, b }),
            (BinOp::Le, Type::Float | Type::Str | Type::Duration) => Some(Op::Le { dst, a, b }),
            (BinOp::Gt, Type::Float | Type::Str | Type::Duration) => {
                Some(Op::Lt { dst, a: b, b: a })
            }
            (BinOp::Ge, Type::Float | Type::Str | Type::Duration) => {
                Some(Op::Le { dst, a: b, b: a })
            }
            (_, Type::Var(_)) => {
                self.unclear(left.span);
                None
            }
            (BinOp::Div, Type::Str) => {
                self.diags.push(
                    Diag::new(span, "`str` values cannot be combined like this")
                        .help("to join paths, start with one: `path(...) / ...`"),
                );
                None
            }
            _ => {
                let name = self.show(&ty);
                let verb = if compares {
                    "ordered"
                } else {
                    "combined like this"
                };
                self.error(span, format!("`{name}` values cannot be {verb}"));
                None
            }
        };
        if let Some(code) = code {
            self.emit(code, span);
        }
        if compares { Type::Bool } else { ty }
    }

    /// `left / right` for paths.
    fn join_path(&mut self, left: Reg, right: &Expr<'s>, dst: Reg, span: Span) -> Type {
        let base = self.alloc(span);
        self.emit(
            Op::Copy {
                dst: base,
                src: left,
            },
            span,
        );
        let more = self.alloc(right.span);
        let ty = self.expr(right, None, more);
        self.expect(right.span, &Type::Str, &ty);
        self.check_path(right, true);
        let id = Builtin::PathJoin;
        self.emit(Op::Builtin { dst, base, id }, span);
        Type::Path
    }

    /// Finds mistakes in a path that is written out.
    pub(super) fn check_path(&mut self, expr: &Expr<'s>, joined: bool) {
        let ExprKind::Str(parts) = &expr.kind else {
            return;
        };
        let text = match parts.first() {
            None => "",
            Some(StrPart::Text(text)) => text,
            Some(StrPart::Expr(_)) => return,
        };
        let diag = |message| Diag::new(expr.span, message);
        self.diags.push(if text.is_empty() {
            diag("a path cannot be empty").help("the current directory is `path(\".\")`")
        } else if joined && text.starts_with('/') {
            diag("a path that starts at the root cannot be joined to another")
                .help("remove the `/` at the start")
        } else if text == "~" || text.starts_with("~/") {
            diag("`~` is only a name here").help("write `env::home() / \"...\"`")
        } else {
            return;
        });
    }

    pub(super) fn unclear(&mut self, span: Span) {
        self.diags.push(
            Diag::new(span, "the type of this is not known yet")
                .help("add a type, such as `let x: int = ...` or `|x: str| ...`"),
        );
    }

    pub(super) fn try_op(&mut self, ty: &Type, src: Reg, span: Span) -> Type {
        let ret = self.frame().ret.clone();
        let (op, value, ret_like, name) = match self.types.resolve(ty) {
            Type::Result(value) => {
                let any = Type::result(self.types.fresh());
                (Op::TryOk { src }, value, any, "Result")
            }
            Type::Option(value) => {
                let any = Type::option(self.types.fresh());
                (Op::TrySome { src }, value, any, "Option")
            }
            Type::Unknown | Type::Never => return Type::Unknown,
            Type::Var(_) => {
                self.unclear(span);
                return Type::Unknown;
            }
            other => {
                let other = self.show(&other);
                self.error(
                    span,
                    format!("`?` needs a `Result` or `Option`, not `{other}`"),
                );
                return Type::Unknown;
            }
        };
        if !self.types.unify(&ret, &ret_like) {
            let ret = self.show(&ret);
            let at = Span {
                start: span.end - 1,
                end: span.end,
            };
            let diag = Diag::new(at, format!("`?` on a `{name}` cannot return from here"));
            self.diags.push(diag.help(if ret.starts_with("Result") {
                "turn `None` into an error first: `.ok_or(\"message\")?`".to_owned()
            } else {
                format!("this function returns `{ret}`; make it return `{name}<...>`")
            }));
        }
        self.emit(op, span);
        Type::clone(&value)
    }
}

/// An instruction with the right-hand number built in, if there is one.
fn immediate(op: BinOp, dst: Reg, a: Reg, value: i64) -> Option<Op> {
    let imm = |value: Option<i64>| value.and_then(|v| i16::try_from(v).ok());
    let same = imm(Some(value));
    Some(match op {
        BinOp::Add => Op::AddImm { dst, a, imm: same? },
        BinOp::Sub => {
            let imm = imm(value.checked_neg())?;
            Op::AddImm { dst, a, imm }
        }
        BinOp::Lt => Op::LtImm { dst, a, imm: same? },
        BinOp::Gt => Op::GtImm { dst, a, imm: same? },
        BinOp::Le => {
            let imm = imm(value.checked_add(1))?;
            Op::LtImm { dst, a, imm }
        }
        BinOp::Ge => {
            let imm = imm(value.checked_sub(1))?;
            Op::GtImm { dst, a, imm }
        }
        BinOp::Eq => Op::EqImm { dst, a, imm: same? },
        BinOp::Ne => Op::NeImm { dst, a, imm: same? },
        _ => return None,
    })
}
