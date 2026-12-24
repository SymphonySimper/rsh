//! Maps and sets.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, DefaultHasher};
use std::rc::Rc;

use crate::value::{Data, Value};

/// Without a random start, so that a script does the same each time it runs.
type State = BuildHasherDefault<DefaultHasher>;

pub type Map = HashMap<Key, Value, State>;
pub type Set = HashSet<Key, State>;

/// Either of them. One kind of [`Value`] for both keeps the virtual machine
/// faster than two would.
#[derive(Clone, Debug, PartialEq)]
pub enum Keyed {
    Map(Map),
    Set(Set),
}

/// A value that can be looked up. Others change, or can differ from themselves,
/// so the checker refuses them: see `not_a_key`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Unit,
    None,
    Bool(bool),
    Int(i64),
    Tag(u16),
    Str(Rc<String>),
    List(Rc<[Key]>),
    Data(u16, Rc<[Key]>),
}

impl From<Value> for Key {
    fn from(value: Value) -> Self {
        let all = |values: &[Value]| values.iter().cloned().map(Self::from).collect();
        match value {
            Value::Unit => Self::Unit,
            Value::None => Self::None,
            Value::Bool(v) => Self::Bool(v),
            Value::Int(v) => Self::Int(v),
            Value::Tag(v) => Self::Tag(v),
            Value::Str(v) => Self::Str(v),
            Value::List(v) => Self::List(all(&v)),
            Value::Data(v) => Self::Data(v.shape, all(&v.fields)),
            _ => unreachable!("the checker knows the type"),
        }
    }
}

impl From<&Key> for Value {
    fn from(key: &Key) -> Self {
        let all = |keys: &[Key]| keys.iter().map(Self::from).collect();
        match key {
            Key::Unit => Self::Unit,
            Key::None => Self::None,
            Key::Bool(v) => Self::Bool(*v),
            Key::Int(v) => Self::Int(*v),
            Key::Tag(v) => Self::Tag(*v),
            Key::Str(v) => Self::Str(Rc::clone(v)),
            Key::List(v) => Self::list(all(v)),
            Key::Data(shape, v) => {
                let (shape, fields) = (*shape, all(v));
                Self::Data(Rc::new(Data { shape, fields }))
            }
        }
    }
}
