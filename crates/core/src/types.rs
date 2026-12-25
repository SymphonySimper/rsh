//! Types, and the unification that infers them.

use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub enum Type {
    Unit,
    Bool,
    Int,
    Float,
    Str,
    /// Text at run time. It can be used as `str`, but not the other way.
    Path,
    /// The error inside a `Result`.
    Error,
    List(Rc<Type>),
    /// Its keys and its values.
    Map(Rc<(Type, Type)>),
    Set(Rc<Type>),
    Option(Rc<Type>),
    Result(Rc<Type>),
    /// Work in the background, and what it returns.
    Task(Rc<Type>),
    /// A program and its arguments, before it runs.
    Command,
    ExitStatus,
    /// How long something took.
    Duration,
    /// A moment, to measure from.
    Instant,
    /// What `shell::set_prompt` gives to its function.
    Prompt,
    /// An index into the program's structs.
    Struct(u16),
    /// An index into the program's enums.
    Enum(u16),
    Fn(Rc<FnType>),
    /// Not known yet: an index into [`Unifier::vars`].
    Var(u32),
    /// The type of `return` and other expressions that never finish.
    Never,
    /// Already reported as an error, so it matches anything.
    Unknown,
}

#[derive(Debug, PartialEq)]
pub struct FnType {
    pub params: Vec<Type>,
    pub ret: Type,
}

impl Type {
    pub fn list(item: Type) -> Self {
        Self::List(Rc::new(item))
    }

    pub fn map(key: Type, value: Type) -> Self {
        Self::Map(Rc::new((key, value)))
    }

    pub fn set(key: Type) -> Self {
        Self::Set(Rc::new(key))
    }

    pub fn option(item: Type) -> Self {
        Self::Option(Rc::new(item))
    }

    pub fn result(item: Type) -> Self {
        Self::Result(Rc::new(item))
    }

    pub fn task(item: Type) -> Self {
        Self::Task(Rc::new(item))
    }

    pub fn func(params: Vec<Type>, ret: Type) -> Self {
        Self::Fn(Rc::new(FnType { params, ret }))
    }
}

#[derive(Default)]
pub struct Unifier {
    vars: Vec<Option<Type>>,
}

impl Unifier {
    pub fn fresh(&mut self) -> Type {
        self.vars.push(None);
        Type::Var(self.vars.len() as u32 - 1)
    }

    /// Follows variables until something known, without looking inside it.
    pub fn resolve(&self, ty: &Type) -> Type {
        let mut ty = ty;
        while let Type::Var(id) = ty {
            match &self.vars[*id as usize] {
                Some(known) => ty = known,
                None => break,
            }
        }
        ty.clone()
    }

    fn occurs(&self, id: u32, ty: &Type) -> bool {
        match self.resolve(ty) {
            Type::Var(other) => other == id,
            Type::List(t) | Type::Set(t) | Type::Option(t) | Type::Result(t) | Type::Task(t) => {
                self.occurs(id, &t)
            }
            Type::Map(t) => self.occurs(id, &t.0) || self.occurs(id, &t.1),
            Type::Fn(f) => self.occurs(id, &f.ret) || f.params.iter().any(|p| self.occurs(id, p)),
            _ => false,
        }
    }

    /// Makes two types equal, or reports that they cannot be.
    pub fn unify(&mut self, a: &Type, b: &Type) -> bool {
        let (a, b) = (self.resolve(a), self.resolve(b));
        match (&a, &b) {
            (Type::Unknown | Type::Never, _) | (_, Type::Unknown | Type::Never) => true,
            (Type::Var(x), Type::Var(y)) if x == y => true,
            (Type::Var(id), other) | (other, Type::Var(id)) => {
                let fits = !self.occurs(*id, other);
                if fits {
                    self.vars[*id as usize] = Some(other.clone());
                }
                fits
            }
            (Type::Map(x), Type::Map(y)) => self.unify(&x.0, &y.0) && self.unify(&x.1, &y.1),
            (Type::List(x), Type::List(y))
            | (Type::Set(x), Type::Set(y))
            | (Type::Option(x), Type::Option(y))
            | (Type::Result(x), Type::Result(y))
            | (Type::Task(x), Type::Task(y)) => self.unify(x, y),
            (Type::Fn(x), Type::Fn(y)) => {
                x.params.len() == y.params.len()
                    && x.params
                        .iter()
                        .zip(&y.params)
                        .all(|(x, y)| self.unify(x, y))
                    && self.unify(&x.ret, &y.ret)
            }
            _ => a == b,
        }
    }
}
