//! Writing instructions, and handing out registers.

use crate::ast::Param;
use crate::bytecode::{Func, Op, Reg};
use crate::diag::Span;
use crate::types::Type;
use crate::value::Value;

use super::{Compiler, Frame, Local};

impl<'s> Compiler<'s> {
    pub(super) fn frame(&mut self) -> &mut Frame<'s> {
        self.frames.last_mut().expect("compiling inside a function")
    }

    pub(super) fn emit(&mut self, op: Op, span: Span) -> usize {
        let frame = self.frame();
        frame.code.push(op);
        frame.pos.push(span.start);
        frame.code.len() - 1
    }

    pub(super) fn here(&mut self) -> usize {
        self.frame().code.len()
    }

    /// Points the jumps in `jumps` at `target`.
    pub(super) fn patch(&mut self, jumps: Vec<usize>, target: usize) {
        let mut too_far = None;
        let frame = self.frame();
        for at in jumps {
            match &mut frame.code[at] {
                Op::Jump { to }
                | Op::JumpIf { to, .. }
                | Op::JumpUnless { to, .. }
                | Op::UnlessSome { to, .. }
                | Op::UnlessNone { to, .. }
                | Op::UnlessOk { to, .. }
                | Op::UnlessErr { to, .. }
                | Op::ForInt { to, .. }
                | Op::ForList { to, .. } => *to = target as u32,
                Op::UnlessLt { to, .. }
                | Op::UnlessLe { to, .. }
                | Op::UnlessLtImm { to, .. }
                | Op::UnlessGtImm { to, .. }
                | Op::UnlessEqImm { to, .. }
                | Op::UnlessNeImm { to, .. }
                | Op::UnlessShape { to, .. } => match u16::try_from(target) {
                    Ok(target) => *to = target,
                    Err(_) => too_far = Some(frame.pos[at]),
                },
                op => unreachable!("{op:?} is not a jump"),
            }
        }
        if let Some(start) = too_far {
            let span = Span { start, end: start };
            self.error(span, "this function is too large: split it up".to_owned());
        }
    }

    pub(super) fn patch_here(&mut self, jumps: Vec<usize>) {
        let here = self.here();
        self.patch(jumps, here);
    }

    pub(super) fn alloc(&mut self, span: Span) -> Reg {
        let frame = self.frame();
        let reg = frame.next;
        // Leave room for the few registers that instructions count from a base.
        if reg >= Reg::MAX - 8 {
            self.error(span, "this function is too large: split it up".to_owned());
            self.frame().next = 0;
            return 0;
        }
        frame.next += 1;
        frame.regs = frame.regs.max(frame.next);
        reg
    }

    pub(super) fn constant(&mut self, value: Value, dst: Reg, span: Span) {
        let index = self.consts.len() as u32;
        self.consts.push(value);
        self.emit(Op::Const { dst, index }, span);
    }

    pub(super) fn int(&mut self, value: i64, dst: Reg, span: Span) {
        match i32::try_from(value) {
            Ok(value) => {
                self.emit(Op::Int { dst, value }, span);
            }
            Err(_) => self.constant(Value::Int(value), dst, span),
        }
    }

    pub(super) fn param(&mut self, param: &Param<'s>, ty: Type) {
        let reg = self.alloc(param.name.span);
        self.frame().params += 1;
        self.frame().locals.push(Local {
            name: param.name.text,
            reg,
            ty,
            mutable: param.mutable,
        });
    }

    pub(super) fn body(
        &mut self,
        ret: &Type,
        end: Span,
        compile: impl FnOnce(&mut Self, Reg) -> Type,
    ) {
        let dst = self.alloc(end);
        let ty = compile(self, dst);
        self.expect(end, ret, &ty);
        self.emit(Op::Return { src: dst }, end);
    }

    pub(super) fn end_function(&mut self) -> Option<Func> {
        let mut frame = self.frames.pop()?;
        frame.code.shrink_to_fit();
        frame.pos.shrink_to_fit();
        Some(Func {
            code: frame.code,
            pos: frame.pos,
            regs: frame.regs,
            params: frame.params,
            captures: frame.captures.len() as u16,
        })
    }
}
