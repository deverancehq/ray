//! Expressions. `value` always returns a reference owned by the caller.
use crate::function::Lowering;
use crate::place::Change;
use ray_hir::{BinaryOp, Expr, ExprKind, Type};

impl Lowering<'_, '_> {
    pub fn value(&mut self, e: &Expr) -> String {
        self.at(e.span);
        match &e.kind {
            ExprKind::Integer(v) => v.to_string(),
            ExprKind::Decimal(v) => self.emitter.module.decimal(*v),
            ExprKind::Float(v) => (v.to_bits() as i64).to_string(),
            ExprKind::Boolean(v) => i64::from(*v).to_string(),
            ExprKind::Text(s) => self.emitter.module.text(s),
            ExprKind::None => "0".into(),
            ExprKind::Some(inner) => {
                let v = self.value(inner);
                self.call("ray_box", &[("i64", &v)])
            }
            ExprKind::Constant(function) => {
                let slot = format!("@constant.{function}");
                self.emitter.module.declare(format!("{slot} = internal global i64 0"));
                let make = format!("@ray.{function}");
                let descriptor = self.emitter.descriptor(&e.ty);
                self.call("ray_constant", &[("ptr", &slot), ("ptr", &make), ("ptr", &descriptor)])
            }
            ExprKind::Guard { value, check, allowed } => {
                let v = self.value(value);
                let names: Vec<String> = allowed.iter().map(|a| self.emitter.module.cstring(a)).collect();
                let list = self.array("ptr", &names);
                let at = self.location(value.span);
                let count = names.len().to_string();
                self.call_void(check, &[("i64", &v), ("ptr", &list), ("i64", &count), ("ptr", &at)]);
                v
            }
            ExprKind::Ref(id) => {
                let slot = self.local_slot(*id);
                self.body.value(format!("ptrtoint ptr {} to i64", slot.pointer))
            }
            ExprKind::Local { id, moved } => {
                let slot = self.local_slot(*id);
                let v = self.load(&slot.pointer);
                if *moved && self.emitter.heap(&slot.ty) {
                    self.store("0", &slot.pointer);
                } else {
                    self.retain(&v, &slot.ty);
                }
                v
            }
            ExprKind::Field { base, index } => {
                let (owner, owned) = self.borrow(base);
                let pointer = self.field_pointer(&owner, *index, 1);
                let v = self.load(&pointer);
                self.retain(&v, &e.ty);
                if owned {
                    self.release(&owner, &base.ty);
                }
                v
            }
            ExprKind::Index { base, index } => self.index(e, base, index),
            ExprKind::Concat(parts) => {
                let values = self.arguments(parts);
                let array = self.array("i64", &values);
                let out = self.call("ray_text_concat", &[("ptr", &array), ("i64", &values.len().to_string())]);
                // The first part is consumed: it may become the result.
                self.release_values(&values[1..], &parts[1..]);
                out
            }
            ExprKind::Call { function, args } => {
                if e.fails.is_some() {
                    unreachable!("fallible calls are lowered through `fallible`");
                }
                self.user_call(*function, args, None)
            }
            ExprKind::Builtin { builtin, args } => self.builtin(e, *builtin, args, None),
            ExprKind::Native { symbol, args, describe, hosts } => {
                if e.fails.is_some() {
                    unreachable!("fallible calls are lowered through `fallible`");
                }
                let at = ray_hir::takes_location(symbol).then_some(e.span);
                self.native(symbol, args, describe, hosts.as_deref(), at, None)
            }
            ExprKind::Foreign { shim, variadic, symbol, address, args, params, result } => {
                self.foreign(symbol, *address, args, params, result, *variadic, shim.as_deref(), e.span)
            }
            ExprKind::Record { fields, .. } => {
                let values = self.arguments(fields);
                let record = self.call("ray_record", &[("i64", &values.len().to_string())]);
                self.fill(&record, &values, 1);
                record
            }
            // Without fields there is only the tag: one value for all, never allocated.
            ExprKind::Variant { variant, fields, .. } if fields.is_empty() => {
                let name = format!("@tag.{variant}");
                self.emitter
                    .module
                    .declare(format!("{name} = private constant {{ i64, i64 }} {{ i64 -1, i64 {variant} }}, align 8"));
                format!("ptrtoint (ptr {name} to i64)")
            }
            ExprKind::Variant { variant, fields, .. } => {
                let values = self.arguments(fields);
                // A union is a record whose first field is the tag.
                let union = self.call("ray_record", &[("i64", &(values.len() + 1).to_string())]);
                self.fill(&union, &[variant.to_string()], 1);
                self.fill(&union, &values, 2);
                union
            }
            ExprKind::List(items) => {
                let values = self.arguments(items);
                let list = self.call("ray_list_new", &[("i64", &values.len().to_string())]);
                for v in &values {
                    self.call_void("ray_list_push", &[("i64", &list), ("i64", v)]);
                }
                list
            }
            ExprKind::Map(entries) => self.map_literal(&e.ty, entries),
            ExprKind::Pop(place) => self.change(place, Change::Pop, e.span).unwrap_or_else(|| "0".into()),
            ExprKind::Not(inner) => {
                let v = self.value(inner);
                self.body.value(format!("xor i64 {v}, 1"))
            }
            ExprKind::Negate(inner) => {
                let v = self.value(inner);
                let out = self.negate(&v, &e.ty, e.span);
                self.release(&v, &inner.ty);
                out
            }
            ExprKind::Binary { op: op @ (BinaryOp::And | BinaryOp::Or), left, right } => {
                let result = self.body.alloca();
                let l = self.value(left);
                self.store(&l, &result);
                let more = self.body.label("more");
                let done = self.body.label("done");
                if *op == BinaryOp::And {
                    self.body.branch_nonzero(&l, &more, &done);
                } else {
                    self.body.branch_nonzero(&l, &done, &more);
                }
                self.body.start(&more);
                let r = self.value(right);
                self.store(&r, &result);
                self.body.jump(&done);
                self.body.start(&done);
                self.load(&result)
            }
            ExprKind::Binary { op, left, right } => {
                let mark = self.temps.len();
                let l = self.value(left);
                self.push_temp(&l, &left.ty);
                let r = self.value(right);
                // Both stay owned while the operator may stop the program.
                self.push_temp(&r, &right.ty);
                let out = self.binary(*op, &l, &r, &left.ty, e.span);
                self.drop_temps(mark);
                self.release(&l, &left.ty);
                self.release(&r, &right.ty);
                out
            }
            ExprKind::Match { stmt, result } => {
                self.stmt(stmt);
                let slot = self.local_slot(*result);
                let v = self.load(&slot.pointer);
                self.store("0", &slot.pointer);
                v
            }
            ExprKind::Closure { function, captures } => self.closure(*function, captures, &e.ty),
            ExprKind::Apply { callee, args } => {
                if e.fails.is_some() {
                    unreachable!("fallible calls are lowered through `fallible`");
                }
                self.apply(callee, args, None)
            }
            ExprKind::Try { call, on_error } => {
                let (result, error) = self.fallible(call);
                let failed = self.body.label("failed");
                let ok = self.body.label("ok");
                self.body.branch_nonzero(&error, &failed, &ok);
                self.body.start(&failed);
                let original = call.fails.clone().unwrap_or(Type::Unknown);
                match on_error {
                    Some(handler) => {
                        match handler.binding {
                            Some(local) => {
                                let slot = self.local_slot(local);
                                self.store(&error, &slot.pointer);
                            }
                            None => self.release(&error, &original),
                        }
                        let replacement = self.value(&handler.error);
                        let ty = handler.error.ty.clone();
                        self.propagate(&replacement, &ty, e.span);
                    }
                    None => self.propagate(&error, &original, e.span),
                }
                self.body.jump(&ok);
                self.body.start(&ok);
                result
            }
        }
    }

