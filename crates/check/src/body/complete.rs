//! What can be written where the editor put the cursor.
use super::context::FnContext;
use crate::env::ModuleRef;
use crate::index::{Item, SymbolKind};
use crate::types::repr;
use crate::OWN_PREFIX;
use rose_hir::{Type, TypeKind};

fn item(label: impl Into<String>, kind: SymbolKind, detail: impl Into<String>) -> Item {
    Item { label: label.into(), kind, detail: detail.into(), documentation: None, insert: None, import: None }
}

/// `name($1)` when something must be written inside, `name()` otherwise.
fn call(mut item: Item, parameters: &[(String, Type)]) -> Item {
    let name = item.label.clone();
    item.insert = Some(if parameters.is_empty() { format!("{name}()") } else { format!("{name}($1)$0") });
    item
}

/// Methods of the built-in types that the compiler implements itself.
const METHODS: &[(&str, &[&str])] = &[
    (
        "Text",
        &[
            "length",
            "contains(part)",
            "indexOf(part)",
            "startsWith(prefix)",
            "endsWith(suffix)",
            "split(separator)",
            "trim()",
            "repeat(times)",
            "toUpperCase()",
            "toLowerCase()",
            "replace(from, to)",
            "slice(from, to)",
            "toInteger()",
            "toDecimal()",
            "toFloat()",
            "json<Type>()",
        ],
    ),
    ("List", &["length", "push(item)", "pop()", "get(index)", "contains(item)", "join(separator)", "sort()"]),
    ("Map", &["length", "get(key)", "has(key)", "keys()", "values()", "remove(key)"]),
    ("Set", &["length", "add(item)", "has(item)", "remove(item)", "items()"]),
    ("Integer", &["toString()", "toDecimal()", "toFloat()"]),
    ("Decimal", &["toString()", "toInteger()", "toFloat()"]),
    ("Float", &["toString()", "toInteger()"]),
    ("Boolean", &["toString()"]),
];

impl FnContext<'_, '_> {
    /// Names visible on their own.
    pub fn offer_names(&mut self) {
        for (name, ty) in self.visible_locals() {
            let detail = self.env.type_name(&ty);
            self.env.offer(item(name, SymbolKind::Local, detail));
        }
        let scope = &self.env.scopes[self.module];
        let functions: Vec<(String, usize)> = scope.functions.iter().map(|(n, s)| (n.clone(), s.item)).collect();
        let constants: Vec<String> = scope.constants.keys().cloned().collect();
        let types: Vec<(String, usize)> = scope.types.iter().map(|(n, s)| (n.clone(), s.item)).collect();
        let variants: Vec<(String, usize)> = scope.variants.iter().map(|(n, s)| (n.clone(), s.item.0)).collect();
        for (name, id) in functions {
            self.offer_function(&name, id, None);
        }
        for name in constants {
            let id = self.env.scopes[self.module].constants[&name].item;
            let mut offered = item(name, SymbolKind::Constant, "constant");
            offered.documentation = self.env.constant_documentation(id);
            self.env.offer(offered);
        }
        for (name, ty) in types {
            // Records and `type Id = Text` are built by their name.
            if matches!(self.env.program.types[ty].kind, TypeKind::Record(_) | TypeKind::Newtype(_)) {
                let mut offered = item(name.clone(), SymbolKind::Type, "type");
                offered.insert = Some(format!("{name}($1)$0"));
                offered.documentation = self.env.documentation(self.env.type_symbol(ty));
                self.env.offer(offered);
            }
        }
        for (name, ty) in variants {
            let detail = self.env.type_name(&Type::Named(ty));
            let symbol = self.env.member_symbol(ty, &name, SymbolKind::Variant);
            let mut offered = item(name, SymbolKind::Variant, detail);
            offered.documentation = self.env.documentation(symbol);
            self.env.offer(offered);
        }
        let imports: Vec<String> = self.env.imports[self.module].keys().cloned().collect();
        for name in imports {
            self.env.offer(item(name, SymbolKind::Module, "module"));
        }
        for library in self.env.library_names() {
            if !self.env.imports[self.module].contains_key(library) {
                let mut offered = item(library, SymbolKind::Module, "library");
                offered.import = Some(library.to_string());
                self.env.offer(offered);
            }
        }
        self.offer_importable(&[SymbolKind::Function, SymbolKind::Type, SymbolKind::Constant, SymbolKind::Variant]);
        let mut print = item("print", SymbolKind::Function, "print(value)  uses console");
        print.insert = Some("print($1)$0".into());
        self.env.offer(print);
        let mut range = item("range", SymbolKind::Function, "range(start, end): List<Integer>");
        range.insert = Some("range($1, $2)$0".into());
        self.env.offer(range);
    }

