//! State of the function being lowered: owned slots, exits and runtime calls.
use crate::ir::{Body, Module};
use ray_hir::{Function, LocalId, Program, Type};
use ray_source::Span;
use std::collections::HashMap;

pub struct Emitter<'a> {
    pub program: &'a Program,
    pub module: &'a mut Module,
    pub location: &'a dyn Fn(Span) -> String,
    pub position: Option<crate::debug::Position<'a>>,
    pub descriptors: HashMap<Type, String>,
    /// Count copies at run time through `ray_retain`.
    pub cost: bool,
}

/// What to do with an error that leaves the function.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Test,
    /// A `parallel` task: the error goes into its environment.
    Task,
}

/// A stack slot that owns a reference.
#[derive(Clone)]
pub struct Slot {
    pub pointer: String,
    pub ty: Type,
}

pub struct Loop {
    pub next: String,
    pub done: String,
    /// Scopes open outside the loop body.
    pub depth: usize,
    /// Temporaries alive outside the loop.
    pub temps: usize,
}

pub struct Lowering<'e, 'a> {
    pub emitter: &'e mut Emitter<'a>,
    pub source: &'e Function,
    pub body: Body,
    pub mode: Mode,
    /// Slot of each local.
    pub locals: Vec<String>,
    /// Slots that die when their scope ends.
    pub scopes: Vec<Vec<Slot>>,
    /// Every slot that can own a reference; all are released on early exit.
    pub owned: Vec<Slot>,
    /// Partial results of the expression being evaluated.
    pub temps: Vec<(String, Type)>,
    pub loops: Vec<Loop>,
    /// The debug scope of this function.
    pub scope: Option<usize>,
    /// Whether this frame registered its owned slots for panic cleanup.
    has_frame: bool,
}

impl Emitter<'_> {
    pub fn function(&mut self, index: usize, function: &Function, mode: Mode) {
        let mut lowering = Lowering::new(self, function, mode);
        let scope = lowering.describe(&function.name);
        let mut header = Vec::new();
        for (position, &local) in function.params.iter().enumerate() {
            header.push(format!("i64 %p{position}"));
            if function.locals[local].reference {
                lowering.locals[local] = lowering.body.value(format!("inttoptr i64 %p{position} to ptr"));
                continue;
            }
            let slot = lowering.locals[local].clone();
            lowering.body.line(format!("store i64 %p{position}, ptr {slot}"));
        }
        if mode == Mode::Normal && function.fails.is_some() {
            header.push("ptr %error".into());
        }
        lowering.enter_frame();
        lowering.block(&function.body);
        lowering.release_all();
        lowering.leave_frame();
        let attached = scope.map_or_else(String::new, |s| format!(" !dbg !{s}"));
        let text = lowering.body.finish(&format!("internal i64 @ray.{index}({}){attached}", header.join(", ")));
        self.module.add_function(&text);
    }

    pub fn main(&mut self) {
        let mut code = String::from("  call void @ray_init(i32 %argc, ptr %argv)\n");
        self.module.declare("declare void @ray_init(i32, ptr)".into());
        if self.cost {
            code.push_str("  call void @ray_cost_enable()\n");
            self.module.declare("declare void @ray_cost_enable()".into());
        }
        if let Some(main) = self.program.main {
            match self.program.functions[main].fails.clone() {
                Some(fails) => {
                    let descriptor = self.descriptor(&fails);
                    self.module.declare("declare void @ray_unhandled(i64, ptr)".into());
                    code.push_str(&format!(
                        "  %error = alloca i64\n  store i64 0, ptr %error\n  %r = call i64 @ray.{main}(ptr %error)\n  %e = load i64, ptr %error\n  %failed = icmp ne i64 %e, 0\n  br i1 %failed, label %bad, label %good\nbad:\n  call void @ray_unhandled(i64 %e, ptr {descriptor})\n  unreachable\ngood:\n"
                    ));
                }
                None => code.push_str(&format!("  %r = call i64 @ray.{main}()\n")),
            }
        }
        self.module.add_function(&format!("define i32 @main(i32 %argc, ptr %argv) {{\n{code}  ret i32 0\n}}\n"));
    }

    pub fn test_main(&mut self) {
        let mut code = String::from("  call void @ray_init(i32 %argc, ptr %argv)\n");
        if self.cost {
            code.push_str("  call void @ray_cost_enable()\n");
            self.module.declare("declare void @ray_cost_enable()".into());
        }
        for d in [
            "declare void @ray_init(i32, ptr)",
            "declare void @ray_test_run(ptr, ptr)",
            "declare i32 @ray_test_summary()",
        ] {
            self.module.declare(d.into());
        }
        for test in &self.program.tests {
            let name = self.module.cstring(&test.name);
            let function = test.function;
            code.push_str(&format!("  call void @ray_test_run(ptr {name}, ptr @ray.{function})\n"));
        }
        code.push_str("  %status = call i32 @ray_test_summary()\n  ret i32 %status\n");
        self.module.add_function(&format!("define i32 @main(i32 %argc, ptr %argv) {{\n{code}}}\n"));
    }
}