    fn map_literal(&mut self, ty: &Type, entries: &[(Expr, Expr)]) -> String {
        let key = match self.emitter.repr(ty) {
            Type::Map(key, _) => *key,
            _ => Type::Integer,
        };
        let flat: Vec<Expr> = entries.iter().flat_map(|(k, v)| [k.clone(), v.clone()]).collect();
        let values = self.arguments(&flat);
        let key = self.emitter.descriptor(&key);
        let map = self.call("ray_map_new", &[("ptr", &key)]);
        let descriptor = self.emitter.descriptor(ty);
        for pair in values.chunks(2) {
            self.call_void("ray_map_set", &[("i64", &map), ("i64", &pair[0]), ("i64", &pair[1]), ("ptr", &descriptor)]);
        }
        map
    }

    /// Runs a call that can fail; returns its result and the error (0 if none).
    pub fn fallible(&mut self, e: &Expr) -> (String, String) {
        let slot = self.body.alloca();
        self.store("0", &slot);
        let result = match &e.kind {
            ExprKind::Call { function, args } => self.user_call(*function, args, Some(&slot)),
            ExprKind::Builtin { builtin, args } => self.builtin(e, *builtin, args, Some(&slot)),
            ExprKind::Native { symbol, args, describe, hosts } => {
                self.native(symbol, args, describe, hosts.as_deref(), None, Some(&slot))
            }
            ExprKind::Apply { callee, args } => self.apply(callee, args, Some(&slot)),
            _ => unreachable!("only calls can fail"),
        };
        let error = self.load(&slot);
        (result, error)
    }