    /// The modules that can be imported from here, with the path to write:
    /// other files of this package, the libraries and the dependencies.
    fn importable(&self) -> Vec<(usize, String)> {
        let input = self.env.input;
        let package = input.modules[self.module].package;
        let dependencies = &input.packages[package].dependencies;
        input
            .modules
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.module && Some(*index) != input.prelude)
            .filter_map(|(index, module)| {
                let path = module.path.join(".");
                if module.package == package {
                    return Some((index, format!("{OWN_PREFIX}.{path}")));
                }
                if Some(module.package) == input.library_package {
                    return Some((index, path));
                }
                let (name, _) = dependencies.iter().find(|d| d.1 == module.package)?;
                let written = if path == "index" { name.clone() } else { format!("{name}.{path}") };
                Some((index, written))
            })
            .collect()
    }

    /// Public names of other modules, each with the import that brings it.
    fn offer_importable(&mut self, wanted: &[SymbolKind]) {
        for (module, path) in self.importable() {
            let scope = &self.env.scopes[module];
            let mut found: Vec<(String, SymbolKind, usize)> = Vec::new();
            let public = scope.functions.iter().filter(|s| s.1.public);
            found.extend(public.map(|s| (s.0.clone(), SymbolKind::Function, s.1.item)));
            found.extend(scope.types.iter().filter(|s| s.1.public).map(|s| (s.0.clone(), SymbolKind::Type, s.1.item)));
            let public = scope.constants.iter().filter(|s| s.1.public);
            found.extend(public.map(|s| (s.0.clone(), SymbolKind::Constant, s.1.item)));
            let public = scope.variants.iter().filter(|s| s.1.public);
            found.extend(public.map(|s| (s.0.clone(), SymbolKind::Variant, s.1.item.0)));
            found.sort_by(|a, b| a.0.cmp(&b.0));
            for (name, kind, id) in found {
                if !wanted.contains(&kind) {
                    continue;
                }
                let mut offered = item(name.clone(), kind, "");
                if kind == SymbolKind::Function {
                    offered.detail = crate::record::signature(self.env, id, &name);
                    offered = call(offered, &self.env.signatures[id].params);
                    offered.documentation = self.env.function_documentation(id);
                }
                offered.import = Some(format!("{path} {{ {name} }}"));
                self.env.offer(offered);
            }
        }
    }

    fn offer_function(&mut self, name: &str, id: usize, import: Option<&str>) {
        let signature = self.env.signatures[id].clone();
        let mut offered =
            call(item(name, SymbolKind::Function, crate::record::signature(self.env, id, name)), &signature.params);
        offered.import = import.map(str::to_string);
        offered.documentation = self.env.function_documentation(id);
        self.env.offer(offered);
    }

    /// The public names of a module, after its prefix and a dot.
    pub fn offer_exports(&mut self, module: usize, import: Option<&str>) {
        let scope = &self.env.scopes[module];
        let functions: Vec<(String, usize)> =
            scope.functions.iter().filter(|(_, s)| s.public).map(|(n, s)| (n.clone(), s.item)).collect();
        let types: Vec<(String, usize)> =
            scope.types.iter().filter(|(_, s)| s.public).map(|(n, s)| (n.clone(), s.item)).collect();
        let constants: Vec<(String, usize)> =
            scope.constants.iter().filter(|(_, s)| s.public).map(|(n, s)| (n.clone(), s.item)).collect();
        let variants: Vec<(String, usize)> =
            scope.variants.iter().filter(|(_, s)| s.public).map(|(n, s)| (n.clone(), s.item.0)).collect();
        for (name, id) in functions {
            self.offer_function(&name, id, import);
        }
        let mut others = Vec::new();
        for (name, id) in types {
            others.push((SymbolKind::Type, self.env.documentation(self.env.type_symbol(id)), name));
        }
        for (name, id) in constants {
            others.push((SymbolKind::Constant, self.env.constant_documentation(id), name));
        }
        for (name, ty) in variants {
            let symbol = self.env.member_symbol(ty, &name, SymbolKind::Variant);
            others.push((SymbolKind::Variant, self.env.documentation(symbol), name));
        }
        for (kind, documentation, name) in others {
            let mut offered = item(name, kind, "");
            offered.documentation = documentation;
            offered.import = import.map(str::to_string);
            self.env.offer(offered);
        }
    }

    /// Fields and methods, after a value and a dot.
    pub fn offer_members(&mut self, ty: &Type) {
        if let Type::Named(id) = ty {
            let declared = self.env.instance_of.get(id).map_or(*id, |i| i.0);
            if let TypeKind::Record(fields) = self.env.program.types[*id].kind.clone() {
                for field in fields {
                    let detail = self.env.type_name(&field.ty);
                    let symbol = self.env.member_symbol(*id, &field.name, SymbolKind::Field);
                    let mut offered = item(field.name, SymbolKind::Field, detail);
                    offered.documentation = self.env.documentation(symbol);
                    self.env.offer(offered);
                }
                let mut with = item("with".to_string(), SymbolKind::Method, "a copy where the named fields change");
                with.insert = Some("with($1)$0".to_string());
                self.env.offer(with);
            }
            if let Some(&module) = self.env.type_module.get(&declared) {
                self.offer_methods(module, declared, module == self.module);
            }
        }
        let base = repr(self.env, ty);
        let (kind, library) = match &base {
            Type::Text => ("Text", self.library("text")),
            Type::Bytes => ("", self.library("bytes")),
            Type::List(_) => ("List", self.env.input.prelude),
            Type::Map(_, value) if **value == Type::Never => ("Set", None),
            Type::Map(..) => ("Map", None),
            Type::Integer => ("Integer", self.library("math")),
            Type::Decimal => ("Decimal", self.library("math")),
            Type::Float => ("Float", self.library("math")),
            Type::Boolean => ("Boolean", None),
            _ => ("", None),
        };
        for (name, methods) in METHODS {
            if *name != kind {
                continue;
            }
            for method in *methods {
                let label = method.split(['(', '<']).next().unwrap_or(method);
                let mut offered = item(label, SymbolKind::Method, *method);
                if method.contains('(') {
                    offered.insert =
                        Some(if method.ends_with("()") { format!("{label}()") } else { format!("{label}($1)$0") });
                }
                self.env.offer(offered);
            }
        }
        if let Some(module) = library {
            let functions: Vec<(String, usize)> = self.env.scopes[module]
                .functions
                .iter()
                .filter(|(_, s)| s.public)
                .map(|(n, s)| (n.clone(), s.item))
                .collect();
            for (name, id) in functions {
                let signature = self.env.signatures[id].clone();
                // Only those whose first parameter fits this receiver.
                let number = matches!(base, Type::Integer | Type::Decimal | Type::Float);
                let fits = number && self.takes_first(id, &base)
                    || signature.params.first().is_some_and(|(_, t)| {
                        matches!(
                            (t, &base),
                            (Type::Text, Type::Text) | (Type::Bytes, Type::Bytes) | (Type::List(_), Type::List(_))
                        )
                    });
                if fits {
                    let mut offered = item(&name, SymbolKind::Method, crate::record::signature(self.env, id, &name));
                    offered = call(offered, &signature.params[1..]);
                    offered.documentation = self.env.function_documentation(id);
                    self.env.offer(offered);
                }
            }
        }
    }

    fn offer_methods(&mut self, module: usize, declared: usize, own: bool) {
        let functions: Vec<(String, usize)> = self.env.scopes[module]
            .functions
            .iter()
            .filter(|(_, s)| s.public || own)
            .map(|(n, s)| (n.clone(), s.item))
            .collect();
        for (name, held) in functions {
            let id = self.env.overload_for(held, declared).unwrap_or(held);
            let signature = self.env.signatures[id].clone();
            let fits = matches!(signature.params.first(), Some((_, Type::Named(first)))
                if self.env.instance_of.get(first).map_or(*first, |i| i.0) == declared);
            if fits {
                let offered = item(&name, SymbolKind::Method, crate::record::signature(self.env, id, &name));
                let mut offered = call(offered, &signature.params[1..]);
                offered.documentation = self.env.function_documentation(id);
                self.env.offer(offered);
            }
        }
    }

    /// Types, where a type is expected.
    pub fn offer_types(&mut self, module: usize, prefix: Option<&str>) {
        if let Some(&(ModuleRef::User(target), _)) = prefix.and_then(|p| self.env.imports[module].get(p)) {
            for (name, symbol) in &self.env.scopes[target].types.clone() {
                if symbol.public {
                    self.env.offer(item(name.clone(), SymbolKind::Type, "type"));
                }
            }
            return;
        }
        let modules: Vec<String> = self.env.imports[module].keys().cloned().collect();
        for name in modules {
            self.env.offer(item(name, SymbolKind::Module, "module"));
        }
        for name in ["Text", "Integer", "Decimal", "Float", "Boolean", "Bytes", "List", "Map", "Set"] {
            self.env.offer(item(name, SymbolKind::Type, "built-in"));
        }
        let names: Vec<String> = self.env.scopes[module].types.keys().cloned().collect();
        for name in names {
            self.env.offer(item(name, SymbolKind::Type, "type"));
        }
        let imports: Vec<(String, ModuleRef)> =
            self.env.imports[module].iter().map(|(n, (m, _))| (n.clone(), *m)).collect();
        for (prefix, ModuleRef::User(target)) in imports {
            let public: Vec<String> =
                self.env.scopes[target].types.iter().filter(|(_, s)| s.public).map(|(n, _)| n.clone()).collect();
            for name in public {
                self.env.offer(item(format!("{prefix}.{name}"), SymbolKind::Type, "type"));
            }
        }
        self.offer_importable(&[SymbolKind::Type]);
    }

    /// The arms a `match` on `union` can still have.
    pub fn offer_arms(&mut self, union: usize) {
        let TypeKind::Union(variants) = self.env.program.types[union].kind.clone() else { return };
        for variant in &variants {
            let names: Vec<&str> = variant.fields.iter().map(|f| f.name.as_str()).collect();
            let pattern =
                if names.is_empty() { variant.name.clone() } else { format!("{}({})", variant.name, names.join(", ")) };
            let mut offered = item(&variant.name, SymbolKind::Variant, format!("{pattern} => ..."));
            offered.insert = Some(format!("{pattern} => $0"));
            self.env.offer(offered);
        }
    }

    pub fn offer_optional_arms(&mut self, inner: &Type) {
        let ty = self.env.type_name(inner);
        let mut found = item("value", SymbolKind::Variant, format!("value: {ty} => ..."));
        found.insert = Some(format!("${{1:value}}: {ty} => $0"));
        self.env.offer(found);
        let mut none = item("none", SymbolKind::Variant, "none => ...");
        none.insert = Some("none => $0".into());
        self.env.offer(none);
    }
}
