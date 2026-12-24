//! What maps and sets can do.

use std::rc::Rc;

use super::option;
use crate::ids::Builtin as B;
use crate::map::{Key, Keyed, Map, Set};
use crate::value::Value;
use crate::vm::{Vm, typed};

pub fn run(vm: &mut Vm, id: B, base: usize) -> Value {
    match id {
        B::MapNew => return map(Map::default()),
        B::SetNew => return set(Set::default()),
        B::SetFrom => {
            let items = Rc::unwrap_or_clone(typed!(vm.take(base), List));
            return set(items.into_iter().map(Key::from).collect());
        }
        B::Insert | B::Remove => return change(vm, id, base),
        _ => {}
    }
    let own = typed!(vm.take(base), Keyed);
    let mut key = || Key::from(vm.take(base + 1));
    match (&*own, id) {
        (Keyed::Map(own), B::MapGet) => option(own.get(&key()).cloned()),
        (Keyed::Map(own), B::MapValues) => Value::list(own.values().cloned().collect()),
        (Keyed::Map(own), B::MapLen) => Value::Int(own.len() as i64),
        (Keyed::Map(own), B::MapIsEmpty) => Value::Bool(own.is_empty()),
        (Keyed::Map(own), B::MapContains) => Value::Bool(own.contains_key(&key())),
        (Keyed::Map(own), _) => Value::list(own.keys().map(Value::from).collect()),

        (Keyed::Set(own), B::MapLen) => Value::Int(own.len() as i64),
        (Keyed::Set(own), B::MapIsEmpty) => Value::Bool(own.is_empty()),
        (Keyed::Set(own), B::MapContains) => Value::Bool(own.contains(&key())),
        (Keyed::Set(own), B::MapKeys) => Value::list(own.iter().map(Value::from).collect()),
        (Keyed::Set(own), _) => {
            let other = typed!(vm.take(base + 1), Keyed);
            let Keyed::Set(other) = &*other else {
                unreachable!("the checker knows the type")
            };
            set(match id {
                B::Union => own.union(other).cloned().collect(),
                B::Intersection => own.intersection(other).cloned().collect(),
                _ => own.difference(other).cloned().collect(),
            })
        }
    }
}

/// Changes the map or set in the register, and leaves it there. Nothing else
/// holds it unless it is shared, so that this does not copy it.
fn change(vm: &mut Vm, id: B, base: usize) -> Value {
    let mut own = typed!(vm.take(base), Keyed);
    let key = Key::from(vm.take(base + 1));
    let insert = id == B::Insert;
    let result = match Rc::make_mut(&mut own) {
        Keyed::Map(own) => option(match insert {
            true => own.insert(key, vm.take(base + 2)),
            false => own.remove(&key),
        }),
        Keyed::Set(own) => Value::Bool(match insert {
            true => own.insert(key),
            false => own.remove(&key),
        }),
    };
    vm.put(base, Value::Keyed(own));
    result
}

fn map(map: Map) -> Value {
    Value::Keyed(Rc::new(Keyed::Map(map)))
}

fn set(set: Set) -> Value {
    Value::Keyed(Rc::new(Keyed::Set(set)))
}