impl<'e, 'a> Lowering<'e, 'a> {
    pub fn new(emitter: &'e mut Emitter<'a>, source: &'e Function, mode: Mode) -> Self {
        let mut body = Body::default();
        let mut locals = Vec::new();
        let mut owned = Vec::new();
        for local in &source.locals {
            // The caller's variable: its address arrives with the call. A
            // task has a copy of its own.
            if local.reference && mode != Mode::Task {
                locals.push(String::new());
                continue;
            }
            let pointer = body.alloca();
            if emitter.heap(&local.ty) {
                owned.push(Slot { pointer: pointer.clone(), ty: local.ty.clone() });
            }
            locals.push(pointer);
        }
        Lowering {
            emitter,
            source,
            body,
            mode,
            locals,
            scopes: Vec::new(),
            owned,
            temps: Vec::new(),
            loops: Vec::new(),
            scope: None,
            has_frame: false,
        }
    }

    /// Registers the owned slots of this function so a panic releases them.
    pub fn enter_frame(&mut self) {
        let mut entries = Vec::new();
        for (id, local) in self.source.locals.iter().enumerate() {
            if self.locals[id].is_empty() || !self.emitter.heap(&local.ty) {
                continue;
            }
            let descriptor = self.emitter.descriptor(&local.ty);
            entries.push((self.locals[id].clone(), descriptor));
        }
        if entries.is_empty() {
            return;
        }
        let slots: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
        let types: Vec<String> = entries.iter().map(|e| e.1.clone()).collect();
        let slot_array = self.array("ptr", &slots);
        let type_array = self.array("ptr", &types);
        let frame = self.body.stack(32);
        self.emitter.module.declare("declare void @ray_frame_enter(ptr, i64, ptr, ptr)".into());
        self.call_void(
            "ray_frame_enter",
            &[("ptr", &frame), ("i64", &entries.len().to_string()), ("ptr", &slot_array), ("ptr", &type_array)],
        );
        self.has_frame = true;
    }

    pub fn leave_frame(&mut self) {
        if self.has_frame {
            self.call_void("ray_frame_leave", &[]);
        }
    }

    /// Gives the function its debug scope and names its variables.
    pub fn describe(&mut self, name: &str) -> Option<usize> {
        let position = self.emitter.position?;
        let span = self.source.span;
        let (path, line, _) = position(span);
        let debug = self.emitter.module.debug.as_mut()?;
        let scope = debug.function(name, &path, line);
        self.scope = Some(scope);
        let at = debug.location(line, 1, scope);
        self.body.location = Some(format!(", !dbg !{at}"));
        for (id, local) in self.source.locals.iter().enumerate() {
            if self.locals[id].is_empty() {
                continue;
            }
            let ty = self.emitter.repr(&local.ty);
            let Some(debug) = self.emitter.module.debug.as_mut() else { break };
            let variable = debug.variable(&local.name, &ty, scope, &path, line);
            // A text is shown from its bytes, past the count and the length.
            let expression =
                if ty == Type::Text { "DW_OP_deref, DW_OP_plus_uconst, 32, DW_OP_stack_value" } else { "" };
            self.emitter.module.declare("declare void @llvm.dbg.declare(metadata, metadata, metadata)".into());
            self.body.entry(&format!(
                "call void @llvm.dbg.declare(metadata ptr {}, metadata !{variable}, metadata !DIExpression({expression})), !dbg !{at}",
                self.locals[id]
            ));
        }
        Some(scope)
    }

    /// The instructions that follow come from `span`.
    pub fn at(&mut self, span: Span) {
        let (Some(position), Some(scope)) = (self.emitter.position, self.scope) else { return };
        // Nodes built by the compiler have no place of their own.
        if span == Span::default() {
            return;
        }
        let (_, line, column) = position(span);
        if let Some(debug) = self.emitter.module.debug.as_mut() {
            let at = debug.location(line, column, scope);
            self.body.location = Some(format!(", !dbg !{at}"));
        }
    }

