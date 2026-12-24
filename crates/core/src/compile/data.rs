//! Structs, enums and what is in them.

use crate::ast::{Expr, Name, Path};
use crate::bytecode::{Op, Reg};
use crate::diag::{Diag, Span};
use crate::signatures;
use crate::types::Type;

use super::Compiler;
use super::names::closest;

impl<'s> Compiler<'s> {
    pub(super) fn struct_lit(
        &mut self,
        path: &Path<'s>,
        fields: &[(Name<'s>, Expr<'s>)],
        dst: Reg,
        span: Span,
    ) -> Type {
        let name = path.name;
        let index = match self.find_type(&path.outer, name) {
            Ok(Type::Struct(index)) => index,
            Ok(_) => {
                self.error(name.span, format!("`{}` is not a struct", name.text));
                return Type::Unknown;
            }
            Err(diag) => {
                self.diags.push(diag);
                return Type::Unknown;
            }
        };
        let info = &self.structs[index as usize];
        let shape = info.shape;
        let defined = info.fields.clone();
        let base = self.frame().next;
        for _ in &defined {
            self.alloc(span);
        }
        let mut given = vec![false; defined.len()];
        for (field, value) in fields {
            let ty = Type::Struct(index);
            let Some((at, want)) = self.field(&ty, *field) else {
                continue;
            };
            if std::mem::replace(&mut given[at as usize], true) {
                self.error(field.span, format!("field `{}` is given twice", field.text));
            }
            let got = self.expr(value, Some(&want), base + at);
            self.expect(value.span, &want, &got);
        }
        let missing: Vec<String> = defined
            .iter()
            .zip(&given)
            .filter(|(_, given)| !**given)
            .map(|((field, _), _)| format!("`{field}`"))
            .collect();
        if !missing.is_empty() {
            let message = format!("`{}` is missing {}", name.text, missing.join(", "));
            self.error(name.span, message);
        }
        self.emit(Op::Shape { dst, base, shape }, span);
        Type::Struct(index)
    }

    pub(super) fn make_variant(
        &mut self,
        index: u16,
        name: Name<'s>,
        args: &[Expr<'s>],
        dst: Reg,
        span: Span,
    ) -> Type {
        let Some((payload, shape)) = self.variant(index, name) else {
            return Type::Unknown;
        };
        let base = self.args(span, name.text, &payload, args);
        self.emit(Op::Shape { dst, base, shape }, span);
        Type::Enum(index)
    }

    pub(super) fn field(&mut self, ty: &Type, name: Name<'s>) -> Option<(u16, Type)> {
        let ty = self.types.resolve(ty);
        let Type::Struct(index) = ty else {
            match ty {
                Type::Unknown | Type::Never => {}
                Type::Var(_) => self.unclear(name.span),
                _ => {
                    let ty_name = self.show(&ty);
                    let diag = Diag::new(
                        name.span,
                        format!("`{ty_name}` has no field `{}`", name.text),
                    );
                    self.diags.push(match ty {
                        Type::Option(_) | Type::Result(_) => {
                            diag.help("use the value inside with `?` or `match`")
                        }
                        _ if signatures::method(&ty, name.text, &mut self.types).is_some() => {
                            diag.help(format!("it is a method: `.{}()`", name.text))
                        }
                        _ => diag,
                    });
                }
            }
            return None;
        };
        let info = &self.structs[index as usize];
        if let Some(at) = info.fields.iter().position(|(f, _)| *f == name.text) {
            return Some((at as u16, info.fields[at].1.clone()));
        }
        let diag = Diag::new(
            name.span,
            format!("`{}` has no field `{}`", info.name, name.text),
        );
        let known: Vec<&str> = info.fields.iter().map(|(f, _)| *f).collect();
        self.diags.push(match closest(name.text, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None => diag,
        });
        None
    }

    pub(super) fn variant(&mut self, index: u16, name: Name<'s>) -> Option<(Vec<Type>, u16)> {
        let info = &self.enums[index as usize];
        if let Some(variant) = info.variants.iter().find(|v| v.name == name.text) {
            return Some((variant.payload.clone(), variant.shape));
        }
        let diag = Diag::new(
            name.span,
            format!("`{}` has no variant `{}`", info.name, name.text),
        );
        let known: Vec<&str> = info.variants.iter().map(|v| v.name).collect();
        self.diags.push(match closest(name.text, known) {
            Some(near) => diag.help(format!("did you mean `{near}`?")),
            None => diag,
        });
        None
    }

    pub(super) fn item_type(&mut self, list: &Type, span: Span) -> Type {
        match self.types.resolve(list) {
            Type::Unknown => Type::Unknown,
            Type::Str => {
                self.diags.push(
                    Diag::new(span, "text cannot be used as a list")
                        .help("use `.lines()` or `.split(...)`"),
                );
                Type::Unknown
            }
            Type::Map(_) => {
                let diag = Diag::new(span, "a map has keys, not positions");
                self.diags
                    .push(diag.help("use `.get(key)`, and `.insert(key, value)` to change it"));
                Type::Unknown
            }
            list => {
                let item = self.types.fresh();
                self.expect(span, &Type::list(item.clone()), &list);
                item
            }
        }
    }
}
