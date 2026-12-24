//! `$(...)`.

use crate::ast::{Command, Redirect, Word, WordPart};
use crate::bytecode::{CommandPlan, Op, PlanPart, PlanWord, Reg, StagePlan};
use crate::diag::{Diag, Span};
use crate::types::Type;

use super::Compiler;

impl<'s> Compiler<'s> {
    pub(super) fn command(
        &mut self,
        command: &Command<'s>,
        span: Span,
        capture: bool,
        dst: Reg,
    ) -> Type {
        self.scoped(|c| {
            let base = c.frame().next;
            let mut stages = Vec::with_capacity(command.stages.len());
            for stage in &command.stages {
                let program = &stage.words[0];
                if let [WordPart::Text(name)] = program.parts.as_slice() {
                    c.needs.push((name.clone(), program.span));
                }
                let words = stage.words.iter().map(|w| c.word(w, base)).collect();
                let redirects = stage.redirects.iter();
                let redirects = redirects
                    .map(|(kind, w)| (*kind, c.word(w, base)))
                    .collect();
                stages.push(StagePlan { words, redirects });
            }
            // Output sent to a file is not available to the script.
            let to_file = command.stages.last().is_some_and(|stage| {
                let mut redirects = stage.redirects.iter();
                redirects.any(|(kind, _)| *kind != Redirect::Read)
            });
            let index = c.commands.len() as u16;
            let args = c.frame().next - base;
            c.commands.push(CommandPlan {
                stages,
                capture: capture && !to_file,
                args,
            });
            c.emit(Op::Command { dst, base, index }, span);
            Type::result(if capture { Type::Str } else { Type::Unit })
        })
    }

    fn word(&mut self, word: &Word<'s>, base: Reg) -> PlanWord {
        let mut parts = Vec::with_capacity(word.parts.len());
        for part in &word.parts {
            parts.push(match part {
                WordPart::Text(text) => PlanPart::Text(text.clone()),
                WordPart::Home => PlanPart::Home,
                WordPart::Expr(expr) => {
                    let reg = self.alloc(expr.span);
                    let ty = self.expr(expr, None, reg);
                    match self.types.resolve(&ty) {
                        Type::Str
                        | Type::Path
                        | Type::Int
                        | Type::Float
                        | Type::Bool
                        | Type::Unknown => {}
                        Type::Var(_) => self.unclear(expr.span),
                        Type::List(_) => self.diags.push(
                            Diag::new(expr.span, "a list is not one argument")
                                .help("write `{..list}` to pass each item"),
                        ),
                        ty => {
                            let name = self.show(&ty);
                            let message = format!("`{name}` cannot be an argument");
                            let diag = Diag::new(expr.span, message);
                            self.diags.push(match ty {
                                Type::Option(_) | Type::Result(_) => {
                                    diag.help("use the value inside with `?`")
                                }
                                _ => diag,
                            });
                        }
                    }
                    PlanPart::Arg(reg - base)
                }
                WordPart::Splice(expr) => {
                    let reg = self.alloc(expr.span);
                    let ty = self.expr(expr, None, reg);
                    let ty = self.types.resolve(&ty);
                    let paths =
                        matches!(&ty, Type::List(item) if self.types.resolve(item) == Type::Path);
                    if !paths {
                        self.expect(expr.span, &Type::list(Type::Str), &ty);
                    }
                    PlanPart::Splice(reg - base)
                }
            });
        }
        PlanWord {
            parts,
            glob: word.glob,
        }
    }
}
