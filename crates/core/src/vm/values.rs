//! Registers, and comparing what is in them.

use crate::value::{Other, Value};

use super::Vm;

impl<'p> Vm<'p> {
    /// Puts values in the first registers.
    pub fn load(&mut self, values: Vec<Value>) {
        self.regs = values;
    }

    pub fn take(&mut self, reg: usize) -> Value {
        std::mem::take(&mut self.regs[reg])
    }

    pub fn put(&mut self, reg: usize, value: Value) {
        self.regs[reg] = value;
    }

    pub fn reg(&self, reg: usize) -> &Value {
        &self.regs[reg]
    }

    pub(super) fn reserve(&mut self, len: usize) {
        if self.regs.len() < len {
            self.regs.resize(len, Value::Unit);
        }
    }
}

/// Orders two values of the same type. `None` if either is not a number.
pub fn compare(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
        (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        (Value::Other(a), Value::Other(b)) => match (&**a, &**b) {
            (Other::Duration(a), Other::Duration(b)) => Some(a.cmp(b)),
            _ => None,
        },
        _ => None,
    }
}
