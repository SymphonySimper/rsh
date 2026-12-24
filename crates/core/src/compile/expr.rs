//! Expressions.

use crate::ast::{BinOp, Expr, ExprKind, StrPart};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::ids::Builtin;
use crate::types::Type;
use crate::value::Value;

use super::{Compiler, DISCARD, Found, Loop};

impl<'s> Compiler<'s> {
    /// Compiles `expr` so that its value ends up in `dst`.
    ///
    /// `want` is a hint for closures and commands; the caller still checks the
    /// returned type.
    pub(super) fn expr(&mut self, expr: &Expr<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let control = matches!(
            expr.kind,
            ExprKind::Block(_)
                | ExprKind::If(..)
                | ExprKind::Match(..)
                | ExprKind::While(..)
                | ExprKind::Loop(_)
                | ExprKind::For(..)
                | ExprKind::Assign { .. }
                | ExprKind::Return(_)
                | ExprKind::Break
                | ExprKind::Continue
        );
        let ty = self.scoped(|c| {
            let dst = if dst == DISCARD && !control {
                c.alloc(expr.span)
            } else {
                dst
            };
            c.expr_kind(expr, want, dst)
        });
        if let Type::Option(inner) | Type::Result(inner) = &ty
            && !matches!(**inner, Type::Unit | Type::Str | Type::Int)
        {
            self.nest_later.push((expr.span, ty.clone()));
        }
        ty
    }

    /// Like `expr`, but reads variables where they are instead of copying.
    pub(super) fn operand(&mut self, expr: &Expr<'s>) -> (Reg, Type) {
        match &expr.kind {
            ExprKind::Name(name) => {
                if let Some(Found::Local(reg, ty, _)) = self.lookup(name) {
                    return (reg, ty);
                }
            }
            ExprKind::Try(inner) => {
                let (reg, ty) = self.operand(inner);
                return (reg, self.try_op(&ty, reg, expr.span));
            }
            _ => {}
        }
        let reg = self.alloc(expr.span);
        let ty = self.expr(expr, None, reg);
        (reg, ty)
    }

