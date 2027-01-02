//! The C boundary: layout descriptors for the runtime (ffi.c), calls into C
//! and the functions through which C calls back.
//!
//! Every conversion is the runtime's: a value goes into memory laid out as C
//! does, checked on the way, and the LLVM type is loaded from there.
use crate::function::{Emitter, Lowering};
use ray_hir::{Builtin, CParam, CSource, CType, Expr, ExprKind, Type};
use ray_source::Span;
use std::fmt::Write;

fn round(size: u64, align: u64) -> u64 {
    size.div_ceil(align) * align
}

/// The type of a value passed to C, and how a small integer is widened.
fn llvm(ty: &CType) -> (&'static str, &'static str) {
    match ty {
        CType::Unit => ("void", ""),
        CType::Signed(8) => ("i8", "signext "),
        CType::Signed(16) => ("i16", "signext "),
        CType::Unsigned(8) => ("i8", "zeroext "),
        CType::Unsigned(16) => ("i16", "zeroext "),
        CType::Signed(32) | CType::Unsigned(32) => ("i32", ""),
        CType::Signed(_) | CType::Unsigned(_) | CType::Boolean => ("i64", ""),
        CType::Float(32) => ("float", ""),
        CType::Float(_) => ("double", ""),
        _ => ("ptr", ""),
    }
}

impl Emitter<'_> {
    /// Size and alignment, as the System V ABIs of x86-64 and AArch64 lay out.
    fn c_layout(&self, ty: &CType) -> (u64, u64) {
        match ty {
            CType::Unit | CType::Opaque(_) => (0, 1),
            CType::Signed(bits) | CType::Unsigned(bits) | CType::Float(bits) => {
                (u64::from(*bits) / 8, u64::from(*bits) / 8)
            }
            CType::Array(item, count) => {
                let (size, align) = self.c_layout(item);
                (size * u64::from(*count), align)
            }
            CType::Struct(id) => {
                let (end, align) = self.c_fields(*id).1;
                (round(end, align), align)
            }
            CType::Nullable(of) => self.c_layout(of),
            _ => (8, 8),
        }
    }

    /// The offset of each field, then where they end and their alignment.
    fn c_fields(&self, id: usize) -> (Vec<u64>, (u64, u64)) {
        let (mut end, mut widest) = (0, 1);
        let union = self.program.unions.contains(&id);
        let offsets = self.program.layouts[&id]
            .iter()
            .map(|field| {
                let (size, align) = self.c_layout(field);
                let at = if union { 0 } else { round(end, align) };
                end = end.max(at + size);
                widest = widest.max(align);
                at
            })
            .collect();
        (offsets, (end, widest))
    }

    /// The `RayC` constant the runtime converts by (ffi.c).
    pub fn c_descriptor(&mut self, ty: &CType) -> String {
        if let Some(found) = self.c_descriptors.get(ty) {
            return found.clone();
        }
        let name = self.module.global("ctype");
        self.c_descriptors.insert(ty.clone(), name.clone());
        let (mut count, mut item, mut fields) = (0, "null".to_string(), "null".to_string());
        let kind = match ty {
            CType::Signed(_) => 0,
            CType::Unsigned(_) => 1,
            CType::Float(_) => 2,
            CType::Boolean => 3,
            CType::Text => 4,
            CType::Nullable(of) => {
                item = self.c_descriptor(of);
                6
            }
            CType::Struct(id) => {
                let offsets = self.c_fields(*id).0;
                let types = self.program.layouts[id].clone();
                let list: Vec<String> = offsets
                    .iter()
                    .zip(&types)
                    .map(|(at, field)| format!("{{ i64, ptr }} {{ i64 {at}, ptr {} }}", self.c_descriptor(field)))
                    .collect();
                count = list.len() as u64;
                fields = self.module.global("cfields");
                let body = format!("[{count} x {{ i64, ptr }}] [{}]", list.join(", "));
                self.module.define_global(&fields, &body);
                if self.program.unions.contains(id) {
                    9
                } else {
                    7
                }
            }
            CType::Array(of, n) => {
                item = self.c_descriptor(of);
                count = u64::from(*n);
                8
            }
            _ => 5,
        };
        let size = self.c_layout(ty).0;
        let body = format!(
            "{{ i64, i64, i64, ptr, ptr }} {{ i64 {kind}, i64 {size}, i64 {count}, ptr {item}, ptr {fields} }}"
        );
        self.module.define_global(&name, &body);
        name
    }
}

