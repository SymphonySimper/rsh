//! Functions, structs, enums and types.

use crate::ast::{
    Block, Enum, Expr, Function, Param, Script, Static, Struct, TypeExpr, TypeKind, Use,
};
use crate::diag::{Diag, Span};
use crate::lexer::Tok;

use super::{PResult, Parser};

impl<'s> Parser<'s> {
    pub(super) fn script(&mut self) -> PResult<Script<'s>> {
        let mut uses = Vec::new();
        let mut functions = Vec::new();
        let mut statics = Vec::new();
        let mut structs = Vec::new();
        let mut enums = Vec::new();
        let start = self.token.span;
        let mut stmts = Vec::new();
        let mut tail = None;
        while self.token.tok != Tok::Eof {
            if let Some(tail) = tail.take() {
                let tail: Box<Expr> = tail;
                return Err(Diag::new(
                    Span::new(tail.span.end as usize - 1, tail.span.end as usize),
                    "expected `;` after this",
                ));
            }
            match self.text() {
                "use" if self.at("use") => self.use_std(&mut uses)?,
                "fn" | "pub" | "#" if self.token.tok != Tok::RawStr => {
                    functions.push(self.function()?);
                }
                "static" if self.at("static") => statics.push(self.static_def()?),
                "const" if self.at("const") => {
                    let diag = Diag::new(self.token.span, "rsh has no `const`");
                    return Err(diag.help("use `static`, which is computed when it is first used"));
                }
                "struct" if self.at("struct") => structs.push(self.struct_def()?),
                "enum" if self.at("enum") => enums.push(self.enum_def()?),
                _ => self.stmt(&mut stmts, &mut tail)?,
            }
        }
        Ok(Script {
            uses,
            functions,
            statics,
            structs,
            enums,
            body: Block {
                span: self.since(start),
                stmts,
                tail,
            },
        })
    }

    /// `use std::fs;`, `use std::{fs, env};` or `use std::*;`
    fn use_std(&mut self, uses: &mut Vec<Use<'s>>) -> PResult<()> {
        self.advance()?;
        let library = self.name("`std`")?;
        if library.text != "std" {
            let diag = Diag::new(library.span, format!("unknown library `{}`", library.text));
            return Err(diag.help("everything built in is in `std`, as in `use std::fs;`"));
        }
        self.expect("::")?;
        if self.eat("*")? {
            uses.push(Use::All);
        } else if self.eat("{")? {
            let names = self.list("}", |p| p.name("a module"))?;
            uses.extend(names.into_iter().map(Use::Module));
        } else {
            uses.push(Use::Module(self.name("a module")?));
        }
        if self.at("::") {
            let diag = Diag::new(self.token.span, "`use` brings in whole modules");
            return Err(diag.help("write the module before each function, as in `fs::read(file)`"));
        }
        self.expect(";")
    }

    fn function(&mut self) -> PResult<Function<'s>> {
        let start = self.token.span;
        let systems = self.cfg()?;
        let public = self.eat("pub")?;
        if public && !self.at("fn") && self.token.tok != Tok::Eof {
            return Err(Diag::new(self.token.span, "only a function can be `pub`"));
        }
        if !self.at("fn") {
            return Err(self.unexpected("a function after `#[cfg(...)]`"));
        }
        self.advance()?;
        let name = self.name("a function name")?;
        let about = match public || name.text == "main" {
            true => comment(&self.lexer.src[..start.start as usize]),
            false => String::new(),
        };
        self.expect("(")?;
        let params = self.list(")", |p| {
            let mutable = p.eat("mut")?;
            let name = p.name("a parameter name")?;
            p.expect(":")?;
            let ty = Some(p.type_expr()?);
            if p.at("=") {
                let diag = Diag::new(p.token.span, "a parameter has no default value");
                return Err(
                    diag.help("make it an `Option`, and use `.unwrap_or(...)` in the function")
                );
            }
            Ok(Param { name, mutable, ty })
        })?;
        let ret = if self.eat("->")? {
            Some(self.type_expr()?)
        } else {
            None
        };
        let body = self.block()?;
        Ok(Function {
            span: self.since(start),
            systems,
            public,
            about,
            name,
            params,
            ret,
            body,
        })
    }

    fn static_def(&mut self) -> PResult<Static<'s>> {
        let start = self.token.span;
        self.advance()?;
        let name = self.name("a name")?;
        self.expect(":")?;
        let ty = self.type_expr()?;
        self.expect("=")?;
        let value = self.expr()?;
        self.expect(";")?;
        Ok(Static {
            span: self.since(start),
            name,
            ty,
            value,
        })
    }

    fn struct_def(&mut self) -> PResult<Struct<'s>> {
        let start = self.token.span;
        self.advance()?;
        let name = self.name("a struct name")?;
        self.expect("{")?;
        let fields = self.list("}", |p| {
            let field = p.name("a field name")?;
            p.expect(":")?;
            Ok((field, p.type_expr()?))
        })?;
        Ok(Struct {
            span: self.since(start),
            name,
            fields,
        })
    }

    fn enum_def(&mut self) -> PResult<Enum<'s>> {
        let start = self.token.span;
        self.advance()?;
        let name = self.name("an enum name")?;
        self.expect("{")?;
        let variants = self.list("}", |p| {
            let variant = p.name("a variant name")?;
            let payload = if p.eat("(")? {
                p.list(")", Self::type_expr)?
            } else {
                Vec::new()
            };
            Ok((variant, payload))
        })?;
        Ok(Enum {
            span: self.since(start),
            name,
            variants,
        })
    }

    pub(super) fn type_expr(&mut self) -> PResult<TypeExpr<'s>> {
        self.nested(|p| {
            let start = p.token.span;
            let kind = if p.eat("(")? {
                p.expect(")")?;
                TypeKind::Unit
            } else if p.eat("fn")? {
                p.expect("(")?;
                let params = p.list(")", Self::type_expr)?;
                let ret = if p.eat("->")? {
                    Some(Box::new(p.type_expr()?))
                } else {
                    None
                };
                TypeKind::Fn(params, ret)
            } else {
                let name = p.name("a type")?;
                let args = if p.eat("<")? {
                    p.list(">", Self::type_expr)?
                } else {
                    Vec::new()
                };
                TypeKind::Named(name.text, args)
            };
            Ok(TypeExpr {
                span: p.since(start),
                kind,
            })
        })
    }
}

/// The `///` comment at the end of what comes before a function.
fn comment(before: &str) -> String {
    let before = before.trim_end_matches([' ', '\t']);
    let lines = before.lines().rev();
    let mut lines: Vec<&str> = lines
        .map_while(|line| line.trim_start().strip_prefix("///"))
        .map(|line| line.strip_prefix(' ').unwrap_or(line).trim_end())
        .collect();
    lines.reverse();
    lines.join("\n").trim().to_owned()
}