    fn expr_kind(&mut self, expr: &Expr<'s>, want: Option<&Type>, dst: Reg) -> Type {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Unit => {
                self.emit(Op::Unit { dst }, span);
                Type::Unit
            }
            ExprKind::Int(value) => {
                self.int(*value, dst, span);
                Type::Int
            }
            ExprKind::Float(value) => {
                self.constant(Value::Float(*value), dst, span);
                Type::Float
            }
            ExprKind::Bool(value) => {
                self.emit(Op::Bool { dst, value: *value }, span);
                Type::Bool
            }
            ExprKind::Str(parts) => {
                self.string(parts, dst, span);
                Type::Str
            }
            ExprKind::Name(name) => self.name(name, dst, span),
            ExprKind::List(items) => {
                let item = self.types.fresh();
                let base = self.frame().next;
                for value in items {
                    let reg = self.alloc(value.span);
                    let ty = self.expr(value, None, reg);
                    self.expect(value.span, &item, &ty);
                }
                let len = items.len() as u16;
                self.emit(Op::List { dst, base, len }, span);
                Type::list(item)
            }
            ExprKind::Neg(inner) => {
                let (src, ty) = self.operand(inner);
                match self.types.resolve(&ty) {
                    Type::Float => {
                        self.emit(Op::NegFloat { dst, src }, span);
                        Type::Float
                    }
                    Type::Unknown => Type::Unknown,
                    ty => {
                        self.expect(inner.span, &Type::Int, &ty);
                        self.emit(Op::NegInt { dst, src }, span);
                        Type::Int
                    }
                }
            }
            ExprKind::Not(inner) => {
                let (src, ty) = self.operand(inner);
                self.expect(inner.span, &Type::Bool, &ty);
                self.emit(Op::Not { dst, src }, span);
                Type::Bool
            }
            ExprKind::Binary(op @ (BinOp::And | BinOp::Or), left, right) => {
                let ty = self.expr(left, None, dst);
                self.expect(left.span, &Type::Bool, &ty);
                let jump = if *op == BinOp::And {
                    Op::JumpUnless { cond: dst, to: 0 }
                } else {
                    Op::JumpIf { cond: dst, to: 0 }
                };
                let done = self.emit(jump, span);
                let ty = self.expr(right, None, dst);
                self.expect(right.span, &Type::Bool, &ty);
                self.patch_here(vec![done]);
                Type::Bool
            }
            ExprKind::Binary(op, left, right) => self.binary(*op, left, right, dst, span),
            ExprKind::Assign { target, op, value } => {
                self.assign(target, *op, value, span);
                if dst != DISCARD {
                    self.emit(Op::Unit { dst }, span);
                }
                Type::Unit
            }
            ExprKind::Call(callee, args) => self.call(callee, args, dst, span),
            ExprKind::Method(recv, name, args) => self.method(recv, *name, args, dst, span),
            ExprKind::Field(object, name) => {
                let (src, ty) = self.operand(object);
                if matches!(self.types.resolve(&ty), Type::Error) {
                    let (id, ty) = match name.text {
                        "message" => (Builtin::ErrorMessage, Type::Str),
                        "code" => (Builtin::ErrorCode, Type::Int),
                        _ => {
                            let message = format!("`Error` has no field `{}`", name.text);
                            self.diags.push(
                                Diag::new(name.span, message).help("it has `message` and `code`"),
                            );
                            return Type::Unknown;
                        }
                    };
                    let base = self.alloc(span);
                    self.emit(Op::Copy { dst: base, src }, span);
                    self.emit(Op::Builtin { dst, base, id }, span);
                    return ty;
                }
                match self.field(&ty, *name) {
                    Some((index, ty)) => {
                        self.emit(Op::Field { dst, src, index }, span);
                        ty
                    }
                    None => Type::Unknown,
                }
            }
            ExprKind::Index(list, index) => {
                let (src, ty) = self.operand(list);
                let (index_reg, index_ty) = self.operand(index);
                self.expect(index.span, &Type::Int, &index_ty);
                let op = Op::Index {
                    dst,
                    src,
                    index: index_reg,
                };
                self.emit(op, span);
                self.item_type(&ty, list.span)
            }
            ExprKind::StructLit(name, fields) => self.struct_lit(*name, fields, dst, span),
            ExprKind::Path(owner, name, args) => {
                let Some(Type::Enum(index)) = self.named.get(owner.text).cloned() else {
                    return self.module_call(*owner, *name, args.as_deref(), dst, span);
                };
                let Some((payload, shape)) = self.variant(index, *name) else {
                    return Type::Unknown;
                };
                let base = self.args(
                    span,
                    name.text,
                    &payload,
                    args.as_deref().unwrap_or_default(),
                );
                self.emit(Op::Shape { dst, base, shape }, span);
                Type::Enum(index)
            }
            ExprKind::Block(block) => self.block(block, want, dst),
            ExprKind::If(cond, then, otherwise) => {
                let locals = self.frame().locals.len();
                let skip = self.cond(cond);
                let ty = self.block(then, want, dst);
                self.frame().locals.truncate(locals);
                let Some(otherwise) = otherwise else {
                    if let Some(tail) = &then.tail {
                        self.expect_unit(tail.span, &ty);
                    }
                    if dst == DISCARD {
                        self.patch_here(skip);
                    } else {
                        let done = self.emit(Op::Jump { to: 0 }, span);
                        self.patch_here(skip);
                        self.emit(Op::Unit { dst }, span);
                        self.patch_here(vec![done]);
                    }
                    return Type::Unit;
                };
                let done = self.emit(Op::Jump { to: 0 }, span);
                self.patch_here(skip);
                let other = self.expr(otherwise, want, dst);
                self.patch_here(vec![done]);
                self.join(tail_span(otherwise), ty, other)
            }
            ExprKind::Match(value, arms) => self.matching(value, arms, want, dst, span),
            ExprKind::While(cond, body) => {
                let start = self.here();
                let locals = self.frame().locals.len();
                let exit = self.cond(cond);
                self.frame().loops.push(Loop::default());
                self.loop_body(body);
                self.frame().locals.truncate(locals);
                self.emit(Op::Jump { to: start as u32 }, span);
                self.patch_here(exit);
                self.end_loop(start);
                self.unit(dst, span)
            }
            ExprKind::Loop(body) => {
                let start = self.here();
                self.frame().loops.push(Loop::default());
                self.loop_body(body);
                self.emit(Op::Jump { to: start as u32 }, span);
                if self.end_loop(start) {
                    self.unit(dst, span)
                } else {
                    Type::Never
                }
            }
            ExprKind::For(name, iter, body) => {
                self.for_loop(*name, iter, body, span);
                self.unit(dst, span)
            }
            ExprKind::Return(value) => {
                let ret = self.frame().ret.clone();
                let src = self.alloc(span);
                match value {
                    Some(value) => {
                        let ty = self.expr(value, Some(&ret), src);
                        self.expect(value.span, &ret, &ty);
                    }
                    None => {
                        self.expect(span, &ret, &Type::Unit);
                        self.emit(Op::Unit { dst: src }, span);
                    }
                }
                self.emit(Op::Return { src }, span);
                Type::Never
            }
            ExprKind::Break | ExprKind::Continue => {
                if self.frame().loops.is_empty() {
                    self.error(span, "this only works inside a loop".to_owned());
                    return Type::Never;
                }
                let jump = self.emit(Op::Jump { to: 0 }, span);
                if let Some(current) = self.frame().loops.last_mut() {
                    if matches!(expr.kind, ExprKind::Break) {
                        current.breaks.push(jump);
                    } else {
                        current.continues.push(jump);
                    }
                }
                Type::Never
            }
            ExprKind::Closure(params, body) => self.closure(params, body, want, dst, span),
            ExprKind::Try(inner) => {
                let ty = self.expr(inner, None, dst);
                self.try_op(&ty, dst, span)
            }
            ExprKind::Command(command) => {
                // `$(make)` as the last line of a `Result<()>` function.
                let streams = matches!(want.map(|t| self.types.resolve(t)), Some(Type::Result(t))
                    if self.types.resolve(&t) == Type::Unit);
                self.command(command, span, !streams, dst)
            }
        }
    }

    fn unit(&mut self, dst: Reg, span: Span) -> Type {
        if dst != DISCARD {
            self.emit(Op::Unit { dst }, span);
        }
        Type::Unit
    }

    pub(super) fn string(&mut self, parts: &[StrPart<'s>], dst: Reg, span: Span) {
        if let [] | [StrPart::Text(_)] = parts {
            let text = match parts.first() {
                Some(StrPart::Text(text)) => text.clone(),
                _ => String::new(),
            };
            return self.constant(Value::str(text), dst, span);
        }
        let base = self.frame().next;
        for part in parts {
            let reg = self.alloc(span);
            match part {
                StrPart::Text(text) => self.constant(Value::str(text.clone()), reg, span),
                StrPart::Expr(expr) => {
                    let ty = self.expr(expr, None, reg);
                    self.show_later.push((expr.span, ty));
                }
            }
        }
        let len = parts.len() as u16;
        self.emit(Op::Concat { dst, base, len }, span);
    }
}

/// The part of a branch that decides its type, for pointing at.
pub(super) fn tail_span(expr: &Expr) -> Span {
    match &expr.kind {
        ExprKind::Block(block) => match &block.tail {
            Some(tail) => tail_span(tail),
            None => block.span,
        },
        _ => expr.span,
    }
}

/// Whether evaluating this could assign to a variable.
pub(super) fn has_block(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Unit
        | ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Name(_)
        | ExprKind::Closure(..) => false,
        ExprKind::Neg(e) | ExprKind::Not(e) | ExprKind::Try(e) | ExprKind::Field(e, _) => {
            has_block(e)
        }
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => has_block(a) || has_block(b),
        ExprKind::Call(callee, args) => has_block(callee) || args.iter().any(has_block),
        ExprKind::Method(recv, name, args) => {
            name.text == "pop" || has_block(recv) || args.iter().any(has_block)
        }
        ExprKind::Str(parts) => parts
            .iter()
            .any(|part| matches!(part, StrPart::Expr(e) if has_block(e))),
        _ => true,
    }
}
