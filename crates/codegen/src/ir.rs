//! Text of an LLVM module and of the function being built.
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

#[derive(Default)]
pub struct Module {
    globals: String,
    functions: String,
    declarations: BTreeSet<String>,
    foreign: BTreeSet<String>,
    texts: HashMap<String, String>,
    cstrings: HashMap<String, String>,
    next_global: usize,
    /// The flag of each line whose coverage is counted, and their records.
    counters: HashMap<(String, u32), String>,
    records: Vec<String>,
    /// Absent in release builds.
    pub debug: Option<crate::debug::Debug>,
}

fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        if (32..127).contains(&b) && b != b'"' && b != b'\\' {
            out.push(b as char);
        } else {
            let _ = write!(out, "\\{b:02X}");
        }
    }
    out
}

impl Module {
    /// Puts the pretty-printer in the binary, where gdb looks for it.
    pub fn debug_script(&mut self) {
        if self.debug.is_none() {
            return;
        }
        // Entry kind 4: a Python script held in the section, its name first.
        let script = concat!("ray\n", include_str!("ray_debug.py"), "\0");
        let bytes: Vec<String> = std::iter::once(4).chain(script.bytes()).map(|b| b.to_string()).collect();
        self.globals.push_str("module asm \".pushsection .debug_gdb_scripts, \\22MS\\22,%progbits,1\"\n");
        for line in bytes.chunks(32) {
            let _ = writeln!(self.globals, "module asm \".byte {}\"", line.join(","));
        }
        self.globals.push_str("module asm \".popsection\"\n");
    }

    /// The byte set when `line` of `file` runs. The runtime reads the records,
    /// one after another in the section `ray_cov`, when the tests end.
    pub fn line_counter(&mut self, file: &str, line: u32) -> String {
        if let Some(found) = self.counters.get(&(file.to_string(), line)) {
            return found.clone();
        }
        let path = self.cstring(file);
        let hit = self.global("cov");
        let record = self.global("covered");
        let _ = writeln!(self.globals, "{hit} = private global i8 0");
        let _ = writeln!(
            self.globals,
            "{record} = private constant {{ ptr, i64, ptr }} {{ ptr {path}, i64 {line}, ptr {hit} }}, section \"ray_cov\", align 8"
        );
        self.records.push(record);
        self.counters.insert((file.to_string(), line), hit.clone());
        hit
    }

    pub fn global(&mut self, prefix: &str) -> String {
        self.next_global += 1;
        format!("@{prefix}.{}", self.next_global)
    }

    pub fn define_global(&mut self, name: &str, body: &str) {
        let _ = writeln!(self.globals, "{name} = private constant {body}");
    }

    /// An immortal `Text` value, as an `i64` constant.
    /// A `Decimal` literal: held in the value where the runtime would do so
    /// (decimal.c), and an immortal object otherwise, as a literal text is.
    pub fn decimal(&mut self, value: i128) -> String {
        const STEP: i128 = 1_000_000_000_000;
        if value % STEP == 0 && (-(STEP << 62)..STEP << 62).contains(&value) {
            return (((value / STEP) as i64) << 1 | 1).to_string();
        }
        let name = self.global("decimal");
        let (low, high) = (value as i64, (value >> 64) as i64);
        let body = format!("{{ i64, i64, i64 }} {{ i64 -1, i64 {low}, i64 {high} }}, align 8");
        let _ = writeln!(self.globals, "{name} = private constant {body}");
        format!("ptrtoint (ptr {name} to i64)")
    }

