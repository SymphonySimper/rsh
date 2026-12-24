//! A recursive-descent parser. It stops at the first syntax error.

use crate::ast::*;
use crate::diag::{Diag, Span};
use crate::lexer::{Lexer, Tok, Token};

type PResult<T> = Result<T, Diag>;

/// Nesting allowed before the parser gives up, so that a hostile or broken
/// script cannot overflow the stack.
const MAX_DEPTH: u32 = 120;

const KEYWORDS: [&str; 22] = [
    "let", "mut", "fn", "struct", "enum", "if", "else", "match", "while", "loop", "for", "in",
    "return", "break", "continue", "true", "false", "impl", "use", "pub", "trait", "const",
];

pub fn parse(src: &str) -> PResult<Script<'_>> {
    let mut lexer = Lexer::new(src);
    let token = lexer.next()?;
    Parser::new(lexer, token).script()
}

/// How a command at the prompt depends on the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Always,
    /// After `&&`.
    IfDone,
    /// After `||`.
    IfFailed,
}

/// Parses one command typed at the prompt, starting at `start`. Returns it
/// with what joins it to the next command, and where that starts.
pub fn parse_line(src: &str, start: usize) -> PResult<(Command<'_>, Option<(Link, usize)>)> {
    let mut lexer = Lexer::new(src);
    lexer.pos = start;
    let here = Span::new(start, start);
    let token = Token {
        tok: Tok::Eof,
        span: here,
    };
    let mut parser = Parser::new(lexer, token);
    parser.line = true;
    let command = parser.command(here)?;
    Ok((command, parser.link))
}

struct Parser<'s> {
    lexer: Lexer<'s>,
    token: Token,
    prev_end: u32,
    depth: u32,
    /// Whether `Name {` starts a struct literal. Not in `if Name {`.
    struct_ok: bool,
    /// Whether this is a command at the prompt instead of `$(...)`.
    line: bool,
    link: Option<(Link, usize)>,
}

impl<'s> Parser<'s> {
    fn new(lexer: Lexer<'s>, token: Token) -> Self {
        Self {
            lexer,
            token,
            prev_end: 0,
            depth: 0,
            struct_ok: true,
            line: false,
            link: None,
        }
    }

    // Tokens

