//! In-place mutation with copy on write along the path.
use crate::function::Lowering;
use ray_hir::{Expr, Place, Proj, Type};
use ray_source::Span;

/// How a statement changes its place.
pub enum Change<'a> {
    Assign(&'a Expr),
    Push(&'a Expr),
    Pop,
    Remove(&'a Expr),
}

impl Lowering<'_, '_> {
    /// Returns the value taken out by `Pop`.
    pub fn change(&mut self, place: &Place, change: Change, span: Span) -> Option<String> {
        // Everything is evaluated before any pointer into the value is taken.
        let operand = match change {
            Change::Assign(e) | Change::Push(e) | Change::Remove(e) => Some((self.value(e), e.ty.clone())),
            Change::Pop => None,
        };
        let mark = self.temps.len();
        if let Some((value, ty)) = &operand {
            self.push_temp(value, ty);
        }
        let mut keys = Vec::new();
        for proj in &place.path {
            if let Proj::Index(e) = proj {
                let v = self.value(e);
                self.push_temp(&v, &e.ty);
                keys.push((v, e.ty.clone()));
            }
        }

        let mut slot = self.locals[place.local].clone();
        let mut next_key = keys.iter();
        let mut inserted = false;
        for (i, proj) in place.path.iter().enumerate() {
            let container = place.types[i].clone();
            let object = self.unique(&slot, &container);
            match proj {
                Proj::Field(index) => slot = self.field_pointer(&object, *index, 1),
                Proj::Index(_) => {
                    let Some((key, key_type)) = next_key.next() else { break };
                    let is_map = matches!(self.emitter.repr(&container), Type::Map(..));
                    let last = i + 1 == place.path.len();
                    if is_map && last && matches!(change, Change::Assign(_)) {
                        let Some((value, _)) = &operand else { break };
                        let descriptor = self.emitter.descriptor(&container);
                        // The map takes ownership of the key and the value.
                        self.call_void(
                            "ray_map_set",
                            &[("i64", &object), ("i64", key), ("i64", value), ("ptr", &descriptor)],
                        );
                        inserted = true;
                    } else {
                        let name = if is_map { "ray_map_slot" } else { "ray_list_slot" };
                        let at = self.location(span);
                        self.emitter.module.declare(format!("declare ptr @{name}(i64, i64, ptr)"));
                        slot = self.body.value(format!("call ptr @{name}(i64 {object}, i64 {key}, ptr {at})"));
                        self.release(key, key_type);
                        self.forget_temp(key);
                    }
                }
            }
        }
        // Nothing below can stop the program: what was evaluated changes hands.
        self.drop_temps(mark);
        let mut taken = None;
        match change {
            Change::Assign(_) => {
                if let Some((value, _)) = &operand {
                    if !inserted {
                        let old = self.load(&slot);
                        self.release(&old, &place.ty);
                        self.store(value, &slot);
                    }
                }
            }
            Change::Push(_) => {
                let list = self.unique(&slot, &place.ty);
                if let Some((value, _)) = &operand {
                    self.call_void("ray_list_push", &[("i64", &list), ("i64", value)]);
                }
            }
            Change::Pop => {
                let list = self.unique(&slot, &place.ty);
                let descriptor = self.emitter.descriptor(&place.ty);
                taken = Some(self.call("ray_list_pop", &[("i64", &list), ("ptr", &descriptor)]));
            }
            Change::Remove(_) => {
                let map = self.unique(&slot, &place.ty);
                let descriptor = self.emitter.descriptor(&place.ty);
                if let Some((key, ty)) = &operand {
                    self.call_void("ray_map_remove", &[("i64", &map), ("i64", key), ("ptr", &descriptor)]);
                    self.release(key, ty);
                }
            }
        }
        taken
    }

    /// Makes the value in `slot` exclusive and returns it.
    fn unique(&mut self, slot: &str, ty: &Type) -> String {
        let descriptor = self.emitter.descriptor(ty);
        self.call_void("ray_unique", &[("ptr", slot), ("ptr", &descriptor)]);
        self.load(slot)
    }
}
