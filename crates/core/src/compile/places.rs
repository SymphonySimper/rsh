//! Changing variables, fields and items in place.

use crate::ast::{BinOp, Expr, ExprKind, Name};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::ids::Builtin;
use crate::signatures;
use crate::types::Type;

use super::{Compiler, DISCARD, Found};

impl<'s> Compiler<'s> {
    pub(super) fn assign(
        &mut self,
        target: &Expr<'s>,
        op: Option<BinOp>,
        value: &Expr<'s>,
        span: Span,
    ) {
        let Some((place, ty)) = self.place(target) else {
            self.expr(value, None, DISCARD);
            return;
        };
        let known = self.types.resolve(&ty);
        if let Place::Local(reg) = place {
            // Arithmetic and calls write their result last, so they can go
            // straight into the variable.
            let direct = match (&value.kind, op) {
                (_, Some(BinOp::Add)) if known == Type::Str => {
                    let (src, got) = self.operand(value);
                    self.expect(value.span, &Type::Str, &got);
                    self.emit(Op::AppendStr { dst: reg, src }, span);
                    return;
                }
                (_, Some(op)) => {
                    let got = self.binary(op, target, value, reg, span);
                    self.expect(span, &ty, &got);
                    return;
                }
                (ExprKind::Binary(op, ..), None) => !matches!(op, BinOp::And | BinOp::Or),
                (ExprKind::Call(..) | ExprKind::Int(_) | ExprKind::Bool(_), None) => true,
                _ => false,
            };
            let dst = if direct { reg } else { self.alloc(span) };
            let got = self.expr(value, Some(&ty), dst);
            self.expect(value.span, &ty, &got);
            if !direct {
                self.emit(Op::Take { dst: reg, src: dst }, span);
            }
            return;
        }
        let src = self.alloc(span);
        let got = match op {
            Some(op) => self.binary(op, target, value, src, span),
            None => self.expr(value, Some(&ty), src),
        };
        self.expect(value.span, &ty, &got);
        match place {
            Place::Local(_) => {}
            Place::Field(object, index) => {
                let object_reg = self.open(&object, span);
                let op = Op::SetField {
                    dst: object_reg,
                    index,
                    src,
                };
                self.emit(op, span);
                self.close(&object, object_reg, span);
            }
            Place::Index(list, index) => {
                let list_reg = self.open(&list, span);
                let op = Op::SetIndex {
                    dst: list_reg,
                    index,
                    src,
                };
                self.emit(op, span);
                self.close(&list, list_reg, span);
            }
        }
    }

    /// Resolves what is being changed, computing any indexes on the way.
    fn place(&mut self, expr: &Expr<'s>) -> Option<(Place, Type)> {
        match &expr.kind {
            ExprKind::Name(name) => match self.lookup(name) {
                Some(Found::Local(reg, ty, true)) => Some((Place::Local(reg), ty)),
                Some(Found::Local(..)) => {
                    self.diags.push(
                        Diag::new(expr.span, format!("`{name}` cannot be changed"))
                            .help(format!("declare it with `mut {name}`")),
                    );
                    None
                }
                Some(Found::Capture(..)) => {
                    self.diags.push(
                        Diag::new(
                            expr.span,
                            format!("a closure cannot change `{name}`: it has its own copy"),
                        )
                        .help("use a `for` loop, or return the new value"),
                    );
                    None
                }
                None if self.statics.contains_key(&(self.module, *name)) => {
                    let diag = Diag::new(expr.span, format!("`{name}` cannot be changed"));
                    self.diags
                        .push(diag.help(format!("change a copy: `let mut copy = {name};`")));
                    None
                }
                None => {
                    self.unknown_name(expr.span, name, false);
                    None
                }
            },
            ExprKind::Field(object, name) => {
                let (place, ty) = self.place(object)?;
                let (index, ty) = self.field(&ty, *name)?;
                Some((Place::Field(Box::new(place), index), ty))
            }
            ExprKind::Index(list, index) => {
                let (place, ty) = self.place(list)?;
                let reg = self.alloc(index.span);
                let index_ty = self.expr(index, None, reg);
                let item = self.item_type(&ty, list.span);
                if self.types.resolve(&item) != Type::Unknown {
                    self.expect(index.span, &Type::Int, &index_ty);
                }
                Some((Place::Index(Box::new(place), reg), item))
            }
            ExprKind::Path(path, None) => {
                let name = path.name.text;
                self.error(expr.span, format!("`{name}` cannot be changed"));
                None
            }
            _ => {
                self.error(
                    expr.span,
                    "this cannot be changed: it is not a variable".to_owned(),
                );
                None
            }
        }
    }

    /// Takes the value at `place` out of whatever holds it, so that changing
    /// it does not copy it. `close` puts it back.
    fn open(&mut self, place: &Place, span: Span) -> Reg {
        let (outer, field, index) = match place {
            Place::Local(reg) => return *reg,
            Place::Field(object, index) => (object, true, *index),
            Place::Index(list, index) => (list, false, *index),
        };
        let src = self.open(outer, span);
        let dst = self.alloc(span);
        let op = if field {
            Op::TakeField { dst, src, index }
        } else {
            Op::TakeIndex { dst, src, index }
        };
        self.emit(op, span);
        dst
    }

    fn close(&mut self, place: &Place, reg: Reg, span: Span) {
        let (outer, field, index) = match place {
            Place::Local(_) => return,
            Place::Field(object, index) => (object, true, *index),
            Place::Index(list, index) => (list, false, *index),
        };
        // `open` allocated one register per level, innermost last.
        let dst = match **outer {
            Place::Local(local) => local,
            _ => reg - 1,
        };
        let op = if field {
            Op::SetField {
                dst,
                index,
                src: reg,
            }
        } else {
            Op::SetIndex {
                dst,
                index,
                src: reg,
            }
        };
        self.emit(op, span);
        self.close(outer, dst, span);
    }

    /// Methods that change their receiver. `None` if it is not that kind.
    pub(super) fn mutating(
        &mut self,
        recv: &Expr<'s>,
        name: Name<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Option<Type> {
        let (place, ty) = match self.place(recv) {
            Some(found) => found,
            None => return Some(Type::Unknown),
        };
        let ty = self.types.resolve(&ty);
        let (params, ret) = signatures::changing(&ty, name.text)?;
        if let Some(id) = match name.text {
            "insert" => Some(Builtin::Insert),
            "remove" => Some(Builtin::Remove),
            _ => None,
        } {
            // The map goes before the arguments, and back.
            let base = self.alloc(span);
            self.args(span, name.text, &params, args);
            let map = self.open(&place, span);
            self.emit(
                Op::Take {
                    dst: base,
                    src: map,
                },
                span,
            );
            self.emit(Op::Builtin { dst, base, id }, span);
            self.emit(
                Op::Take {
                    dst: map,
                    src: base,
                },
                span,
            );
            self.close(&place, map, span);
            return Some(ret);
        }
        let src = self.args(span, name.text, &params, args);
        let list = self.open(&place, span);
        let op = match name.text {
            "push" => Op::Push { list, src },
            "extend" => Op::Append { list, src },
            "push_str" => Op::AppendStr { dst: list, src },
            _ => Op::Pop { dst, list },
        };
        self.emit(op, span);
        self.close(&place, list, span);
        if ret == Type::Unit {
            self.emit(Op::Unit { dst }, span);
        }
        Some(ret)
    }
}

/// Somewhere a value can be changed in place, such as `a.items[2]`.
enum Place {
    Local(Reg),
    Field(Box<Place>, u16),
    Index(Box<Place>, Reg),
}