    fn text(&self) -> &'s str {
        let span = self.token.span;
        &self.lexer.src[span.start as usize..span.end as usize]
    }

    fn advance(&mut self) -> PResult<()> {
        self.prev_end = self.token.span.end;
        self.token = self.lexer.next()?;
        Ok(())
    }

    fn at(&self, text: &str) -> bool {
        matches!(self.token.tok, Tok::Word | Tok::Punct) && self.text() == text
    }

    fn eat(&mut self, text: &str) -> PResult<bool> {
        let found = self.at(text);
        if found {
            self.advance()?;
        }
        Ok(found)
    }

    fn expect(&mut self, text: &str) -> PResult<()> {
        if self.eat(text)? {
            Ok(())
        } else {
            Err(self.unexpected(&format!("`{text}`")))
        }
    }

    fn unexpected(&self, wanted: &str) -> Diag {
        let found = match self.token.tok {
            Tok::Eof => "the end of the script".to_owned(),
            Tok::Quote => "a string".to_owned(),
            Tok::Command => "a command".to_owned(),
            _ => format!("`{}`", self.text()),
        };
        // A missing `;` or `)` belongs after the previous token.
        let span = if matches!(wanted, "`;`" | "`)`" | "`,`") {
            Span {
                start: self.prev_end.saturating_sub(1),
                end: self.prev_end,
            }
        } else {
            self.token.span
        };
        let diag = Diag::new(span, format!("expected {wanted}, found {found}"));
        if self.token.tok == Tok::Eof {
            diag.incomplete()
        } else {
            diag
        }
    }

    fn since(&self, start: Span) -> Span {
        Span {
            start: start.start,
            end: self.prev_end,
        }
    }

    fn name(&mut self, what: &str) -> PResult<Name<'s>> {
        let text = self.text();
        if self.token.tok != Tok::Word {
            return Err(self.unexpected(what));
        }
        if KEYWORDS.contains(&text) {
            return Err(self
                .unexpected(what)
                .help(format!("`{text}` is a reserved word")));
        }
        let span = self.token.span;
        self.advance()?;
        Ok(Name { text, span })
    }

    /// Parses items up to `close`, separated by commas.
    fn list<T>(
        &mut self,
        close: &str,
        mut item: impl FnMut(&mut Self) -> PResult<T>,
    ) -> PResult<Vec<T>> {
        let mut items = Vec::new();
        while !self.at(close) {
            items.push(item(self)?);
            if !self.eat(",")? && !self.at(close) {
                return Err(self.unexpected(&format!("`,` or `{close}`")));
            }
        }
        self.advance()?;
        Ok(items)
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        if self.depth == MAX_DEPTH {
            return Err(Diag::new(self.token.span, "this is nested too deeply"));
        }
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn with_structs<T>(
        &mut self,
        allowed: bool,
        parse: impl FnOnce(&mut Self) -> PResult<T>,
    ) -> PResult<T> {
        let before = std::mem::replace(&mut self.struct_ok, allowed);
        let result = parse(self);
        self.struct_ok = before;
        result
    }

    // Items

    fn script(&mut self) -> PResult<Script<'s>> {
        let mut functions = Vec::new();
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
                "fn" if self.at("fn") => functions.push(self.function()?),
                "struct" if self.at("struct") => structs.push(self.struct_def()?),
                "enum" if self.at("enum") => enums.push(self.enum_def()?),
                _ => self.stmt(&mut stmts, &mut tail)?,
            }
        }
        Ok(Script {
            functions,
            structs,
            enums,
            body: Block {
                span: self.since(start),
                stmts,
                tail,
            },
        })
    }

    fn function(&mut self) -> PResult<Function<'s>> {
        let start = self.token.span;
        self.advance()?;
        let name = self.name("a function name")?;
        self.expect("(")?;
        let params = self.list(")", |p| {
            let mutable = p.eat("mut")?;
            let name = p.name("a parameter name")?;
            p.expect(":")?;
            Ok(Param {
                name,
                mutable,
                ty: Some(p.type_expr()?),
            })
        })?;
        let ret = if self.eat("->")? {
            Some(self.type_expr()?)
        } else {
            None
        };
        let body = self.block()?;
        Ok(Function {
            span: self.since(start),
            name,
            params,
            ret,
            body,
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

    fn type_expr(&mut self) -> PResult<TypeExpr<'s>> {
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

    // Statements

    fn block(&mut self) -> PResult<Block<'s>> {
        let start = self.token.span;
        self.expect("{")?;
        self.nested(|p| {
            p.with_structs(true, |p| {
                let mut stmts = Vec::new();
                let mut tail = None;
                while !p.at("}") {
                    if tail.is_some() {
                        return Err(p.unexpected("`;`"));
                    }
                    if p.token.tok == Tok::Eof {
                        return Err(Diag::new(start, "this `{` is never closed").incomplete());
                    }
                    if ["fn", "struct", "enum"].iter().any(|item| p.at(item)) {
                        return Err(Diag::new(
                            p.token.span,
                            format!("`{}` is only allowed at the top level", p.text()),
                        ));
                    }
                    p.stmt(&mut stmts, &mut tail)?;
                }
                p.advance()?;
                Ok(Block {
                    span: p.since(start),
                    stmts,
                    tail,
                })
            })
        })
    }

    fn stmt(&mut self, stmts: &mut Vec<Stmt<'s>>, tail: &mut Option<Box<Expr<'s>>>) -> PResult<()> {
        if self.eat(";")? {
            return Ok(());
        }
        if self.eat("let")? {
            let mutable = self.eat("mut")?;
            let name = self.name("a variable name")?;
            let ty = if self.eat(":")? {
                Some(self.type_expr()?)
            } else {
                None
            };
            self.expect("=")?;
            let value = self.expr()?;
            self.expect(";")?;
            stmts.push(Stmt::Let {
                name,
                mutable,
                ty,
                value,
            });
            return Ok(());
        }

        let starts_block = ["if", "match", "while", "loop", "for", "{"]
            .iter()
            .any(|word| self.at(word));
        let start = self.token.span;
        let mut expr = if starts_block {
            let expr = self.primary()?;
            // `if a { b } else { c }.len()` continues; anything else is over.
            if self.at(".") || self.at("?") {
                self.postfix(expr, start)?
            } else {
                let semicolon = self.eat(";")?;
                if !semicolon && (self.at("}") || self.token.tok == Tok::Eof) {
                    *tail = Some(Box::new(expr));
                } else {
                    stmts.push(Stmt::Expr { expr, semicolon });
                }
                return Ok(());
            }
        } else {
            self.expr()?
        };

        let op = match self.text() {
            _ if self.token.tok != Tok::Punct => None,
            "=" => Some(None),
            "+=" => Some(Some(BinOp::Add)),
            "-=" => Some(Some(BinOp::Sub)),
            "*=" => Some(Some(BinOp::Mul)),
            "/=" => Some(Some(BinOp::Div)),
            "%=" => Some(Some(BinOp::Rem)),
            _ => None,
        };
        if let Some(op) = op {
            self.advance()?;
            let value = Box::new(self.expr()?);
            expr = Expr {
                span: self.since(start),
                kind: ExprKind::Assign {
                    target: Box::new(expr),
                    op,
                    value,
                },
            };
        }
        if self.eat(";")? {
            stmts.push(Stmt::Expr {
                expr,
                semicolon: true,
            });
        } else {
            *tail = Some(Box::new(expr));
        }
        Ok(())
    }

    // Expressions

    fn expr(&mut self) -> PResult<Expr<'s>> {
        self.nested(|p| p.binary(0))
    }

    fn binary(&mut self, min: u8) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let mut left = self.unary()?;
        while self.token.tok == Tok::Punct {
            let (op, level) = match self.text() {
                "||" => (BinOp::Or, 1),
                "&&" => (BinOp::And, 2),
                "==" => (BinOp::Eq, 3),
                "!=" => (BinOp::Ne, 3),
                "<" => (BinOp::Lt, 3),
                "<=" => (BinOp::Le, 3),
                ">" => (BinOp::Gt, 3),
                ">=" => (BinOp::Ge, 3),
                "+" => (BinOp::Add, 4),
                "-" => (BinOp::Sub, 4),
                "*" => (BinOp::Mul, 5),
                "/" => (BinOp::Div, 5),
                "%" => (BinOp::Rem, 5),
                _ => break,
            };
            if level <= min {
                break;
            }
            self.advance()?;
            let right = self.binary(level)?;
            left = Expr {
                span: self.since(start),
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
            };
            if level == 3
                && ["==", "!=", "<", "<=", ">", ">="]
                    .iter()
                    .any(|op| self.at(op))
            {
                return Err(Diag::new(self.token.span, "comparisons cannot be chained")
                    .help("join two comparisons with `&&`"));
            }
        }
        Ok(left)
    }

    fn unary(&mut self) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let negate = self.at("-");
        if !negate && !self.at("!") {
            let expr = self.primary()?;
            return self.postfix(expr, start);
        }
        self.advance()?;
        // Read `-9223372036854775808` whole: its positive half does not fit.
        if negate && self.token.tok == Tok::Int {
            let value = self.int(true)?;
            let literal = Expr {
                span: self.since(start),
                kind: ExprKind::Int(value),
            };
            return self.postfix(literal, start);
        }
        let inner = Box::new(self.nested(Self::unary)?);
        Ok(Expr {
            span: self.since(start),
            kind: if negate {
                ExprKind::Neg(inner)
            } else {
                ExprKind::Not(inner)
            },
        })
    }

    fn int(&mut self, negative: bool) -> PResult<i64> {
        let text = self.text().replace('_', "");
        let sign = if negative { "-" } else { "" };
        let value = match text.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(&format!("{sign}{hex}"), 16),
            None => format!("{sign}{text}").parse(),
        }
        .map_err(|_| Diag::new(self.token.span, "this number does not fit in an `int`"))?;
        self.advance()?;
        Ok(value)
    }

    fn postfix(&mut self, mut expr: Expr<'s>, start: Span) -> PResult<Expr<'s>> {
        loop {
            let kind = if self.eat("?")? {
                ExprKind::Try(Box::new(expr))
            } else if self.eat(".")? {
                let name = self.name("a field or method name")?;
                if self.eat("(")? {
                    let args = self.args(")")?;
                    ExprKind::Method(Box::new(expr), name, args)
                } else {
                    ExprKind::Field(Box::new(expr), name)
                }
            } else if self.eat("(")? {
                let args = self.args(")")?;
                ExprKind::Call(Box::new(expr), args)
            } else if self.eat("[")? {
                let index = self.with_structs(true, Self::expr)?;
                self.expect("]")?;
                ExprKind::Index(Box::new(expr), Box::new(index))
            } else {
                return Ok(expr);
            };
            expr = Expr {
                span: self.since(start),
                kind,
            };
        }
    }

    fn args(&mut self, close: &str) -> PResult<Vec<Expr<'s>>> {
        self.with_structs(true, |p| p.list(close, Self::expr))
    }

    fn primary(&mut self) -> PResult<Expr<'s>> {
        let start = self.token.span;
        let kind = match self.token.tok {
            Tok::Int => ExprKind::Int(self.int(false)?),
            Tok::Float => {
                let text = self.text().replace('_', "");
                let value = text
                    .parse()
                    .map_err(|_| Diag::new(start, "invalid number"))?;
                self.advance()?;
                ExprKind::Float(value)
            }
            Tok::Quote => {
                let parts = self.string_parts()?;
                self.advance()?;
                ExprKind::Str(parts)
            }
            Tok::RawStr => {
                let text = self.text().trim_start_matches('r').trim_matches('#');
                let body = text[1..text.len() - 1].to_owned();
                self.advance()?;
                ExprKind::Str(vec![StrPart::Text(body)])
            }
            Tok::Command => {
                let command = self.command(start)?;
                self.advance()?;
                ExprKind::Command(command)
            }
            Tok::Eof => return Err(self.unexpected("an expression")),
            Tok::Word => self.word_expr()?,
            Tok::Punct => self.punct_expr()?,
        };
        Ok(Expr {
            span: self.since(start),
            kind,
        })
    }

    fn punct_expr(&mut self) -> PResult<ExprKind<'s>> {
        Ok(match self.text() {
            "(" => {
                self.advance()?;
                if self.eat(")")? {
                    return Ok(ExprKind::Unit);
                }
                let inner = self.with_structs(true, Self::expr)?;
                self.expect(")")?;
                inner.kind
            }
            "[" => {
                self.advance()?;
                ExprKind::List(self.args("]")?)
            }
            "{" => ExprKind::Block(self.block()?),
            "||" => {
                self.advance()?;
                ExprKind::Closure(Vec::new(), Box::new(self.expr()?))
            }
            "|" => {
                self.advance()?;
                let params = self.list("|", |p| {
                    let mutable = p.eat("mut")?;
                    let name = p.name("a parameter name")?;
                    let ty = if p.eat(":")? {
                        Some(p.type_expr()?)
                    } else {
                        None
                    };
                    Ok(Param { name, mutable, ty })
                })?;
                ExprKind::Closure(params, Box::new(self.expr()?))
            }
            _ => return Err(self.unexpected("an expression")),
        })
    }

    fn word_expr(&mut self) -> PResult<ExprKind<'s>> {
        let span = self.token.span;
        Ok(match self.text() {
            "true" => {
                self.advance()?;
                ExprKind::Bool(true)
            }
            "false" => {
                self.advance()?;
                ExprKind::Bool(false)
            }
            "if" => {
                self.advance()?;
                let cond = Box::new(self.cond()?);
                let then = self.block()?;
                let otherwise = if !self.eat("else")? {
                    None
                } else if self.at("if") {
                    Some(Box::new(self.nested(Self::primary)?))
                } else {
                    let block = self.block()?;
                    Some(Box::new(Expr {
                        span: block.span,
                        kind: ExprKind::Block(block),
                    }))
                };
                ExprKind::If(cond, then, otherwise)
            }
            "while" => {
                self.advance()?;
                let cond = Box::new(self.cond()?);
                ExprKind::While(cond, self.block()?)
            }
            "loop" => {
                self.advance()?;
                ExprKind::Loop(self.block()?)
            }
            "for" => {
                self.advance()?;
                let name = self.name("a variable name")?;
                self.expect("in")?;
                let iter = self.with_structs(false, |p| {
                    let from = p.expr()?;
                    let inclusive = p.at("..=");
                    if !inclusive && !p.at("..") {
                        return Ok(Iter::List(from));
                    }
                    p.advance()?;
                    Ok(Iter::Range {
                        from,
                        to: p.expr()?,
                        inclusive,
                    })
                })?;
                ExprKind::For(name, Box::new(iter), self.block()?)
            }
            "match" => {
                self.advance()?;
                let value = Box::new(self.with_structs(false, Self::expr)?);
                ExprKind::Match(value, self.arms()?)
            }
            "return" => {
                self.advance()?;
                let empty = [";", "}", ",", ")"].iter().any(|end| self.at(end));
                ExprKind::Return(if empty || self.token.tok == Tok::Eof {
                    None
                } else {
                    Some(Box::new(self.expr()?))
                })
            }
            "break" => {
                self.advance()?;
                ExprKind::Break
            }
            "continue" => {
                self.advance()?;
                ExprKind::Continue
            }
            _ => {
                let name = self.name("an expression")?;
                if self.eat("::")? {
                    let variant = self.name("a variant name")?;
                    let args = if self.eat("(")? {
                        self.args(")")?
                    } else {
                        Vec::new()
                    };
                    ExprKind::Variant(name, variant, args)
                } else if self.struct_ok
                    && self.at("{")
                    && name.text.starts_with(|c: char| c.is_ascii_uppercase())
                {
                    self.advance()?;
                    let fields = self.list("}", |p| {
                        let field = p.name("a field name")?;
                        let value = if p.eat(":")? {
                            p.expr()?
                        } else {
                            Expr {
                                span: field.span,
                                kind: ExprKind::Name(field.text),
                            }
                        };
                        Ok((field, value))
                    })?;
                    ExprKind::StructLit(name, fields)
                } else if self.at("!") && self.token.span.start == span.end {
                    return Err(
                        Diag::new(name.span.to(self.token.span), "rsh has no macros")
                            .help("call it without the `!`, such as `print(\"hi {name}\")`"),
                    );
                } else {
                    ExprKind::Name(name.text)
                }
            }
        })
    }

    fn cond(&mut self) -> PResult<Cond<'s>> {
        self.with_structs(false, |p| {
            if p.eat("let")? {
                let pat = p.pattern()?;
                p.expect("=")?;
                Ok(Cond::Let(pat, p.expr()?))
            } else {
                Ok(Cond::Expr(p.expr()?))
            }
        })
    }

    fn arms(&mut self) -> PResult<Vec<Arm<'s>>> {
        self.expect("{")?;
        self.with_structs(true, |p| {
            let mut arms = Vec::new();
            while !p.eat("}")? {
                let pat = p.pattern()?;
                let guard = if p.eat("if")? { Some(p.expr()?) } else { None };
                p.expect("=>")?;
                let start = p.token.span;
                let body = if p.at("{") {
                    let block = p.primary()?;
                    p.postfix(block, start)?
                } else {
                    p.expr()?
                };
                let is_block = matches!(body.kind, ExprKind::Block(_));
                arms.push(Arm { pat, guard, body });
                if !p.eat(",")? && !is_block && !p.at("}") {
                    return Err(p.unexpected("`,` or `}`"));
                }
            }
            Ok(arms)
        })
    }

    fn pattern(&mut self) -> PResult<Pat<'s>> {
        self.nested(|p| {
            let start = p.token.span;
            let first = p.single_pattern()?;
            if !p.at("|") {
                return Ok(first);
            }
            let mut choices = vec![first];
            while p.eat("|")? {
                choices.push(p.single_pattern()?);
            }
            Ok(Pat {
                span: p.since(start),
                kind: PatKind::Or(choices),
            })
        })
    }

    fn single_pattern(&mut self) -> PResult<Pat<'s>> {
        let start = self.token.span;
        let kind = match self.token.tok {
            Tok::Int => PatKind::Int(self.int(false)?),
            Tok::Punct if self.at("-") => {
                self.advance()?;
                if self.token.tok != Tok::Int {
                    return Err(self.unexpected("a number"));
                }
                PatKind::Int(self.int(true)?)
            }
            Tok::Quote | Tok::RawStr => match self.primary()?.kind {
                ExprKind::Str(mut parts) if parts.len() < 2 => match parts.pop() {
                    None => PatKind::Str(String::new()),
                    Some(StrPart::Text(text)) => PatKind::Str(text),
                    Some(StrPart::Expr(e)) => {
                        return Err(Diag::new(e.span, "patterns cannot contain `{...}`"));
                    }
                },
                _ => {
                    return Err(Diag::new(
                        self.since(start),
                        "patterns cannot contain `{...}`",
                    ));
                }
            },
            Tok::Word if self.at("true") || self.at("false") => {
                let value = self.at("true");
                self.advance()?;
                PatKind::Bool(value)
            }
            Tok::Word if self.at("_") => {
                self.advance()?;
                PatKind::Wild
            }
            _ => {
                let name = self.name("a pattern")?;
                let (owner, variant) = if self.eat("::")? {
                    (Some(name), self.name("a variant name")?)
                } else {
                    (None, name)
                };
                let has_args = self.eat("(")?;
                let args = if has_args {
                    self.list(")", Self::pattern)?
                } else {
                    Vec::new()
                };
                let known = matches!(variant.text, "Some" | "None" | "Ok" | "Err");
                if owner.is_some() || has_args || known {
                    PatKind::Variant(owner, variant, args)
                } else {
                    PatKind::Bind(name.text)
                }
            }
        };
        Ok(Pat {
            span: self.since(start),
            kind,
        })
    }

    // Strings and commands. These read characters straight from the lexer,
    // and hand back to tokens for each `{...}`.

    /// Reads the expression after a `{`, leaving the lexer after the `}`.
    fn interpolation(&mut self) -> PResult<Expr<'s>> {
        // The code in it is the same in a script and at the prompt.
        let line = std::mem::replace(&mut self.line, false);
        let expr = self.interpolated();
        self.line = line;
        expr
    }

    fn interpolated(&mut self) -> PResult<Expr<'s>> {
        let open = Span::new(self.lexer.pos - 1, self.lexer.pos);
        self.advance()?;
        if self.at("}") {
            return Err(Diag::new(open.to(self.token.span), "`{}` is empty")
                .help("put a value inside, or write `{{}}` in a string for plain braces"));
        }
        let expr = self.with_structs(true, Self::expr)?;
        if !self.at("}") {
            return Err(self.unexpected("`}`"));
        }
        Ok(expr)
    }

    fn escape(&mut self) -> PResult<char> {
        let start = self.lexer.pos - 1;
        let Some(c) = self.lexer.peek() else {
            return Err(Diag::new(Span::new(start, start + 1), "unfinished escape"));
        };
        self.lexer.pos += c.len_utf8();
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'e' => '\x1b',
            '\\' | '"' | '\'' | '{' | '}' => c,
            _ => {
                return Err(Diag::new(
                    Span::new(start, self.lexer.pos),
                    format!("unknown escape `\\{c}`"),
                )
                .help("write `\\\\` for a backslash, or use a raw string: `r\"...\"`"));
            }
        })
    }

    /// Reads the rest of a string, leaving the lexer after the closing quote.
    fn string_parts(&mut self) -> PResult<Vec<StrPart<'s>>> {
        let open = Span::new(self.lexer.pos - 1, self.lexer.pos);
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            let Some(c) = self.lexer.peek() else {
                return Err(Diag::new(open, "this string is never closed").incomplete());
            };
            self.lexer.pos += c.len_utf8();
            match c {
                '"' => break,
                '\\' => text.push(self.escape()?),
                '{' | '}' if self.lexer.peek() == Some(c) => {
                    self.lexer.pos += 1;
                    text.push(c);
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(StrPart::Text(std::mem::take(&mut text)));
                    }
                    parts.push(StrPart::Expr(self.interpolation()?));
                }
                '}' => {
                    return Err(Diag::new(
                        Span::new(self.lexer.pos - 1, self.lexer.pos),
                        "unmatched `}` in a string",
                    )
                    .help("write `}}` for a plain brace"));
                }
                _ => text.push(c),
            }
        }
        if !text.is_empty() {
            parts.push(StrPart::Text(text));
        }
        Ok(parts)
    }

    /// Reads the rest of `$(...)`, leaving the lexer after the `)`.
    fn command(&mut self, open: Span) -> PResult<Command<'s>> {
        let mut stages = Vec::new();
        let mut stage = Stage::default();
        loop {
            while self.lexer.peek().is_some_and(char::is_whitespace) {
                self.lexer.pos += 1;
            }
            let start = self.lexer.pos;
            let rest = self.lexer.rest();
            let here = Span::new(start, start + 1);
            let Some(c) = rest.chars().next() else {
                if !self.line {
                    return Err(Diag::new(open, "this `$(` is never closed").incomplete());
                }
                if stage.words.is_empty() {
                    return Err(Diag::new(here, "expected a program here").incomplete());
                }
                stages.push(stage);
                return Ok(Command { stages });
            };
            if self.line {
                let link = [
                    ("&&", Link::IfDone),
                    ("||", Link::IfFailed),
                    (";", Link::Always),
                ];
                let link = link.into_iter().find(|(text, _)| rest.starts_with(text));
                if let Some((text, link)) = link {
                    if stage.words.is_empty() {
                        let message = format!("expected a program before `{text}`");
                        return Err(Diag::new(here, message));
                    }
                    stages.push(stage);
                    let next = start + text.len();
                    let more = !self.lexer.src[next..].trim().is_empty();
                    if !more && link != Link::Always {
                        return Err(Diag::new(here, "expected a program after this").incomplete());
                    }
                    self.link = more.then_some((link, next));
                    return Ok(Command { stages });
                }
            }
            match c {
                ')' if self.line => {
                    return Err(Diag::new(here, "unmatched `)`").help("quote it: `')'`"));
                }
                ')' | '|' => {
                    self.lexer.pos += 1;
                    if stage.words.is_empty() {
                        return Err(Diag::new(here, format!("expected a program before `{c}`")));
                    }
                    if rest.starts_with("||") {
                        return Err(Diag::new(here, "`||` does not work inside `$(...)`")
                            .help("use `if $(first).is_err() { ... }`"));
                    }
                    stages.push(std::mem::take(&mut stage));
                    if c == ')' {
                        return Ok(Command { stages });
                    }
                }
                '<' | '>' => {
                    let kind = if rest.starts_with(">>") {
                        self.lexer.pos += 1;
                        Redirect::Append
                    } else if c == '>' {
                        Redirect::Write
                    } else {
                        Redirect::Read
                    };
                    self.lexer.pos += 1;
                    while self.lexer.peek() == Some(' ') {
                        self.lexer.pos += 1;
                    }
                    let word = self.word()?;
                    if word.parts.is_empty() {
                        return Err(Diag::new(here, "expected a file name after this"));
                    }
                    stage.redirects.push((kind, word));
                }
                _ => {
                    let word = self.word()?;
                    stage.words.push(word);
                }
            }
        }
    }

    fn word(&mut self) -> PResult<Word<'s>> {
        let start = self.lexer.pos;
        let mut parts = Vec::new();
        let mut text = String::new();
        // An empty `""` is still an argument.
        let mut quoted = false;
        let mut star = None;
        // At the prompt, `f(x)` in a word is just text.
        let mut open = 0;
        while let Some(c) = self.lexer.peek() {
            let at = self.lexer.pos;
            let here = Span::new(at, at + c.len_utf8());
            if c == '(' {
                open += 1;
            }
            let ends = match c {
                ')' if self.line && open > 0 => {
                    open -= 1;
                    false
                }
                ')' | '|' | '<' | '>' => true,
                ';' => self.line,
                '&' => self.line && self.lexer.rest().starts_with("&&"),
                _ => c.is_whitespace(),
            };
            if ends {
                break;
            }
            self.lexer.pos += c.len_utf8();
            match c {
                '"' => {
                    quoted = true;
                    for part in self.string_parts()? {
                        match part {
                            StrPart::Text(more) => text.push_str(&more),
                            StrPart::Expr(expr) => {
                                if !text.is_empty() {
                                    parts.push(WordPart::Text(std::mem::take(&mut text)));
                                }
                                parts.push(WordPart::Expr(expr));
                            }
                        }
                    }
                }
                '\'' => {
                    quoted = true;
                    let rest = self.lexer.rest();
                    let Some(len) = rest.find('\'') else {
                        return Err(Diag::new(here, "this quote is never closed"));
                    };
                    text.push_str(&rest[..len]);
                    self.lexer.pos += len + 1;
                }
                '\\' => {
                    // Only before something special, so that `C:\\dir` works.
                    match self.lexer.peek() {
                        Some(next) if next.is_whitespace() || "\"'{}()|<>*$&;`~".contains(next) => {
                            self.lexer.pos += next.len_utf8();
                            text.push(next);
                        }
                        _ => text.push(c),
                    }
                }
                '{' => {
                    if !text.is_empty() {
                        parts.push(WordPart::Text(std::mem::take(&mut text)));
                    }
                    if self.lexer.rest().starts_with("..") {
                        self.lexer.pos += 2;
                        parts.push(WordPart::Splice(self.interpolation()?));
                    } else {
                        parts.push(WordPart::Expr(self.interpolation()?));
                    }
                }
                '~' if at == start
                    && self
                        .lexer
                        .peek()
                        .is_none_or(|c| c.is_whitespace() || matches!(c, '/' | '\\' | ')')) =>
                {
                    parts.push(WordPart::Home);
                }
                '*' if self.line => {
                    star = Some(here);
                    text.push(c);
                }
                '*' => {
                    return Err(Diag::new(here, "`*` does not expand inside `$(...)`").help(
                        "use `{..glob(\"*.txt\")?}` for matching files, or quote it: `'*'`",
                    ));
                }
                '$' if self.line && self.lexer.peek() == Some('(') => {
                    return Err(Diag::new(here, "`$(...)` is code, which goes in `{}` here")
                        .help("write `{$(...)?}`"));
                }
                '$' => {
                    return Err(Diag::new(here, "`$` does not work inside `$(...)`")
                        .help("use `{name}` for a variable, or quote it: `'$'`"));
                }
                '&' if self.line => {
                    return Err(Diag::new(here, "`&` only works at the end of a line")
                        .help("it runs the whole line in the background, after a space; quote it in an argument: `'&'`"));
                }
                '&' | ';' | '`' => {
                    return Err(
                        Diag::new(here, format!("`{c}` does not work inside `$(...)`"))
                            .help(format!("quote it if it is part of an argument: `'{c}'`")),
                    );
                }
                _ => text.push(c),
            }
        }
        let span = Span::new(start, self.lexer.pos);
        let numbered = !quoted && !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if numbered && parts.is_empty() && matches!(self.lexer.peek(), Some('<' | '>')) {
            return Err(
                Diag::new(span, "numbered redirects are not supported").help(
                    "error output always goes to the terminal; add a space if this is an argument",
                ),
            );
        }
        if !text.is_empty() || (quoted && parts.is_empty()) {
            parts.push(WordPart::Text(text));
        }
        if parts.len() > 1 && parts.iter().any(|p| matches!(p, WordPart::Splice(_))) {
            return Err(Diag::new(span, "`{..list}` must be an argument on its own"));
        }
        if let Some(star) = star
            && (quoted
                || parts
                    .iter()
                    .any(|p| matches!(p, WordPart::Expr(_) | WordPart::Splice(_))))
        {
            return Err(Diag::new(
                star,
                "`*` cannot be mixed with quotes or `{...}` in one argument",
            )
            .help("use `{..glob(\"...\")?}`"));
        }
        Ok(Word {
            span,
            glob: star.is_some(),
            parts,
        })
    }
}
