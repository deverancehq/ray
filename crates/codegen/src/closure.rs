//! Function values: a record `[code, capture descriptor, captures...]` and a
//! thunk that unpacks it.
use crate::function::Lowering;
use ray_hir::{Expr, Type};

impl Lowering<'_, '_> {
    pub fn closure(&mut self, function: usize, captures: &[Expr], ty: &Type) -> String {
        let explicit = match ty {
            Type::Function(params, ..) => params.len(),
            _ => 0,
        };
        let types: Vec<Type> = captures.iter().map(|c| c.ty.clone()).collect();
        let fallible = matches!(ty, Type::Function(_, _, Some(_)));
        let thunk = self.thunk(function, explicit, &types, fallible);
        // Without captures the value never changes: an immortal constant, which
        // costs nothing and lets LLVM see which code an indirect call reaches.
        if captures.is_empty() {
            let global = self.emitter.module.global("function");
            let body = format!("{{ i64, ptr, ptr }} {{ i64 -1, ptr {thunk}, ptr null }}, align 8");
            self.emitter.module.define_global(&global, &body);
            return format!("ptrtoint (ptr {global} to i64)");
        }
        let descriptor = self.emitter.captures(&types);
        let values = self.arguments(captures);
        let record = self.call("ray_record", &[("i64", &(captures.len() + 2).to_string())]);
        let mut fields = vec![format!("ptrtoint (ptr {thunk} to i64)"), format!("ptrtoint (ptr {descriptor} to i64)")];
        fields.extend(values);
        for (i, v) in fields.iter().enumerate() {
            let pointer = self.field_pointer(&record, i, 1);
            self.store(v, &pointer);
        }
        record
    }

    fn thunk(&mut self, function: usize, explicit: usize, captures: &[Type], fallible: bool) -> String {
        let name = self.emitter.module.global("thunk");
        let mut body = crate::ir::Body::default();
        let mut header = vec!["i64 %env".to_string()];
        let mut args = Vec::new();
        for i in 0..explicit {
            header.push(format!("i64 %p{i}"));
            args.push(format!("i64 %p{i}"));
        }
        let env = body.value("inttoptr i64 %env to ptr");
        for (i, ty) in captures.iter().enumerate() {
            // After the reference count, the code and the descriptor.
            let at = body.value(format!("getelementptr i64, ptr {env}, i64 {}", i + 3));
            let v = body.value(format!("load i64, ptr {at}"));
            if self.emitter.heap(ty) {
                if self.emitter.cost {
                    self.emitter.module.declare("declare void @ray_retain(i64)".into());
                    body.line(format!("call void @ray_retain(i64 {v})"));
                } else {
                    body.line(format!("call void @retain(i64 {v})"));
                }
            }
            args.push(format!("i64 {v}"));
        }
        if fallible {
            header.push("ptr %error".into());
            args.push("ptr %error".into());
        }
        let result = body.value(format!("call i64 @ray.{function}({})", args.join(", ")));
        body.line(format!("ret i64 {result}"));
        let text = body.finish(&format!("internal i64 {name}({})", header.join(", ")));
        self.emitter.module.add_function(&text);
        name
    }

    pub fn apply(&mut self, callee: &Expr, args: &[Expr], error: Option<&str>) -> String {
        let closure = self.value(callee);
        let mark = self.temps.len();
        self.push_temp(&closure, &callee.ty);
        let values = self.arguments(args);
        let at = self.field_pointer(&closure, 0, 1);
        let code = self.body.value(format!("load ptr, ptr {at}"));
        let mut list = vec![format!("i64 {closure}")];
        list.extend(values.iter().map(|v| format!("i64 {v}")));
        if let Some(slot) = error {
            list.push(format!("ptr {slot}"));
        }
        let result = self.body.value(format!("call i64 {code}({})", list.join(", ")));
        // The closure is still this frame's while it runs.
        self.drop_temps(mark);
        self.release(&closure, &callee.ty);
        result
    }
}
