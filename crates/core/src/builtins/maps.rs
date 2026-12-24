//! What maps and sets can do.

use std::rc::Rc;

use super::option;
use crate::ids::Builtin as B;
use crate::map::{Key, Set};
use crate::value::Value;
use crate::vm::{Vm, typed};

pub fn run(vm: &mut Vm, id: B, base: usize) -> Value {
    if matches!(id, B::Insert | B::Remove) {
        return change(vm, id, base);
    }
    let own = vm.take(base);
    let key = |vm: &mut Vm| Key::from(vm.take(base + 1));
    let keys = |found: &mut dyn Iterator<Item = &Key>| found.map(Value::from).collect();
    match (id, own) {
        (B::MapNew, _) => Value::Map(Rc::default()),
        (B::SetNew, _) => Value::Set(Rc::default()),
        (B::SetFrom, Value::List(list)) => {
            let items = Rc::unwrap_or_clone(list);
            Value::Set(Rc::new(items.into_iter().map(Key::from).collect()))
        }
        (B::MapGet, Value::Map(map)) => option(map.get(&key(vm)).cloned()),
        (B::MapValues, Value::Map(map)) => Value::list(map.values().cloned().collect()),

        (B::MapLen, Value::Map(map)) => Value::Int(map.len() as i64),
        (B::MapLen, Value::Set(set)) => Value::Int(set.len() as i64),
        (B::MapIsEmpty, Value::Map(map)) => Value::Bool(map.is_empty()),
        (B::MapIsEmpty, Value::Set(set)) => Value::Bool(set.is_empty()),
        (B::MapContains, Value::Map(map)) => Value::Bool(map.contains_key(&key(vm))),
        (B::MapContains, Value::Set(set)) => Value::Bool(set.contains(&key(vm))),
        (B::MapKeys, Value::Map(map)) => Value::list(keys(&mut map.keys())),
        (B::MapKeys, Value::Set(set)) => Value::list(keys(&mut set.iter())),

        (_, Value::Set(set)) => {
            let other = typed!(vm.take(base + 1), Set);
            let set: Set = match id {
                B::Union => set.union(&other).cloned().collect(),
                B::Intersection => set.intersection(&other).cloned().collect(),
                _ => set.difference(&other).cloned().collect(),
            };
            Value::Set(Rc::new(set))
        }
        _ => unreachable!("the checker knows the type"),
    }
}

/// Changes the map or set in the register, and leaves it there. Nothing else
/// holds it unless it is shared, so that this does not copy it.
fn change(vm: &mut Vm, id: B, base: usize) -> Value {
    let mut own = vm.take(base);
    let key = Key::from(vm.take(base + 1));
    let result = match &mut own {
        Value::Map(map) => {
            let map = Rc::make_mut(map);
            option(match id {
                B::Insert => map.insert(key, vm.take(base + 2)),
                _ => map.remove(&key),
            })
        }
        Value::Set(set) => {
            let set = Rc::make_mut(set);
            Value::Bool(match id {
                B::Insert => set.insert(key),
                _ => set.remove(&key),
            })
        }
        _ => unreachable!("the checker knows the type"),
    };
    vm.put(base, own);
    result
}