    /// Evaluates in order; partial results are released if a later one fails.
    pub fn arguments(&mut self, args: &[Expr]) -> Vec<String> {
        let start = self.temps.len();
        let values: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let v = self.value(a);
                // Nothing is evaluated after the last one before it is used.
                if i + 1 < args.len() {
                    self.push_temp(&v, &a.ty);
                }
                v
            })
            .collect();
        self.drop_temps(start);
        values
    }

    pub fn release_values(&mut self, values: &[String], exprs: &[Expr]) {
        for (v, e) in values.iter().zip(exprs) {
            self.release(v, &e.ty);
        }
    }

    fn user_call(&mut self, function: usize, args: &[Expr], error: Option<&str>) -> String {
        let mut list: Vec<String> = self.arguments(args).into_iter().map(|v| format!("i64 {v}")).collect();
        if let Some(slot) = error {
            list.push(format!("ptr {slot}"));
        }
        self.body.value(format!("call i64 @ray.{function}({})", list.join(", ")))
    }

    /// A value to read without owning it, when a variable already does.
    fn borrow(&mut self, e: &Expr) -> (String, bool) {
        match &e.kind {
            ExprKind::Local { id, moved: false } => {
                let slot = self.local_slot(*id);
                (self.load(&slot.pointer), false)
            }
            _ => (self.value(e), true),
        }
    }

    fn index(&mut self, e: &Expr, base: &Expr, index: &Expr) -> String {
        let key = self.value(index);
        let mark = self.temps.len();
        self.push_temp(&key, &index.ty);
        let (owner, owned) = self.borrow(base);
        self.drop_temps(mark);
        let at = self.location(e.span);
        let slot = self.body.fresh("slot");
        let name = match self.emitter.repr(&base.ty) {
            Type::Map(..) => "ray_map_slot",
            _ => "ray_list_slot",
        };
        self.emitter.module.declare(format!("declare ptr @{name}(i64, i64, ptr)"));
        self.body.line(format!("{slot} = call ptr @{name}(i64 {owner}, i64 {key}, ptr {at})"));
        let v = self.load(&slot);
        self.retain(&v, &e.ty);
        self.release(&key, &index.ty);
        if owned {
            self.release(&owner, &base.ty);
        }
        v
    }

    /// Address of the `index`-th slot after the reference count.
    pub fn field_pointer(&mut self, object: &str, index: usize, first: usize) -> String {
        let pointer = self.body.value(format!("inttoptr i64 {object} to ptr"));
        self.body.value(format!("getelementptr i64, ptr {pointer}, i64 {}", index + first))
    }

    fn fill(&mut self, object: &str, values: &[String], first: usize) {
        for (i, v) in values.iter().enumerate() {
            let pointer = self.field_pointer(object, i, first);
            self.store(v, &pointer);
        }
    }

    /// A stack array holding `values`.
    pub fn array(&mut self, ty: &str, values: &[String]) -> String {
        let array = self.body.array(ty, values.len().max(1));
        for (i, v) in values.iter().enumerate() {
            let pointer = self.body.value(format!("getelementptr {ty}, ptr {array}, i64 {i}"));
            self.body.line(format!("store {ty} {v}, ptr {pointer}"));
        }
        array
    }
}
