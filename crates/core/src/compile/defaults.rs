//! Default values of parameters, as in `fn build(release: bool = false)`.

use crate::ast::{Expr, ExprKind, Param, StrPart};
use crate::bytecode::Reg;
use crate::diag::{Diag, Span};
use crate::paths;
use crate::types::Type;
use crate::value::Value;

use super::{Compiler, Frame, Signature};

impl<'s> Compiler<'s> {
    /// The defaults of the last parameters.
    pub(super) fn defaults(&mut self, params: &[Param<'s>], types: &[Type]) -> Vec<Value> {
        let mut values = Vec::new();
        for (param, ty) in params.iter().zip(types) {
            if let Some(default) = &param.default {
                values.push(self.default(default, ty));
            } else if !values.is_empty() {
                let message = format!("`{}` needs a default too", param.name.text);
                let diag = Diag::new(param.name.span, message);
                self.diags
                    .push(diag.help("parameters without one come first"));
            }
        }
        values
    }

    fn default(&mut self, expr: &Expr<'s>, ty: &Type) -> Value {
        let before = self.diags.len();
        // In a function that is thrown away, to check the type.
        self.frames.push(Frame::new(Type::Unit));
        let reg = self.alloc(expr.span);
        let got = self.expr(expr, Some(ty), reg);
        self.expect(expr.span, ty, &got);
        self.frames.pop();
        if self.diags.len() > before {
            return Value::Unit;
        }
        self.plain(expr).unwrap_or_else(|| {
            let diag = Diag::new(expr.span, "a default must be a plain value");
            self.diags.push(diag.help(
                "to compute it, use an `Option` with `None`, and `unwrap_or` in the function",
            ));
            Value::Unit
        })
    }

    /// The value of an expression that needs no code to run.
    fn plain(&self, expr: &Expr<'s>) -> Option<Value> {
        Some(match &expr.kind {
            ExprKind::Int(value) => Value::Int(*value),
            ExprKind::Float(value) => Value::Float(*value),
            ExprKind::Bool(value) => Value::Bool(*value),
            ExprKind::Neg(inner) => match self.plain(inner)? {
                Value::Int(value) => Value::Int(value.checked_neg()?),
                Value::Float(value) => Value::Float(-value),
                _ => return None,
            },
            ExprKind::Str(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        StrPart::Text(more) => text += more,
                        StrPart::Expr(_) => return None,
                    }
                }
                Value::str(text)
            }
            ExprKind::List(items) => Value::list(
                items
                    .iter()
                    .map(|item| self.plain(item))
                    .collect::<Option<_>>()?,
            ),
            ExprKind::Name("None") => Value::None,
            ExprKind::Call(callee, args) => {
                let (ExprKind::Name(name), [arg]) = (&callee.kind, args.as_slice()) else {
                    return None;
                };
                match (*name, self.plain(arg)?) {
                    // Stored without the `Some`.
                    ("Some", value) => value,
                    ("path", Value::Str(text)) => Value::str(paths::new(&text).ok()?.to_str()?),
                    _ => return None,
                }
            }
            ExprKind::Path(owner, name, None) => {
                let found = self.enums.iter().find(|e| e.name == owner.text)?;
                let variant = found.variants.iter().find(|v| v.name == name.text)?;
                Value::Tag(variant.shape)
            }
            _ => return None,
        })
    }

    /// Like `args`, but fills in the arguments that a call leaves out.
    pub(super) fn args_or_defaults(
        &mut self,
        span: Span,
        name: &str,
        function: &Signature,
        args: &[Expr<'s>],
    ) -> Reg {
        let most = function.params.len();
        let least = most - function.defaults.len().min(most);
        if least < most && !(least..=most).contains(&args.len()) {
            let got = args.len();
            self.error(
                span,
                format!("`{name}` takes {least} to {most} arguments, but got {got}"),
            );
            return self.frame().next;
        }
        let given = if least < most { args.len() } else { most };
        let base = self.args(span, name, &function.params[..given], args);
        for value in function.defaults.iter().skip(given - least) {
            let reg = self.alloc(span);
            self.constant(value.clone(), reg, span);
        }
        base
    }
}