    pub fn text(&mut self, value: &str) -> String {
        if let Some(found) = self.texts.get(value) {
            return found.clone();
        }
        let name = self.global("text");
        let len = value.len();
        let characters = value.chars().count();
        let body = format!(
            "{{ i64, i64, i64, i64, [{} x i8] }} {{ i64 -1, i64 {len}, i64 {characters}, i64 0, [{} x i8] c\"{}\\00\" }}, align 8",
            len + 1,
            len + 1,
            escape(value.as_bytes())
        );
        // Not `constant`: the runtime moves the cursor of a literal too.
        let _ = writeln!(self.globals, "{name} = private global {body}");
        let constant = format!("ptrtoint (ptr {name} to i64)");
        self.texts.insert(value.to_string(), constant.clone());
        constant
    }

    pub fn cstring(&mut self, value: &str) -> String {
        if let Some(found) = self.cstrings.get(value) {
            return found.clone();
        }
        let name = self.global("c");
        let body = format!("[{} x i8] c\"{}\\00\"", value.len() + 1, escape(value.as_bytes()));
        self.define_global(&name, &body);
        self.cstrings.insert(value.to_string(), name.clone());
        name
    }

    pub fn declare(&mut self, declaration: String) {
        self.declarations.insert(declaration);
    }

    /// One declaration per C symbol: every call says its own types.
    pub fn declare_foreign(&mut self, symbol: &str, declaration: String) {
        if self.foreign.insert(symbol.to_string()) {
            self.declare(declaration);
        }
    }

    /// The numbers of the `@ray.N` functions named so far. A literal text may
    /// look like one, so the caller keeps only those that exist.
    pub fn references(&self) -> BTreeSet<usize> {
        let mut found = BTreeSet::new();
        for text in [&self.globals, &self.functions] {
            for (at, name) in text.match_indices("@ray.") {
                let digits = &text[at + name.len()..];
                let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
                found.extend(digits[..end].parse::<usize>().ok());
            }
        }
        found
    }

    pub fn add_function(&mut self, text: &str) {
        self.functions.push_str(text);
    }

    pub fn finish(self) -> String {
        let mut out = String::new();
        out.push_str("%RayType = type { i64, ptr, ptr, ptr, i64, ptr, ptr }\n%RayVariant = type { ptr, i64, ptr }\n%RayField = type { ptr, ptr, ptr }\n\n");
        out.push_str(&self.globals);
        if !self.records.is_empty() {
            let records: Vec<String> = self.records.iter().map(|name| format!("ptr {name}")).collect();
            let _ = writeln!(
                out,
                "@llvm.compiler.used = appending global [{} x ptr] [{}], section \"llvm.metadata\"",
                records.len(),
                records.join(", ")
            );
        }
        out.push('\n');
        for d in &self.declarations {
            out.push_str(d);
            out.push('\n');
        }
        out.push_str(RETAIN);
        out.push_str(&self.functions);
        if let Some(debug) = self.debug {
            out.push_str(&debug.finish());
        }
        out
    }
}

/// Inlined by the optimiser; releasing is done by the runtime. Counters are
/// only atomic once a thread has been started.
const RETAIN: &str = r#"
@ray_threaded = external global i8

define private void @retain(i64 %v) alwaysinline {
  %null = icmp eq i64 %v, 0
  %low = and i64 %v, 1
  ; an odd value is a Decimal held inline
  %inline = icmp ne i64 %low, 0
  %skip = or i1 %null, %inline
  br i1 %skip, label %done, label %check
check:
  %p = inttoptr i64 %v to ptr
  %rc = load atomic i64, ptr %p monotonic, align 8
  %immortal = icmp slt i64 %rc, 0
  br i1 %immortal, label %done, label %count
count:
  %flag = load i8, ptr @ray_threaded
  %threaded = icmp ne i8 %flag, 0
  br i1 %threaded, label %atomic, label %plain
atomic:
  %old = atomicrmw add ptr %p, i64 1 monotonic
  br label %done
plain:
  %next = add i64 %rc, 1
  store i64 %next, ptr %p
  br label %done
done:
  ret void
}
"#;

#[derive(Default)]
pub struct Body {
    allocas: String,
    code: String,
    next: usize,
    /// Appended to each instruction: where in the source it comes from.
    pub location: Option<String>,
    /// Whether the function registers a frame, so leaving it must say so.
    pub framed: bool,
}

