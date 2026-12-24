//! `cmd!(...)`, and commands at the prompt.

use crate::ast::{Command, Expr, ExprKind, Name, Stage, Word, WordPart};
use crate::bytecode::{CommandPlan, Op, PlanPart, PlanWord, Reg, StagePlan};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::{Compiler, Found};

impl<'s> Compiler<'s> {
    /// `cmd!("...")`: the value, which runs nothing yet.
    pub(super) fn cmd(&mut self, program: &Stage<'s>, span: Span, dst: Reg) -> Type {
        if let (false, [WordPart::Text(name)]) =
            (program.external, program.words[0].parts.as_slice())
        {
            self.check_program(name, program.words[0].span);
        }
        self.programs(std::slice::from_ref(program), false, span, dst);
        Type::Command
    }

    /// A command at the prompt, which runs now.
    pub(super) fn line(&mut self, command: &Command<'s>, span: Span, dst: Reg) -> Type {
        self.programs(&command.stages, true, span, dst);
        Type::result(Type::Unit)
    }

    fn programs(&mut self, programs: &[Stage<'s>], line: bool, span: Span, dst: Reg) {
        self.scoped(|c| {
            let base = c.frame().next;
            let index = c.commands.len() as u16;
            let mut stages = Vec::with_capacity(programs.len());
            for stage in programs {
                let words = stage.words.iter().map(|w| c.word(w, base)).collect();
                let redirects = stage.redirects.iter();
                let redirects = redirects
                    .map(|(kind, w)| (*kind, c.word(w, base)))
                    .collect();
                stages.push(StagePlan {
                    // `cmd!` is for programs, also at the prompt.
                    external: stage.external || !line,
                    words,
                    redirects,
                });
                if let [WordPart::Text(name)] = stage.words[0].parts.as_slice()
                    && c.systems.is_here()
                {
                    c.needs.push((name.clone(), stage.words[0].span, index));
                }
            }
            let args = c.frame().next - base;
            c.commands.push(CommandPlan { stages, line, args });
            c.emit(Op::Command { dst, base, index }, span);
        });
    }

    /// What a command cannot do because of what comes before it.
    pub(super) fn check_pipe(&mut self, recv: &Expr<'s>, arg: &Expr<'s>) {
        if let Some(name) = calls(recv, &["write", "append"]) {
            let message = "nothing is left for the pipe: the output goes to a file";
            let diag = Diag::new(name.span, message);
            self.diags.push(diag.help("write the file at the end"));
        }
        if let Some(name) = calls(arg, &["input"]) {
            let message = "this program already reads from the pipe";
            let diag = Diag::new(name.span, message);
            self.diags
                .push(diag.help("give the input to the first program"));
        }
    }

    /// Whether `.append(...)` on this may add output to a file, and not items
    /// to a list, which has to be in a variable.
    pub(super) fn may_be_command(&mut self, recv: &Expr<'s>) -> bool {
        match &recv.kind {
            ExprKind::Cmd(_) | ExprKind::Method(..) | ExprKind::Call(..) => true,
            ExprKind::Name(name) => match self.lookup(name) {
                Some(Found::Local(_, ty, _) | Found::Capture(_, ty)) => {
                    self.types.resolve(&ty) == Type::Command
                }
                None => false,
            },
            _ => false,
        }
    }

    /// Commands of the shell are only short for functions, which a script calls
    /// itself. The programs with these names are slow to start, and missing on
    /// Windows.
    fn check_program(&mut self, name: &str, span: Span) {
        let known = signatures::COMMANDS.iter().find(|(own, _)| *own == name);
        let Some((_, function)) = known else {
            return;
        };
        let other = match name {
            "echo" => "`.input(text)` to pass text to a program".to_owned(),
            _ => format!("`^{name}` for the program with this name"),
        };
        let help = format!("use `{function}(...)`, or {other}");
        let diag = Diag::new(
            span,
            format!("`{name}` is a command of the shell, not for scripts"),
        );
        self.diags.push(diag.help(help));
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
                                Type::Command => diag.help(
                                    "use its output: `.output()?.exit_ok()?.stdout.trim_end()`",
                                ),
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

/// The call of one of these methods, in a chain such as `a.write(b).env(c, d)`.
fn calls<'s>(expr: &Expr<'s>, names: &[&str]) -> Option<Name<'s>> {
    match &expr.kind {
        ExprKind::Method(_, name, _) if names.contains(&name.text) => Some(*name),
        ExprKind::Method(recv, ..) => calls(recv, names),
        _ => None,
    }
}
