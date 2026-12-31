//! DWARF, as LLVM metadata: which line each instruction comes from and which
//! slot holds each variable, for `gdb` and `lldb`.
use ray_hir::Type;
use std::collections::HashMap;
use std::path::Path;

/// The file, line and column a span starts at.
pub type Position<'a> = &'a (dyn Fn(ray_source::Span) -> (String, u32, u32) + Sync);

#[derive(Default)]
pub struct Debug {
    /// Every node, numbered by its place.
    nodes: Vec<String>,
    files: HashMap<String, usize>,
    types: HashMap<&'static str, usize>,
    locations: HashMap<(u32, u32, usize), usize>,
    unit: Option<usize>,
}

fn quoted(text: &str) -> String {
    text.replace('\\', "\\5C").replace('"', "\\22")
}

impl Debug {
    fn node(&mut self, text: String) -> usize {
        self.nodes.push(text);
        self.nodes.len() - 1
    }

    fn file(&mut self, path: &str) -> usize {
        if let Some(&found) = self.files.get(path) {
            return found;
        }
        let absolute = std::env::current_dir().map_or_else(|_| path.into(), |d| d.join(path));
        let name = absolute.file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
        let directory = absolute.parent().unwrap_or(Path::new(".")).to_string_lossy().into_owned();
        let found =
            self.node(format!("!DIFile(filename: \"{}\", directory: \"{}\")", quoted(&name), quoted(&directory)));
        self.files.insert(path.to_string(), found);
        found
    }

    /// The single compile unit, named after the first file seen.
    fn unit(&mut self, file: usize) -> usize {
        if let Some(found) = self.unit {
            return found;
        }
        let found = self.node(format!(
            "distinct !DICompileUnit(language: DW_LANG_C99, file: !{file}, producer: \"rayline\", isOptimized: false, emissionKind: FullDebug)"
        ));
        self.unit = Some(found);
        found
    }

    /// A function of the program; its id is the scope of its lines.
    pub fn function(&mut self, name: &str, path: &str, line: u32) -> usize {
        let file = self.file(path);
        let unit = self.unit(file);
        let types = self.node("!{null}".into());
        let signature = self.node(format!("!DISubroutineType(types: !{types})"));
        self.node(format!(
            "distinct !DISubprogram(name: \"{}\", scope: !{file}, file: !{file}, line: {line}, type: !{signature}, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !{unit})",
            quoted(name)
        ))
    }

    pub fn location(&mut self, line: u32, column: u32, scope: usize) -> usize {
        if let Some(&found) = self.locations.get(&(line, column, scope)) {
            return found;
        }
        let found = self.node(format!("!DILocation(line: {line}, column: {column}, scope: !{scope})"));
        self.locations.insert((line, column, scope), found);
        found
    }

    fn basic(&mut self, name: &'static str, encoding: &str) -> usize {
        if let Some(&found) = self.types.get(name) {
            return found;
        }
        let found = self.node(format!("!DIBasicType(name: \"{name}\", size: 64, encoding: {encoding})"));
        self.types.insert(name, found);
        found
    }

    /// A `char *` at the bytes of a text, which debuggers print as a string.
    fn text(&mut self) -> usize {
        if let Some(&found) = self.types.get("Text") {
            return found;
        }
        let byte = self.node("!DIBasicType(name: \"char\", size: 8, encoding: DW_ATE_signed_char)".into());
        let pointer =
            self.node(format!("!DIDerivedType(tag: DW_TAG_pointer_type, name: \"Text\", baseType: !{byte}, size: 64)"));
        self.types.insert("Text", pointer);
        pointer
    }

    /// A local or parameter held in an `i64` slot.
    pub fn variable(&mut self, name: &str, ty: &Type, scope: usize, path: &str, line: u32) -> usize {
        let file = self.file(path);
        let kind = match ty {
            Type::Integer => self.basic("Integer", "DW_ATE_signed"),
            Type::Float => self.basic("Float", "DW_ATE_float"),
            Type::Boolean => self.basic("Boolean", "DW_ATE_unsigned"),
            Type::Decimal => self.basic("Decimal (millionths)", "DW_ATE_signed"),
            Type::Text => self.text(),
            // A reference to something the debugger cannot take apart yet.
            _ => self.basic("value", "DW_ATE_address"),
        };
        self.node(format!(
            "!DILocalVariable(name: \"{}\", scope: !{scope}, file: !{file}, line: {line}, type: !{kind})",
            quoted(name)
        ))
    }

    pub fn finish(mut self) -> String {
        let Some(unit) = self.unit else { return String::new() };
        let dwarf = self.node("!{i32 7, !\"Dwarf Version\", i32 4}".into());
        let version = self.node("!{i32 2, !\"Debug Info Version\", i32 3}".into());
        let mut out = format!("!llvm.dbg.cu = !{{!{unit}}}\n!llvm.module.flags = !{{!{dwarf}, !{version}}}\n");
        for (id, node) in self.nodes.iter().enumerate() {
            out.push_str(&format!("!{id} = {node}\n"));
        }
        out
    }
}
