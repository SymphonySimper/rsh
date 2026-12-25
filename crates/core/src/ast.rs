//! The syntax tree. Names borrow from the script's text.

use crate::diag::Span;
use crate::systems::Systems;

#[derive(Debug, Default)]
pub struct Script<'s> {
    pub uses: Vec<Use<'s>>,
    pub functions: Vec<Function<'s>>,
    pub statics: Vec<Static<'s>>,
    pub structs: Vec<Struct<'s>>,
    pub enums: Vec<Enum<'s>>,
    pub mods: Vec<Mod<'s>>,
    pub body: Block<'s>,
}

/// What `use` brings into the script.
#[derive(Debug)]
pub enum Use<'s> {
    Module(Name<'s>),
    /// `use std::*`.
    All,
}

#[derive(Debug, Clone, Copy)]
pub struct Name<'s> {
    pub text: &'s str,
    pub span: Span,
}

/// `web::build`: a name, and the modules or the enum that it is in.
#[derive(Debug)]
pub struct Path<'s> {
    pub outer: Vec<Name<'s>>,
    pub name: Name<'s>,
}

/// `mod web { ... }`, or `mod web;` for one in a file of its own.
#[derive(Debug)]
pub struct Mod<'s> {
    pub span: Span,
    pub public: bool,
    /// `pub mod`: its commands are also commands of what it is in.
    pub command: bool,
    pub name: Name<'s>,
    pub script: Option<Script<'s>>,
}

#[derive(Debug)]
pub struct Function<'s> {
    pub span: Span,
    /// Where it exists, from `#[cfg(...)]`.
    pub systems: Systems,
    /// Other modules can use it: `pub` or `pub(crate)`.
    pub public: bool,
    /// `pub fn`: a command to start from outside.
    pub command: bool,
    /// The `///` comment before it, if it can be started from outside.
    pub about: String,
    pub name: Name<'s>,
    pub params: Vec<Param<'s>>,
    pub ret: Option<TypeExpr<'s>>,
    pub body: Block<'s>,
}

/// `static NAME: str = "text";`
#[derive(Debug)]
pub struct Static<'s> {
    pub span: Span,
    pub public: bool,
    pub name: Name<'s>,
    pub ty: TypeExpr<'s>,
    pub value: Expr<'s>,
}

#[derive(Debug)]
pub struct Param<'s> {
    pub name: Name<'s>,
    pub mutable: bool,
    /// Only closures may leave this out.
    pub ty: Option<TypeExpr<'s>>,
}

#[derive(Debug)]
pub struct Struct<'s> {
    pub span: Span,
    pub public: bool,
    pub name: Name<'s>,
    pub fields: Vec<(Name<'s>, TypeExpr<'s>)>,
}

#[derive(Debug)]
pub struct Enum<'s> {
    pub span: Span,
    pub public: bool,
    pub name: Name<'s>,
    pub variants: Vec<(Name<'s>, Vec<TypeExpr<'s>>)>,
}

#[derive(Debug)]
pub struct TypeExpr<'s> {
    pub span: Span,
    pub kind: TypeKind<'s>,
}

#[derive(Debug)]
pub enum TypeKind<'s> {
    Unit,
    Named(Path<'s>, Vec<TypeExpr<'s>>),
    Fn(Vec<TypeExpr<'s>>, Option<Box<TypeExpr<'s>>>),
}

#[derive(Debug, Default)]
pub struct Block<'s> {
    pub span: Span,
    pub stmts: Vec<Stmt<'s>>,
    /// The value of the block: a last expression without `;`.
    pub tail: Option<Box<Expr<'s>>>,
}

impl Block<'_> {
    /// Where its code starts, if it has any.
    pub fn first(&self) -> Option<Span> {
        match self.stmts.first() {
            Some(Stmt::Expr { expr, .. }) => Some(expr.span),
            Some(Stmt::Let { name, .. }) => Some(name.span),
            None => self.tail.as_ref().map(|expr| expr.span),
        }
    }
}

#[derive(Debug)]
pub enum Stmt<'s> {
    Let {
        name: Name<'s>,
        mutable: bool,
        ty: Option<TypeExpr<'s>>,
        value: Expr<'s>,
    },
    Expr {
        expr: Expr<'s>,
        semicolon: bool,
    },
}

#[derive(Debug)]
pub struct Expr<'s> {
    pub span: Span,
    pub kind: ExprKind<'s>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug)]