    /// Calls a runtime function returning `i64`; arguments carry their LLVM type.
    pub fn call(&mut self, name: &str, args: &[(&str, &str)]) -> String {
        self.declare(name, "i64", args);
        let list = args.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ");
        self.body.value(format!("call i64 @{name}({list})"))
    }

    pub fn call_void(&mut self, name: &str, args: &[(&str, &str)]) {
        self.declare(name, "void", args);
        let list = args.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ");
        self.body.line(format!("call void @{name}({list})"));
    }

    fn declare(&mut self, name: &str, ret: &str, args: &[(&str, &str)]) {
        let types = args.iter().map(|a| a.0).collect::<Vec<_>>().join(", ");
        self.emitter.module.declare(format!("declare {ret} @{name}({types})"));
    }

    pub fn location(&mut self, span: Span) -> String {
        let text = (self.emitter.location)(span);
        self.emitter.module.cstring(&text)
    }

    pub fn retain(&mut self, value: &str, ty: &Type) {
        if self.emitter.heap(ty) {
            if self.emitter.cost {
                self.call_void("ray_retain", &[("i64", value)]);
            } else {
                self.body.line(format!("call void @retain(i64 {value})"));
            }
        }
    }

    pub fn release(&mut self, value: &str, ty: &Type) {
        if self.emitter.heap(ty) {
            let descriptor = self.emitter.descriptor(ty);
            self.call_void("ray_release", &[("i64", value), ("ptr", &descriptor)]);
        }
    }

    pub fn load(&mut self, pointer: &str) -> String {
        self.body.value(format!("load i64, ptr {pointer}"))
    }

    pub fn store(&mut self, value: &str, pointer: &str) {
        self.body.line(format!("store i64 {value}, ptr {pointer}"));
    }

    /// Releases what a slot owns and empties it.
    pub fn clear(&mut self, slot: &Slot) {
        if self.emitter.heap(&slot.ty) {
            let value = self.load(&slot.pointer);
            self.release(&value, &slot.ty);
            self.store("0", &slot.pointer);
        }
    }

    pub fn local_slot(&self, id: LocalId) -> Slot {
        Slot { pointer: self.locals[id].clone(), ty: self.source.locals[id].ty.clone() }
    }

    /// An extra owned slot, tracked by the innermost scope.
    pub fn hidden(&mut self, ty: &Type) -> Slot {
        let slot = Slot { pointer: self.body.alloca(), ty: ty.clone() };
        if self.emitter.heap(ty) {
            self.owned.push(slot.clone());
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(slot.clone());
        }
        slot
    }

    pub fn release_all(&mut self) {
        for slot in self.owned.clone() {
            self.clear(&slot);
        }
    }

    /// Leaves the function now with `result` already owned by the caller.
    pub fn exit(&mut self, result: &str) {
        for (value, ty) in self.temps.clone() {
            self.release(&value, &ty);
        }
        self.release_all();
        self.leave_frame();
        self.body.terminate(&format!("ret i64 {result}"));
    }

    /// Sends an error to the caller, the test report or the task.
    pub fn propagate(&mut self, error: &str, ty: &Type, span: Span) {
        let result = match self.mode {
            Mode::Normal => {
                self.body.line(format!("store i64 {error}, ptr %error"));
                "0"
            }
            Mode::Test => {
                let descriptor = self.emitter.descriptor(ty);
                let at = self.location(span);
                self.call_void("ray_test_error", &[("i64", error), ("ptr", &descriptor), ("ptr", &at)]);
                "0"
            }
            Mode::Task => {
                let slot = self.body.value("getelementptr i64, ptr %env, i64 1");
                self.store(error, &slot);
                "1"
            }
        };
        self.exit(result);
    }

    pub fn panic_unless(&mut self, condition: &str, message: &str, span: Span) {
        let ok = self.body.label("ok");
        let bad = self.body.label("panic");
        self.body.branch(condition, &ok, &bad);
        self.body.start(&bad);
        let message = self.emitter.module.cstring(message);
        let at = self.location(span);
        self.call_void("ray_panic", &[("ptr", &message), ("ptr", &at)]);
        self.body.line("unreachable");
        self.body.start(&ok);
    }
}
