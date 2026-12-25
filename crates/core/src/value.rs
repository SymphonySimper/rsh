//! Values while a script runs.
//!
//! The checker already knows every type, so `Some(x)` and `Ok(x)` are stored
//! as plain `x`. That makes `Option` and `Result` free, and is why the checker
//! rejects types such as `Option<Option<int>>`.

use std::fmt::Write;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::bytecode::Shape;
use crate::commands::Step;
use crate::duration;
use crate::exit::{self, Exit};
use crate::map::{Key, Keyed};
use crate::tasks::Task;

/// Copying a value is cheap: text and lists are shared until changed.
#[derive(Clone, Debug, Default)]
pub enum Value {
    #[default]
    Unit,
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// An enum variant without fields.
    Tag(u16),
    Str(Rc<String>),
    List(Rc<Vec<Value>>),
    Keyed(Rc<Keyed>),
    Data(Rc<Data>),
    Fn(Rc<Closure>),
    Err(Rc<Failure>),
    Task(Arc<Task>),
    Command(Rc<Vec<Step>>),
    Other(Rc<Other>),
}

/// What few scripts use. One kind of [`Value`] for all of it keeps the virtual
/// machine faster than several would.
#[derive(Clone, Debug, PartialEq)]
pub enum Other {
    /// How a program ended. Nothing if it did not fail.
    Exit(Option<Exit>),
    Duration(Duration),
    Instant(Instant),
}

impl From<Other> for Value {
    fn from(other: Other) -> Self {
        Self::Other(Rc::new(other))
    }
}

/// A struct, or an enum variant with fields.
#[derive(Clone, Debug)]
pub struct Data {
    pub shape: u16,
    pub fields: Vec<Value>,
}

#[derive(Debug)]
pub struct Closure {
    pub func: u16,
    pub captures: Vec<Value>,
}

/// The `Error` type.
#[derive(Clone, Debug)]
pub struct Failure {
    pub message: String,
    /// A program's exit status, or 1.
    pub code: i32,
    /// Where in the script it happened.
    pub pos: u32,
}

impl Value {
    pub fn str(text: impl Into<String>) -> Self {
        Self::Str(Rc::new(text.into()))
    }

    pub fn list(items: Vec<Value>) -> Self {
        Self::List(Rc::new(items))
    }

    /// Whether this holds nothing that somebody else could share.
    #[inline(always)]
    pub fn is_plain(&self) -> bool {
        matches!(
            self,
            Self::Unit | Self::None | Self::Bool(_) | Self::Int(_) | Self::Float(_) | Self::Tag(_)
        )
    }

    /// Adds the value's text to `out`, as `print` shows it.
    pub fn show(&self, shapes: &[Shape], out: &mut String) {
        self.write(shapes, out, false);
    }

    fn write(&self, shapes: &[Shape], out: &mut String, nested: bool) {
        // Writing to a `String` cannot fail.
        let _ = match self {
            Self::Unit => write!(out, "()"),
            Self::None => write!(out, "None"),
            Self::Bool(v) => write!(out, "{v}"),
            Self::Int(v) => write!(out, "{v}"),
            Self::Float(v) => write!(out, "{v:?}"),
            Self::Tag(shape) => write!(out, "{}", shapes[*shape as usize].name),
            Self::Str(v) if nested => write!(out, "{v:?}"),
            Self::Str(v) => {
                out.push_str(v);
                Ok(())
            }
            Self::List(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    item.write(shapes, out, true);
                }
                out.push(']');
                Ok(())
            }
            Self::Keyed(keyed) => {
                let keys: Vec<(&Key, Option<&Self>)> = match &**keyed {
                    Keyed::Map(map) => map.iter().map(|(key, v)| (key, Some(v))).collect(),
                    Keyed::Set(set) => set.iter().map(|key| (key, None)).collect(),
                };
                out.push('{');
                for (i, (key, value)) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    Self::from(key).write(shapes, out, true);
                    if let Some(value) = value {
                        out.push_str(": ");
                        value.write(shapes, out, true);
                    }
                }
                out.push('}');
                Ok(())
            }
            Self::Data(data) => {
                let shape = &shapes[data.shape as usize];
                let named = !shape.fields.is_empty();
                out.push_str(&shape.name);
                out.push_str(if named { " { " } else { "(" });
                for (i, value) in data.fields.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    if let Some(field) = shape.fields.get(i) {
                        let _ = write!(out, "{field}: ");
                    }
                    value.write(shapes, out, true);
                }
                out.push_str(if named { " }" } else { ")" });
                Ok(())
            }
            Self::Fn(_) => write!(out, "fn"),
            Self::Task(_) => write!(out, "task"),
            Self::Command(_) => write!(out, "command"),
            Self::Other(other) => match &**other {
                Other::Exit(exit) => write!(out, "{}", exit::show(exit.as_ref())),
                Other::Duration(time) => write!(out, "{}", duration::show(*time)),
                Other::Instant(_) => write!(out, "instant"),
            },
            Self::Err(e) => write!(out, "{}", e.message),
        };
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unit, Self::Unit) | (Self::None, Self::None) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Tag(a), Self::Tag(b)) => a == b,
            (Self::Str(a), Self::Str(b)) => a == b,
            (Self::List(a), Self::List(b)) => a == b,
            (Self::Keyed(a), Self::Keyed(b)) => a == b,
            (Self::Data(a), Self::Data(b)) => a.shape == b.shape && a.fields == b.fields,
            (Self::Err(a), Self::Err(b)) => a.message == b.message && a.code == b.code,
            (Self::Task(a), Self::Task(b)) => Arc::ptr_eq(a, b),
            (Self::Command(a), Self::Command(b)) => a == b,
            (Self::Other(a), Self::Other(b)) => a == b,
            _ => false,
        }
    }
}