impl Lowering<'_, '_> {
    /// A runtime call that gives `result`, which is `void` for none.
    fn runtime(&mut self, result: &str, name: &str, args: &[(&str, &str)]) -> String {
        let types: Vec<&str> = args.iter().map(|a| a.0).collect();
        self.emitter.module.declare(format!("declare {result} @{name}({})", types.join(", ")));
        let list = args.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ");
        if result == "void" {
            self.body.line(format!("call void @{name}({list})"));
            return "0".into();
        }
        self.body.value(format!("call {result} @{name}({list})"))
    }

    fn pointer(&mut self, value: &str) -> String {
        self.body.value(format!("inttoptr i64 {value} to ptr"))
    }

    /// `value` as C takes it, and the slot that holds it.
    fn converted(&mut self, ty: &CType, value: &str, at: &str) -> (String, String) {
        let descriptor = self.emitter.c_descriptor(ty);
        let slot = self.body.alloca();
        self.runtime("void", "ray_c_store", &[("ptr", &descriptor), ("ptr", &slot), ("i64", value), ("ptr", at)]);
        let loaded = self.body.value(format!("load {}, ptr {slot}", llvm(ty).0));
        (loaded, slot)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn foreign(
        &mut self,
        symbol: &str,
        address: bool,
        args: &[Expr],
        params: &[CParam],
        result: &CType,
        variadic: Option<u32>,
        shim: Option<&str>,
        span: Span,
    ) -> String {
        let values = self.arguments(args);
        let at = self.location(span);
        // The number C keeps as user data, and hands back to the trampoline.
        let mut registrations = Vec::new();
        let mut scoped = Vec::new();
        for p in params {
            let CSource::Value(i) = p.source else { continue };
            match &p.ty {
                CType::Callback(..) => {
                    let id = self.runtime("i64", "ray_c_retain", &[("i64", &values[i])]);
                    scoped.push(id.clone());
                    registrations.push(id);
                }
                CType::Retained(..) => registrations.push(values[i].clone()),
                _ => {}
            }
        }
        let mut callee = format!("@{symbol}");
        let mut data = registrations.into_iter();
        let mut passed: Vec<(&str, String)> = Vec::new();
        let mut types = Vec::new();
        // What to free or write back after the call, in order.
        let mut after: Vec<(CType, CSource, String)> = Vec::new();
        for (position, p) in params.iter().enumerate() {
            // What C changes, it gets the address of.
            let (kind, extension) = match p.source {
                CSource::Out(_) => ("ptr", ""),
                _ => llvm(&p.ty),
            };
            let value = match (p.source, &p.ty) {
                (CSource::Value(i), _) if address && position == 0 => {
                    callee = self.pointer(&values[i]);
                    continue;
                }
                (CSource::UserData, _) => {
                    // Callbacks and their data pair up in the order they are written.
                    let id = data.next().unwrap_or_else(|| "0".into());
                    self.pointer(&id)
                }
                (CSource::Value(_), CType::Callback(taken, given)) => self.trampoline(taken, given, span),
                (CSource::Value(_), CType::Retained(taken, given)) => self.trampoline(taken, given, span),
                (CSource::Length(i), ty) => {
                    let mut list = values[i].clone();
                    // A `mutable` argument is the address of its variable.
                    if matches!(args[i].kind, ExprKind::Ref(_)) {
                        let variable = self.pointer(&list);
                        list = self.load(&variable);
                    }
                    let length = self.runtime("i64", "ray_c_length", &[("i64", &list)]);
                    self.converted(ty, &length, &at).0
                }
                (CSource::Out(i), CType::Bytes) => {
                    let variable = self.pointer(&values[i]);
                    self.runtime("ptr", "ray_c_bytes_mutable", &[("ptr", &variable)])
                }
                (CSource::Out(i), CType::List(item)) => {
                    let variable = self.pointer(&values[i]);
                    let list = self.load(&variable);
                    let descriptor = self.emitter.c_descriptor(item);
                    let buffer =
                        self.runtime("ptr", "ray_c_array", &[("ptr", &descriptor), ("i64", &list), ("ptr", &at)]);
                    after.push((p.ty.clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Out(i), ty) => {
                    let variable = self.pointer(&values[i]);
                    let current = self.load(&variable);
                    let descriptor = self.emitter.c_descriptor(ty);
                    let buffer =
                        self.runtime("ptr", "ray_c_new", &[("ptr", &descriptor), ("i64", &current), ("ptr", &at)]);
                    after.push((ty.clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Value(i), CType::Bytes) => self.runtime("ptr", "ray_c_bytes", &[("i64", &values[i])]),
                (CSource::Value(i), CType::List(item)) => {
                    let descriptor = self.emitter.c_descriptor(item);
                    let buffer =
                        self.runtime("ptr", "ray_c_array", &[("ptr", &descriptor), ("i64", &values[i]), ("ptr", &at)]);
                    after.push((p.ty.clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Value(i), CType::ByValue(of)) => {
                    let descriptor = self.emitter.c_descriptor(of);
                    let buffer =
                        self.runtime("ptr", "ray_c_new", &[("ptr", &descriptor), ("i64", &values[i]), ("ptr", &at)]);
                    after.push(((**of).clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Value(i), CType::Struct(_)) => {
                    let descriptor = self.emitter.c_descriptor(&p.ty);
                    let buffer =
                        self.runtime("ptr", "ray_c_new", &[("ptr", &descriptor), ("i64", &values[i]), ("ptr", &at)]);
                    after.push((p.ty.clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Value(i), CType::Nullable(of)) if matches!(**of, CType::Struct(_)) => {
                    let descriptor = self.emitter.c_descriptor(of);
                    let args = [("ptr", descriptor.as_str()), ("i64", &values[i]), ("ptr", &at)];
                    let buffer = self.runtime("ptr", "ray_c_new_optional", &args);
                    after.push(((**of).clone(), p.source, buffer.clone()));
                    buffer
                }
                (CSource::Value(i), ty) => {
                    let (loaded, slot) = self.converted(ty, &values[i], &at);
                    // A text was copied for the call.
                    if matches!(ty, CType::Text) || matches!(ty, CType::Nullable(of) if **of == CType::Text) {
                        after.push((ty.clone(), p.source, slot));
                    }
                    loaded
                }
            };
            if shim.is_some() {
                // The shim takes the address of each value; a struct already is one.
                let slot = match p.ty {
                    CType::ByValue(_) => value,
                    _ => {
                        let slot = self.body.alloca();
                        self.body.line(format!("store {kind} {value}, ptr {slot}"));
                        slot
                    }
                };
                passed.push(("ptr", slot));
                continue;
            }
            types.push(kind);
            passed.push((kind, format!("{extension}{value}")));
        }
        let returned = match shim {
            Some(shim) => self.through_shim(shim, symbol, &callee, address, &passed, result, &at),
            None => {
                let (kind, extension) = llvm(result);
                // C's `...` is part of the type, both declared and called.
                if let Some(fixed) = variadic {
                    types.truncate(fixed as usize - usize::from(address));
                    types.push("...");
                }
                let types = types.join(", ");
                if !address {
                    let declaration = format!("declare {extension}{kind} @{symbol}({types})");
                    self.emitter.module.declare_foreign(symbol, declaration);
                }
                let list = passed.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ");
                let called = if variadic.is_some() { format!("{kind} ({types})") } else { kind.to_string() };
                let call = format!("call {extension}{called} {callee}({list})");
                if kind == "void" {
                    self.body.line(call);
                    None
                } else {
                    let value = self.body.value(call);
                    let slot = self.body.alloca();
                    self.body.line(format!("store {kind} {value}, ptr {slot}"));
                    Some(slot)
                }
            }
        };
        for id in scoped {
            self.runtime("void", "ray_c_release", &[("i64", &id), ("ptr", &at)]);
        }
        // Read before anything is freed: a result may point into a parameter.
        let out = match returned {
            Some(slot) => {
                let descriptor = self.emitter.c_descriptor(result);
                let value = self.runtime("i64", "ray_c_load", &[("ptr", &descriptor), ("ptr", &slot), ("ptr", &at)]);
                if matches!(result, CType::Struct(_)) {
                    self.runtime("void", "ray_c_free", &[("ptr", &descriptor), ("ptr", &slot)]);
                }
                value
            }
            None => "0".into(),
        };
        for (ty, source, buffer) in after {
            match (source, &ty) {
                (CSource::Out(i), ty) => {
                    let variable = self.pointer(&values[i]);
                    let old = self.load(&variable);
                    let new = if let CType::List(item) = ty {
                        let descriptor = self.emitter.c_descriptor(item);
                        let args = [("ptr", descriptor.as_str()), ("ptr", &buffer), ("i64", &old), ("ptr", &at)];
                        let new = self.runtime("i64", "ray_c_array_load", &args);
                        let args = [("ptr", descriptor.as_str()), ("ptr", &buffer), ("i64", &old)];
                        self.runtime("void", "ray_c_array_free", &args);
                        new
                    } else {
                        let descriptor = self.emitter.c_descriptor(ty);
                        let args = [("ptr", descriptor.as_str()), ("ptr", &buffer), ("ptr", &at)];
                        let new = self.runtime("i64", "ray_c_load", &args);
                        self.runtime("void", "ray_c_free", &[("ptr", &descriptor), ("ptr", &buffer)]);
                        new
                    };
                    self.store(&new, &variable);
                    self.release(&old, &ty.ray());
                }
                (CSource::Value(i), CType::List(item)) => {
                    let descriptor = self.emitter.c_descriptor(item);
                    let args = [("ptr", descriptor.as_str()), ("ptr", &buffer), ("i64", &values[i])];
                    self.runtime("void", "ray_c_array_free", &args);
                }
                (_, CType::Struct(_)) => {
                    let descriptor = self.emitter.c_descriptor(&ty);
                    self.runtime("void", "ray_c_free", &[("ptr", &descriptor), ("ptr", &buffer)]);
                }
                _ => {
                    let descriptor = self.emitter.c_descriptor(&ty);
                    self.runtime("void", "ray_c_drop", &[("ptr", &descriptor), ("ptr", &buffer)]);
                }
            }
        }
        self.release_values(&values, args);
        out
    }

    /// Calls through the C function `clang` builds for structs by value, and
    /// gives where it left the result.
    #[allow(clippy::too_many_arguments)]
    fn through_shim(
        &mut self,
        shim: &str,
        symbol: &str,
        callee: &str,
        address: bool,
        passed: &[(&str, String)],
        result: &CType,
        at: &str,
    ) -> Option<String> {
        if !address {
            self.emitter.module.declare_foreign(symbol, format!("declare void @{symbol}()"));
        }
        let out = match result {
            CType::Unit => None,
            CType::Struct(_) => {
                let descriptor = self.emitter.c_descriptor(result);
                let args = [("ptr", descriptor.as_str()), ("i64", "1"), ("ptr", at)];
                let address = self.runtime("i64", "ray_c_allocate", &args);
                Some(self.pointer(&address))
            }
            _ => Some(self.body.alloca()),
        };
        let mut full = vec![("ptr", callee), ("ptr", out.as_deref().unwrap_or("null"))];
        full.extend(passed.iter().map(|(t, v)| (*t, v.as_str())));
        self.runtime("void", shim, &full);
        out
    }

    /// A function with the C signature that calls the Ray function its user
    /// data names.
    fn trampoline(&mut self, params: &[CType], result: &CType, span: Span) -> String {
        let name = self.emitter.module.global("callback");
        let at = self.location(span);
        let mut header = Vec::new();
        let mut code = String::new();
        let mut args = vec!["i64 %closure".to_string()];
        let _ = writeln!(code, "  %outer = alloca ptr");
        match params.iter().position(|p| *p == CType::UserData) {
            Some(at) => {
                let _ = writeln!(code, "  %data = ptrtoint ptr %a{at} to i64");
            }
            // Per thread, so that C on another one finds no registration.
            None => {
                let _ = writeln!(code, "  %data = load i64, ptr {name}.data");
                self.emitter.module.add_function(&format!("{name}.data = internal thread_local global i64 0\n"));
            }
        }
        let _ = writeln!(code, "  %closure = call i64 @ray_c_enter(i64 %data, ptr %outer)");
        for (i, p) in params.iter().enumerate() {
            let (kind, extension) = llvm(p);
            header.push(format!("{kind} {extension}%a{i}"));
            if *p == CType::UserData {
                continue;
            }
            let descriptor = self.emitter.c_descriptor(p);
            let _ = writeln!(code, "  %s{i} = alloca i64\n  store {kind} %a{i}, ptr %s{i}");
            let _ = writeln!(code, "  %v{i} = call i64 @ray_c_load(ptr {descriptor}, ptr %s{i}, ptr {at})");
            args.push(format!("i64 %v{i}"));
        }
        let _ = writeln!(code, "  %cp = inttoptr i64 %closure to ptr\n  %fp = getelementptr i64, ptr %cp, i64 1");
        let _ = writeln!(code, "  %code = load ptr, ptr %fp\n  %r = call i64 %code({})", args.join(", "));
        let (kind, extension) = llvm(result);
        if *result == CType::Unit {
            let _ = writeln!(code, "  call void @ray_c_leave(i64 %closure, ptr %outer)\n  ret void");
        } else {
            let descriptor = self.emitter.c_descriptor(result);
            let _ = writeln!(code, "  %rs = alloca i64\n  store i64 0, ptr %rs");
            let _ = writeln!(code, "  call void @ray_c_store(ptr {descriptor}, ptr %rs, i64 %r, ptr {at})");
            let _ = writeln!(code, "  call void @ray_c_leave(i64 %closure, ptr %outer)");
            let _ = writeln!(code, "  %out = load {kind}, ptr %rs\n  ret {kind} %out");
        }
        for declaration in [
            "declare i64 @ray_c_enter(i64, ptr)",
            "declare void @ray_c_leave(i64, ptr)",
            "declare i64 @ray_c_load(ptr, ptr, ptr)",
            "declare void @ray_c_store(ptr, ptr, i64, ptr)",
        ] {
            self.emitter.module.declare(declaration.into());
        }
        let text = format!("define internal {extension}{kind} {name}({}) {{\nentry:\n{code}}}\n\n", header.join(", "));
        self.emitter.module.add_function(&text);
        name
    }

    /// The trampoline of the signature `marker` carries, as an address. One
    /// without `UserData` runs `function`, registered the first time here.
    fn callback_address(&mut self, marker: &Type, function: Option<&String>) -> String {
        let Type::Pointer(to) = marker else { return "0".into() };
        let CType::Callback(params, result) = &**to else { return "0".into() };
        let name = self.trampoline(params, result, Span::default());
        if let Some(function) = function {
            let registered = format!("{name}.data");
            let current = self.load(&registered);
            let missing = self.body.value(format!("icmp eq i64 {current}, 0"));
            let (register, done) = (self.body.label("register"), self.body.label("registered"));
            self.body.branch(&missing, &register, &done);
            self.body.start(&register);
            let id = self.runtime("i64", "ray_c_retain", &[("i64", function)]);
            self.body.line(format!("store i64 {id}, ptr {registered}"));
            self.body.jump(&done);
            self.body.start(&done);
        }
        self.body.value(format!("ptrtoint ptr {name} to i64"))
    }

    /// `pointer.read()` and the other operations on addresses.
    pub fn pointer_builtin(&mut self, e: &Expr, builtin: Builtin, args: &[Expr], values: &[String]) -> String {
        let at = self.location(e.span);
        let pointee = |ty: &Type, emitter: &Emitter| match ray_hir::repr(emitter.program, ty) {
            Type::Pointer(to) => *to,
            _ => CType::Unit,
        };
        match builtin {
            Builtin::PointerCast => values[0].clone(),
            Builtin::CCallback => self.callback_address(&args[0].ty, values.get(1)),
            Builtin::Retain => self.runtime("i64", "ray_c_retain", &[("i64", &values[0])]),
            Builtin::Release => self.runtime("void", "ray_c_release", &[("i64", &values[0]), ("ptr", &at)]),
            Builtin::PointerFree => {
                let address = self.pointer(&values[0]);
                self.runtime("void", "ray_ffi_free", &[("ptr", &address)])
            }
            Builtin::PointerAllocate => {
                let to = pointee(&e.ty, self.emitter);
                let descriptor = self.emitter.c_descriptor(&to);
                self.runtime("i64", "ray_c_allocate", &[("ptr", &descriptor), ("i64", &values[0]), ("ptr", &at)])
            }
            Builtin::PointerAt => {
                let to = pointee(&args[0].ty, self.emitter);
                let size = self.emitter.c_layout(&to).0;
                let offset = self.body.value(format!("mul i64 {}, {size}", values[1]));
                self.body.value(format!("add i64 {}, {offset}", values[0]))
            }
            _ => {
                let to = pointee(&args[0].ty, self.emitter);
                let descriptor = self.emitter.c_descriptor(&to);
                let address = self.pointer(&values[0]);
                if builtin == Builtin::PointerRead {
                    self.runtime("i64", "ray_c_load", &[("ptr", &descriptor), ("ptr", &address), ("ptr", &at)])
                } else {
                    let args = [("ptr", descriptor.as_str()), ("ptr", &address), ("i64", &values[1]), ("ptr", &at)];
                    self.runtime("void", "ray_c_store", &args)
                }
            }
        }
    }
}