/// Stands where a frame is left, until it is known whether there is one.
const LEAVE: &str = "<leave-frame>";

impl Body {
    pub fn fresh(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("%{prefix}{}", self.next)
    }

    pub fn label(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}{}", self.next)
    }

    /// A zeroed stack slot, allocated in the entry block.
    pub fn alloca(&mut self) -> String {
        let name = self.fresh("s");
        let _ = writeln!(self.allocas, "  {name} = alloca i64\n  store i64 0, ptr {name}");
        name
    }

    pub fn array(&mut self, ty: &str, len: usize) -> String {
        let name = self.fresh("a");
        let _ = writeln!(self.allocas, "  {name} = alloca [{len} x {ty}]");
        name
    }

    /// Raw stack bytes, aligned for a runtime structure such as a frame.
    pub fn stack(&mut self, bytes: usize) -> String {
        let name = self.fresh("frame");
        let _ = writeln!(self.allocas, "  {name} = alloca [{bytes} x i8], align 8");
        name
    }

    pub fn line(&mut self, text: impl AsRef<str>) {
        for line in text.as_ref().split('\n') {
            let instruction = self.located(line);
            let _ = writeln!(self.code, "  {instruction}");
        }
    }

    /// With its location, unless it is a label or part of a `switch`.
    fn located(&self, line: &str) -> String {
        let trimmed = line.trim();
        let partial = trimmed.ends_with(':') || trimmed.ends_with('[') || trimmed.starts_with("i64 ");
        match &self.location {
            Some(location) if !partial => format!("{line}{location}"),
            _ => line.to_string(),
        }
    }

    /// Lines of the entry block, ahead of the code.
    pub fn entry(&mut self, text: &str) {
        let _ = writeln!(self.allocas, "  {text}");
    }

    /// Emits `%x = <text>` and returns `%x`.
    pub fn value(&mut self, text: impl AsRef<str>) -> String {
        let name = self.fresh("v");
        let instruction = self.located(text.as_ref());
        let _ = writeln!(self.code, "  {name} = {instruction}");
        name
    }

    pub fn start(&mut self, label: &str) {
        let _ = writeln!(self.code, "{label}:");
    }

    pub fn jump(&mut self, label: &str) {
        self.line(format!("br label %{label}"));
    }

    pub fn branch(&mut self, condition: &str, yes: &str, no: &str) {
        self.line(format!("br i1 {condition}, label %{yes}, label %{no}"));
    }

    /// Branches on an `i64` that is zero or not.
    pub fn branch_nonzero(&mut self, value: &str, yes: &str, no: &str) {
        let condition = self.value(format!("icmp ne i64 {value}, 0"));
        self.branch(&condition, yes, no);
    }

    /// A terminator, followed by a block for any unreachable code after it.
    pub fn terminate(&mut self, instruction: &str) {
        self.line(instruction);
        let dead = self.label("dead");
        self.start(&dead);
    }

    pub fn leave_frame(&mut self) {
        self.line(LEAVE);
    }

    /// Where the next instruction goes, to write something there later.
    pub fn mark(&self) -> usize {
        self.code.len()
    }

    /// Runs `write` as if it had come at `mark`.
    pub fn at(&mut self, mark: usize) -> String {
        self.code.split_off(mark)
    }

    pub fn resume(&mut self, tail: &str) {
        self.code.push_str(tail);
    }

    pub fn finish(self, header: &str) -> String {
        let code = if self.framed {
            self.code.replace(LEAVE, "call void @ray_frame_leave()")
        } else {
            self.code.split_inclusive('\n').filter(|line| !line.contains(LEAVE)).collect()
        };
        format!("define {header} {{\nentry:\n{}{code}  ret i64 0\n}}\n\n", self.allocas)
    }
}
