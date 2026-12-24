//! `match` and its patterns.

use crate::ast::{Arm, Expr, Name, Pat, PatKind};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::patterns;
use crate::types::Type;
use crate::value::Value;

use super::expr::tail_span;
use super::{Compiler, Local};

impl<'s> Compiler<'s> {
    pub(super) fn matching(
        &mut self,
        value: &Expr<'s>,
        arms: &[Arm<'s>],
        want: Option<&Type>,
        dst: Reg,
        span: Span,
    ) -> Type {
        let (reg, value_ty) = self.operand(value);
        let mut result = Type::Never;
        let mut done = Vec::new();
        for arm in arms {
            let next = self.frame().next;
            let locals = self.frame().locals.len();
            let mut fails = Vec::new();
            self.pattern(&arm.pat, reg, &value_ty, &mut fails);
            if let Some(guard) = &arm.guard {
                fails.extend(self.jump_unless(guard));
            }
            let ty = self.expr(&arm.body, want, dst);
            result = self.join(tail_span(&arm.body), result, ty);
            done.push(self.emit(Op::Jump { to: 0 }, arm.body.span));
            self.patch_here(fails);
            self.frame().locals.truncate(locals);
            self.frame().next = next;
        }
        self.patch_here(done);

        let rows = arms.iter().filter(|arm| arm.guard.is_none());
        let rows = rows.map(|arm| vec![&arm.pat]).collect();
        if let Some(missing) = patterns::missing(&self.types, &self.enums, rows, &[value_ty]) {
            let head = Span {
                start: span.start,
                end: value.span.end,
            };
            self.diags.push(
                Diag::new(
                    head,
                    format!("this `match` does not handle `{}`", missing.join(", ")),
                )
                .help("add an arm for it, or `_ => ...` for everything else"),
            );
        }
        result
    }

    /// Tests `reg` against a pattern and binds its names.
    pub(super) fn pattern(&mut self, pat: &Pat<'s>, reg: Reg, ty: &Type, fails: &mut Vec<usize>) {
        let span = pat.span;
        match &pat.kind {
            PatKind::Wild => {}
            PatKind::Bind(name) => {
                if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    self.diags.push(
                        Diag::new(span, format!("unknown variant `{name}`"))
                            .help(format!("write the enum too: `Name::{name}`")),
                    );
                    return;
                }
                let dst = self.alloc(span);
                self.emit(Op::Copy { dst, src: reg }, span);
                self.frame().locals.push(Local {
                    name,
                    reg: dst,
                    ty: ty.clone(),
                    mutable: false,
                });
            }
            PatKind::Int(value) => {
                self.expect(span, ty, &Type::Int);
                if let Ok(imm) = i16::try_from(*value) {
                    let op = Op::UnlessEqImm { a: reg, imm, to: 0 };
                    fails.push(self.emit(op, span));
                } else {
                    let want = self.alloc(span);
                    self.int(*value, want, span);
                    self.equal(reg, want, span, fails);
                }
            }
            PatKind::Bool(value) => {
                self.expect(span, ty, &Type::Bool);
                fails.push(self.emit(
                    if *value {
                        Op::JumpUnless { cond: reg, to: 0 }
                    } else {
                        Op::JumpIf { cond: reg, to: 0 }
                    },
                    span,
                ));
            }
            PatKind::Str(value) => {
                self.expect(span, ty, &Type::Str);
                let want = self.alloc(span);
                self.constant(Value::str(value.clone()), want, span);
                self.equal(reg, want, span, fails);
            }
            PatKind::Or(choices) => {
                let mut matched = Vec::new();
                for (i, choice) in choices.iter().enumerate() {
                    let locals = self.frame().locals.len();
                    let mut missed = Vec::new();
                    self.pattern(choice, reg, ty, &mut missed);
                    if self.frame().locals.len() > locals {
                        self.frame().locals.truncate(locals);
                        let message = "a pattern with `|` cannot name values".to_owned();
                        self.error(choice.span, message);
                    }
                    if i + 1 == choices.len() {
                        fails.extend(missed);
                    } else {
                        matched.push(self.emit(Op::Jump { to: 0 }, span));
                        self.patch_here(missed);
                    }
                }
                self.patch_here(matched);
            }
            PatKind::Variant(owner, name, args) => {
                self.variant_pattern(*owner, *name, args, reg, ty, fails, span);
            }
        }
    }

    fn equal(&mut self, a: Reg, b: Reg, span: Span, fails: &mut Vec<usize>) {
        let dst = self.alloc(span);
        self.emit(Op::Eq { dst, a, b }, span);
        fails.push(self.emit(Op::JumpUnless { cond: dst, to: 0 }, span));
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "all of them differ for each pattern"
    )]
    fn variant_pattern(
        &mut self,
        owner: Option<Name<'s>>,
        name: Name<'s>,
        args: &[Pat<'s>],
        reg: Reg,
        ty: &Type,
        fails: &mut Vec<usize>,
        span: Span,
    ) {
        if let Some(owner) = owner {
            let Some(Type::Enum(index)) = self.named.get(owner.text).cloned() else {
                self.error(owner.span, format!("unknown enum `{}`", owner.text));
                return;
            };
            self.expect(span, ty, &Type::Enum(index));
            let Some((payload, shape)) = self.variant(index, name) else {
                return;
            };
            if payload.len() != args.len() {
                let (want, got) = (payload.len(), args.len());
                self.error(
                    span,
                    format!("`{}` holds {want} values, not {got}", name.text),
                );
                return;
            }
            let op = Op::UnlessShape {
                src: reg,
                shape,
                to: 0,
            };
            fails.push(self.emit(op, span));
            for (i, (arg, ty)) in args.iter().zip(&payload).enumerate() {
                if matches!(arg.kind, PatKind::Wild) {
                    continue;
                }
                let dst = self.alloc(arg.span);
                let op = Op::Field {
                    dst,
                    src: reg,
                    index: i as u16,
                };
                self.emit(op, arg.span);
                self.pattern(arg, dst, ty, fails);
            }
            return;
        }

        let inner = self.types.fresh();
        let (op, whole, payload) = match name.text {
            "Some" => (
                Op::UnlessSome { src: reg, to: 0 },
                Type::option(inner.clone()),
                Some(inner),
            ),
            "None" => (
                Op::UnlessNone { src: reg, to: 0 },
                Type::option(inner),
                None,
            ),
            "Ok" => (
                Op::UnlessOk { src: reg, to: 0 },
                Type::result(inner.clone()),
                Some(inner),
            ),
            "Err" => (
                Op::UnlessErr { src: reg, to: 0 },
                Type::result(inner),
                Some(Type::Error),
            ),
            _ => {
                self.diags.push(
                    Diag::new(span, format!("unknown variant `{}`", name.text))
                        .help(format!("write the enum too: `Name::{}`", name.text)),
                );
                return;
            }
        };
        self.expect(span, ty, &whole);
        fails.push(self.emit(op, span));
        match (payload, args) {
            (Some(payload), [arg]) => self.pattern(arg, reg, &payload, fails),
            (None, []) => {}
            (Some(_), _) => self.error(span, format!("`{0}` holds 1 value: `{0}(x)`", name.text)),
            (None, _) => self.error(span, "`None` holds no value".to_owned()),
        }
    }
}
