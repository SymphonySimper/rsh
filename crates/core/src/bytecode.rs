//! What a checked script turns into.
//!
//! The machine has registers instead of a stack: each call sees a window of
//! them, and every instruction names the ones it uses. Types are already
//! checked, so instructions such as `AddInt` can assume what they are given.

use std::sync::Arc;

use crate::ast::Redirect;
use crate::diag::Span;
use crate::entry::Entry;
use crate::types::Type;
use crate::value::Value;

/// A register, counted from the start of the current call's window.
pub type Reg = u16;

/// Kept at 8 bytes, so that more code fits in the processor's cache.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Unit {
        dst: Reg,
    },
    None {
        dst: Reg,
    },
    Bool {
        dst: Reg,
        value: bool,
    },
    Int {
        dst: Reg,
        value: i32,
    },
    Const {
        dst: Reg,
        index: u32,
    },
    /// Copies a register.
    Copy {
        dst: Reg,
        src: Reg,
    },
    /// Moves a register, leaving `()` behind.
    Take {
        dst: Reg,
        src: Reg,
    },

    AddInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    SubInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    MulInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    DivInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    RemInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    AddImm {
        dst: Reg,
        a: Reg,
        imm: i16,
    },
    NegInt {
        dst: Reg,
        src: Reg,
    },
    AddFloat {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    SubFloat {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    MulFloat {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    DivFloat {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    RemFloat {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    NegFloat {
        dst: Reg,
        src: Reg,
    },
    Not {
        dst: Reg,
        src: Reg,
    },
    AddStr {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    AppendStr {
        dst: Reg,
        src: Reg,
    },
    /// Joins the text of `len` registers from `base`.
    Concat {
        dst: Reg,
        base: Reg,
        len: u16,
    },

    Eq {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    Ne {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    /// `<` and `<=` for floats and strings.
    Lt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    Le {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    LtInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    LeInt {
        dst: Reg,
        a: Reg,
        b: Reg,
    },
    LtImm {
        dst: Reg,
        a: Reg,
        imm: i16,
    },
    GtImm {
        dst: Reg,
        a: Reg,
        imm: i16,
    },
    EqImm {
        dst: Reg,
        a: Reg,
        imm: i16,
    },
    NeImm {
        dst: Reg,
        a: Reg,
        imm: i16,
    },

    Jump {
        to: u32,
    },
    JumpIf {
        cond: Reg,
        to: u32,
    },
    JumpUnless {
        cond: Reg,
        to: u32,
    },
    // A comparison and the jump after it, in one step.
    UnlessLt {
        a: Reg,
        b: Reg,
        to: u16,
    },
    UnlessLe {
        a: Reg,
        b: Reg,
        to: u16,
    },
    UnlessLtImm {
        a: Reg,
        imm: i16,
        to: u16,
    },
    UnlessGtImm {
        a: Reg,
        imm: i16,
        to: u16,
    },
    UnlessEqImm {
        a: Reg,
        imm: i16,
        to: u16,
    },
    UnlessNeImm {
        a: Reg,
        imm: i16,
        to: u16,
    },
    // Pattern tests: jump away when the value does not match.
    UnlessSome {
        src: Reg,
        to: u32,
    },
    UnlessNone {
        src: Reg,
        to: u32,
    },
    UnlessOk {
        src: Reg,
        to: u32,
    },
    UnlessErr {
        src: Reg,
        to: u32,
    },
    UnlessShape {
        src: Reg,
        shape: u16,
        to: u16,
    },

    /// `base` counts up to `base + 1`, copied to `base + 2` for the body.
    ForInt {
        base: Reg,
        to: u32,
    },
    /// `base` is a list, `base + 1` the position, `base + 2` the item.
    ForList {
        base: Reg,
        to: u32,
    },

    List {
        dst: Reg,
        base: Reg,
        len: u16,
    },
    /// Builds a struct or enum value from as many registers as it has fields.
    Shape {
        dst: Reg,
        base: Reg,
        shape: u16,
    },
    Field {
        dst: Reg,
        src: Reg,
        index: u16,
    },
    TakeField {
        dst: Reg,
        src: Reg,
        index: u16,
    },
    SetField {
        dst: Reg,
        index: u16,
        src: Reg,
    },
    Index {
        dst: Reg,
        src: Reg,
        index: Reg,
    },
    TakeIndex {
        dst: Reg,
        src: Reg,
        index: Reg,
    },
    SetIndex {
        dst: Reg,
        index: Reg,
        src: Reg,
    },
    Push {
        list: Reg,
        src: Reg,
    },
    Append {
        list: Reg,
        src: Reg,
    },
    Pop {
        dst: Reg,
        list: Reg,
    },

    MakeErr {
        dst: Reg,
        src: Reg,
    },
    /// `?`: returns the error, or carries on with the value in place.
    TryOk {
        src: Reg,
    },
    TrySome {
        src: Reg,
    },

    Closure {
        dst: Reg,
        base: Reg,
        func: u16,
    },
    Capture {
        dst: Reg,
        closure: Reg,
        index: u16,
    },
    Call {
        dst: Reg,
        base: Reg,
        func: u16,
    },
    CallValue {
        dst: Reg,
        base: Reg,
        callee: Reg,
    },
    Builtin {
        dst: Reg,
        base: Reg,
        id: Builtin,
    },
    Command {
        dst: Reg,
        base: Reg,
        index: u16,
    },
    Return {
        src: Reg,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Builtin {
    Print,
    PrintErr,
    Args,
    Env,
    SetEnv,
    Input,
    Exit,
    Has,
    Open,
    Red,
    Green,
    Yellow,
    Blue,
    Purple,
    Cyan,
    Grey,
    Bold,
    Cwd,
    Cd,
    Read,
    Write,
    AppendFile,
    Ls,
    Exists,
    IsDir,
    Mkdir,
    Touch,
    Rm,
    RmAll,
    Cp,
    CpAll,
    Mv,
    Glob,
    Path,
    Home,
    TempDir,
    Symlink,

    PathJoin,
    PathParent,
    PathName,
    PathStem,
    PathExtension,
    PathWithName,
    PathWithExtension,
    PathParts,
    PathIsAbsolute,
    PathStartsWith,
    PathRelativeTo,
    PathNormalize,
    PathIsFile,
    PathIsSymlink,
    PathAbsolute,
    PathResolve,
    PathReadLink,
    PathSize,
    PathCheckPortable,
    PathToUnix,
    PathToWindows,
    PathToStr,

    StrLen,
    StrIsEmpty,
    Trim,
    TrimStart,
    TrimEnd,
    Upper,
    Lower,
    Replace,
    StrContains,
    StartsWith,
    EndsWith,
    Split,
    Lines,
    StrFind,
    StripPrefix,
    StripSuffix,
    Repeat,
    ParseInt,
    ParseFloat,

    ListLen,
    ListIsEmpty,
    Get,
    First,
    Last,
    ListContains,
    Join,
    Reversed,
    Sorted,
    SortedBy,
    Map,
    Filter,
    FindItem,
    Any,
    All,

    IsSome,
    IsNone,
    IsOk,
    IsErr,
    Unwrap,
    UnwrapOr,
    OkOr,
    OptionMap,
    ToOption,
    Context,
    ErrorMessage,
    ErrorCode,

    Kb,
    Mb,
    Gb,
    AbsInt,
    MinInt,
    MaxInt,
    ToFloat,
    ToInt,
    Round,
    Floor,
    AbsFloat,

    Spawn,

    ShellStatus,

    ShellPath,

    ShellBranch,

    SetPrompt,
    Disable,

    PromptAdd,

    PromptSlow,

    PromptNewLine,
    ParMap,
    TaskWait,
    TaskIsDone,
    Sleep,
}

#[derive(Debug)]
pub struct Func {
    pub code: Vec<Op>,
    /// Where in the script each instruction came from.
    pub pos: Vec<u32>,
    pub regs: u16,
    pub params: u16,
    pub captures: u16,
}

/// The name and fields of a struct or an enum variant.
#[derive(Debug)]
pub struct Shape {
    pub name: String,
    /// Empty for enum variants, whose fields have no names.
    pub fields: Vec<String>,
    pub len: u16,
}

#[derive(Debug)]
pub struct CommandPlan {
    pub stages: Vec<StagePlan>,
    /// Whether the script uses the output, or it goes to the terminal.
    pub capture: bool,
    pub args: u16,
}

#[derive(Debug)]
pub struct StagePlan {
    pub external: bool,
    pub words: Vec<PlanWord>,
    pub redirects: Vec<(Redirect, PlanWord)>,
}

#[derive(Debug)]
pub struct PlanWord {
    pub parts: Vec<PlanPart>,
    /// Stands for the files it matches.
    pub glob: bool,
}

#[derive(Debug)]
pub enum PlanPart {
    Text(String),
    Home,
    /// An argument, counted from the command's first register.
    Arg(u16),
    Splice(u16),
}

/// A script that passed every check.
/// What threads running the same script share.
#[derive(Debug)]
pub struct Code {
    /// The first is the script's body.
    pub funcs: Vec<Func>,
    pub shapes: Vec<Shape>,
    pub commands: Vec<CommandPlan>,
}

#[derive(Debug)]
pub struct Program {
    pub code: Arc<Code>,
    /// Apart from the code, as each thread needs its own.
    pub consts: Vec<Value>,
    /// Programs named in `$(...)`, to look for before running, and which
    /// command it is.
    pub needs: Vec<(String, Span, u16)>,
    /// What can be started from outside.
    pub entries: Vec<Entry>,
    /// Top-level variables, for a session to keep.
    pub variables: Vec<Variable>,
}

/// A top-level variable and where it is when the script ends.
#[derive(Clone, Debug)]
pub struct Variable {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    pub reg: Reg,
}