pub enum ExprKind<'s> {
    Unit,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(Vec<StrPart<'s>>),
    Name(&'s str),
    List(Vec<Expr<'s>>),
    /// Only in `HashMap::from`.
    Pair(Box<Expr<'s>>, Box<Expr<'s>>),
    Neg(Box<Expr<'s>>),
    Not(Box<Expr<'s>>),
    Binary(BinOp, Box<Expr<'s>>, Box<Expr<'s>>),
    Assign {
        target: Box<Expr<'s>>,
        op: Option<BinOp>,
        value: Box<Expr<'s>>,
    },
    Call(Box<Expr<'s>>, Vec<Expr<'s>>),
    Method(Box<Expr<'s>>, Name<'s>, Vec<Expr<'s>>),
    Field(Box<Expr<'s>>, Name<'s>),
    Index(Box<Expr<'s>>, Box<Expr<'s>>),
    StructLit(Path<'s>, Vec<(Name<'s>, Expr<'s>)>),
    /// `Enum::Variant` or `module::function`, and what is in the parentheses
    /// after it, if there are any.
    Path(Path<'s>, Option<Vec<Expr<'s>>>),
    Block(Block<'s>),
    If(Box<Cond<'s>>, Block<'s>, Option<Box<Expr<'s>>>),
    While(Box<Cond<'s>>, Block<'s>),
    Loop(Block<'s>),
    /// With a second name for the values of a map.
    For(Name<'s>, Option<Name<'s>>, Box<Iter<'s>>, Block<'s>),
    Match(Box<Expr<'s>>, Vec<Arm<'s>>),
    Return(Option<Box<Expr<'s>>>),
    Break,
    Continue,
    Closure(Vec<Param<'s>>, Box<Expr<'s>>),
    Try(Box<Expr<'s>>),
    /// `cmd!("...")`: a program and its arguments.
    Cmd(Stage<'s>),
    /// A command typed at the prompt.
    Line(Command<'s>),
}

#[derive(Debug)]
pub enum Cond<'s> {
    Expr(Expr<'s>),
    Let(Pat<'s>, Expr<'s>),
}

#[derive(Debug)]
pub enum Iter<'s> {
    List(Expr<'s>),
    Range {
        from: Expr<'s>,
        to: Expr<'s>,
        inclusive: bool,
    },
}

#[derive(Debug)]
pub enum StrPart<'s> {
    Text(String),
    Expr(Expr<'s>),
}

#[derive(Debug)]
pub struct Arm<'s> {
    pub pat: Pat<'s>,
    pub guard: Option<Expr<'s>>,
    pub body: Expr<'s>,
}

#[derive(Debug)]
pub struct Pat<'s> {
    pub span: Span,
    pub kind: PatKind<'s>,
}

#[derive(Debug)]
pub enum PatKind<'s> {
    Wild,
    Bind(&'s str),
    Int(i64),
    Bool(bool),
    Str(String),
    /// `Some(x)`, `None`, `Ok(x)`, `Err(x)` or `Enum::Variant(x)`.
    Variant(Path<'s>, Vec<Pat<'s>>),
    Or(Vec<Pat<'s>>),
}

/// Programs joined by `|`.
#[derive(Debug)]
pub struct Command<'s> {
    pub stages: Vec<Stage<'s>>,
}

#[derive(Debug, Default)]
pub struct Stage<'s> {
    /// `^ls`: the program, even if the shell has a command with this name.
    pub external: bool,
    pub words: Vec<Word<'s>>,
    pub redirects: Vec<(Redirect, Word<'s>)>,
    /// `|&`: the next one reads its errors too.
    pub pipes_errors: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redirect {
    Read,
    Write(Stream),
    Append(Stream),
    /// `<<<`: the text itself, and not the file with that name.
    Text,
}

/// What a program writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Output,
    Errors,
    Both,
}

impl Redirect {
    pub fn is_input(self) -> bool {
        matches!(self, Self::Read | Self::Text)
    }

    pub fn has_output(self) -> bool {
        matches!(self, Self::Write(from) | Self::Append(from) if from != Stream::Errors)
    }

    pub fn has_errors(self) -> bool {
        matches!(self, Self::Write(from) | Self::Append(from) if from != Stream::Output)
    }
}

#[derive(Debug)]
pub struct Word<'s> {
    pub span: Span,
    /// Stands for the files it matches. Only at the prompt.
    pub glob: bool,
    pub parts: Vec<WordPart<'s>>,
}

#[derive(Debug)]
pub enum WordPart<'s> {
    Text(String),
    /// A leading `~`.
    Home,
    /// `{expr}`: always part of exactly one argument.
    Expr(Expr<'s>),
    /// `{..list}`: one argument per item.
    Splice(Expr<'s>),
}
