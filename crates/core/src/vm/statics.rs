//! Values of `static` items: each is computed once, when it is first used.

use std::sync::{Arc, Mutex};

use crate::tasks::{Plain, lock};
use crate::value::{Failure, Value};

use super::{Halt, Run, Vm};

/// What the tasks of a script share, by the number of the item.
pub type Shared = Arc<Vec<Mutex<Option<Plain>>>>;

#[derive(Default)]
pub struct Statics {
    pub values: Vec<Option<Value>>,
    shared: Shared,
}

impl Statics {
    pub fn new(count: usize) -> Self {
        Self {
            values: vec![None; count],
            shared: Arc::new((0..count).map(|_| Mutex::new(None)).collect()),
        }
    }

    /// For a task, which needs what is known here as a copy.
    pub fn share(&self) -> Shared {
        for (value, cell) in self.values.iter().zip(&*self.shared) {
            if let Some(value) = value {
                lock(cell).get_or_insert_with(|| value.into());
            }
        }
        Arc::clone(&self.shared)
    }

    pub fn of_task(shared: &Shared) -> Self {
        Self {
            values: vec![None; shared.len()],
            shared: Arc::clone(shared),
        }
    }
}

impl Vm<'_> {
    /// The value of an item, using registers from `top` to compute it.
    pub(super) fn static_value(&mut self, index: u16, top: usize) -> Run<Value> {
        let index = index as usize;
        if let Some(value) = &self.statics.values[index] {
            return Ok(value.clone());
        }
        let shared = Arc::clone(&self.statics.shared);
        // Others that need it wait until it is there. The compiler has made
        // sure that this one does not need itself.
        let mut cell = lock(&shared[index]);
        let value = match &*cell {
            Some(plain) => plain.into(),
            None => {
                let func = self.program.code.statics[index].func;
                let value = self.execute_nested(func, top)?;
                if let Value::Err(e) = value {
                    return Err(Halt::Panic(Failure::clone(&e)));
                }
                if self.in_task || !self.tasks.is_empty() {
                    *cell = Some((&value).into());
                }
                value
            }
        };
        self.statics.values[index] = Some(value.clone());
        Ok(value)
    }
}
