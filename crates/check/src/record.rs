//! Feeds the index while checking. Everything here does nothing without one.
use crate::env::{Env, ModuleRef};
use crate::index::{Call, Index, Item, Symbol, SymbolKind};
use ray_hir::{Type, TypeKind};
use ray_source::Span;
use ray_syntax::ast::{self, ItemKind};

impl Env<'_> {
    /// The index, while checking code written by hand (instances would only
    /// repeat their template).
    pub fn indexing(&mut self) -> Option<&mut Index> {
        if self.in_instance {
            return None;
        }
        self.index.as_mut()
    }

    pub fn record(&mut self, span: Span, symbol: Option<usize>) {
        if let (Some(symbol), Some(index)) = (symbol, self.indexing()) {
            index.record(span, symbol);
        }
    }

    pub fn declare_symbol(
        &mut self,
        name: &str,
        kind: SymbolKind,
        definition: Option<Span>,
        detail: String,
    ) -> Option<usize> {
        let index = self.indexing()?;
        Some(index.declare(Symbol {
            name: name.to_string(),
            kind,
            definition,
            detail,
            documentation: None,
            type_definition: None,
        }))
    }

    /// Where the named type behind `ty` is declared.
    pub fn type_definition(&self, ty: &Type) -> Option<Span> {
        match ty {
            Type::Named(id) => {
                let id = self.instance_of.get(id).map_or(*id, |i| i.0);
                self.type_spans.get(&id).copied()
            }
            Type::List(t) | Type::Optional(t) => self.type_definition(t),
            Type::Map(_, v) => self.type_definition(v),
            _ => None,
        }
    }

    /// The symbol of a user type, field or variant.
    pub fn type_symbol(&self, id: usize) -> Option<usize> {
        let id = self.instance_of.get(&id).map_or(id, |i| i.0);
        self.index.as_ref()?.find(*self.type_spans.get(&id)?, SymbolKind::Type)
    }

    pub fn member_symbol(&self, ty: usize, name: &str, kind: SymbolKind) -> Option<usize> {
        let id = self.instance_of.get(&ty).map_or(ty, |i| i.0);
        let index = self.index.as_ref()?;
        let span = self.member_spans.get(&(id, name.to_string()))?;
        index.find(*span, kind)
    }

    pub fn set_type_definition(&mut self, symbol: Option<usize>, definition: Option<Span>) {
        if let (Some(id), Some(index)) = (symbol, self.indexing()) {
            index.symbols[id].type_definition = definition;
        }
    }

    /// The documentation of a symbol, for the list of completions.
    pub fn documentation(&self, symbol: Option<usize>) -> Option<String> {
        self.index.as_ref()?.symbols[symbol?].documentation.clone()
    }

    pub fn function_documentation(&self, id: usize) -> Option<String> {
        if let Some(with_parameters) = self.function_documentation.get(&id) {
            return Some(with_parameters.clone());
        }
        self.documentation(self.function_symbols.get(&id).copied())
    }

    pub fn constant_documentation(&self, id: usize) -> Option<String> {
        let at = self.constants[id].name_span;
        self.documentation(self.index.as_ref()?.find(at, SymbolKind::Constant))
    }

    /// Something the language itself gives, which only has an explanation.
    pub fn record_builtin_at(&mut self, at: Span, kind: SymbolKind, detail: &str, documentation: Option<&str>) {
        let symbol = self.declare_symbol(detail, kind, None, detail.to_string());
        if let (Some(id), Some(index)) = (symbol, self.indexing()) {
            index.symbols[id].documentation = documentation.map(str::to_string);
        }
        self.record(at, symbol);
    }

    /// A type the language gives, such as `Integer` or `Pointer`.
    pub fn record_type_name(&mut self, at: Span, name: &str) {
        let symbol = self.declare_symbol(name, SymbolKind::Type, None, format!("type {name}"));
        self.record(at, symbol);
    }

    /// The `shapes` of `shapes.Point`, written at the start of `at`.
    pub fn record_prefix(&mut self, module: usize, prefix: &str, at: Span) {
        let Some(&(ModuleRef::User(target), _)) = self.imports[module].get(prefix) else { return };
        let top = Span { file: self.input.modules[target].file, start: 0, end: 0 };
        let symbol = self.index.as_ref().and_then(|i| i.find(top, SymbolKind::Module));
        self.record(Span { end: at.start + prefix.len() as u32, ..at }, symbol);
    }

    pub fn record_call(&mut self, call: Call) {
        if let Some(index) = self.indexing() {
            index.calls.push(call);
        }
    }

    pub fn offer(&mut self, item: Item) {
        if let Some(index) = self.indexing() {
            let known = |i: &Item| i.label == item.label && (i.import.is_none() || i.import == item.import);
            if !index.completions.iter().any(known) {
                index.completions.push(item);
            }
        }
    }
}

/// Declares everything written at the top of the modules, once their types
/// and signatures are known.
pub fn globals(env: &mut Env) {
    if env.index.is_none() {
        return;
    }
    let input = env.input;
    let mut function = 0;
    for (module, m) in input.modules.iter().enumerate() {
        for item in &m.ast.items {
            let documentation = item.doc.clone();
            match &item.kind {
                ItemKind::Type(decl) => type_symbols(env, module, decl, documentation),
                ItemKind::Function(f) => {
                    function_symbol(env, function, f, documentation);
                    function += 1;
                }
                ItemKind::Constant { name, name_span, .. } => {
                    let detail = format!("constant {name}");
                    let symbol = env.declare_symbol(name, SymbolKind::Constant, Some(*name_span), detail);
                    document(env, symbol, documentation);
                }
                ItemKind::Test(_) => {}
            }
        }
    }
    imported_names(env);
}

fn document(env: &mut Env, symbol: Option<usize>, documentation: Option<String>) {
    if let (Some(id), Some(index)) = (symbol, env.indexing()) {
        index.symbols[id].documentation = documentation;
    }
}

fn type_symbols(env: &mut Env, module: usize, decl: &ast::TypeDecl, documentation: Option<String>) {
    let Some(ty) = env.scopes[module].types.get(&decl.name).map(|s| s.item) else { return };
    let detail = match &decl.def {
        ast::TypeDef::Alias(_) => match &env.program.types[ty].kind {
            TypeKind::Newtype(inner) => format!("type {} = {}", decl.name, env.type_name(inner)),
            _ => format!("type {}", decl.name),
        },
        ast::TypeDef::Native => format!("native type {}", decl.name),
        ast::TypeDef::Record(_) | ast::TypeDef::Union(_) => describe(env, ty),
        ast::TypeDef::Interface(_) => format!("interface {}", decl.name),
    };
    let symbol = env.declare_symbol(&decl.name, SymbolKind::Type, Some(decl.name_span), detail.clone());
    if let (Some(id), Some(index)) = (symbol, env.indexing()) {
        index.symbols[id].detail = detail;
    }
    document(env, symbol, documentation);
    let kind = env.program.types[ty].kind.clone();
    match (&decl.def, kind) {
        (ast::TypeDef::Record(written), TypeKind::Record(fields)) => {
            for (w, field) in written.iter().zip(fields) {
                let detail = format!("{}.{}: {}", decl.name, field.name, env.type_name(&field.ty));
                let symbol = env.declare_symbol(&field.name, SymbolKind::Field, Some(w.span), detail);
                env.set_type_definition(symbol, env.type_definition(&field.ty));
                document(env, symbol, w.doc.clone());
            }
        }
        (ast::TypeDef::Union(written), TypeKind::Union(variants)) => {
            for (w, variant) in written.iter().zip(variants) {
                let fields: Vec<String> =
                    variant.fields.iter().map(|f| format!("{}: {}", f.name, env.type_name(&f.ty))).collect();
                let fields = if fields.is_empty() { String::new() } else { format!("({})", fields.join(", ")) };
                let detail = format!("{}{fields}: {}", variant.name, decl.name);
                let symbol = env.declare_symbol(&variant.name, SymbolKind::Variant, Some(w.span), detail);
                env.set_type_definition(symbol, Some(decl.name_span));
                document(env, symbol, w.doc.clone());
                for (written, field) in w.fields.iter().zip(&variant.fields) {
                    let detail = format!("{}.{}: {}", variant.name, field.name, env.type_name(&field.ty));
                    let symbol = env.declare_symbol(&field.name, SymbolKind::Field, Some(written.span), detail);
                    env.set_type_definition(symbol, env.type_definition(&field.ty));
                    document(env, symbol, written.doc.clone());
                }
            }
        }
        _ => {}
    }
}

/// The declaration of a record or union, rebuilt from its checked types.
fn describe(env: &Env, ty: usize) -> String {
    let def = &env.program.types[ty];
    let fields = |list: &[ray_hir::Field]| {
        list.iter().map(|f| format!("{}: {}", f.name, env.type_name(&f.ty))).collect::<Vec<_>>().join(", ")
    };
    match &def.kind {
        TypeKind::Record(list) => format!("type {} {{ {} }}", def.name, fields(list)),
        TypeKind::Union(variants) => {
            let variants: Vec<String> = variants
                .iter()
                .map(
                    |v| if v.fields.is_empty() { v.name.clone() } else { format!("{}({})", v.name, fields(&v.fields)) },
                )
                .collect();
            format!("type {} = {}", def.name, variants.join(" | "))
        }
        _ => format!("type {}", def.name),
    }
}

fn function_symbol(env: &mut Env, id: usize, f: &ast::Function, documentation: Option<String>) {
    let detail = signature(env, id, &f.name);
    let symbol = env.declare_symbol(&f.name, SymbolKind::Function, Some(f.name_span), detail);
    document(env, symbol, documentation.clone());
    // Parameters are declared here, so that the body and the calls that name
    // them speak of the same one.
    let types = env.signatures[id].params.clone();
    let mut listed = Vec::new();
    for param in &f.params {
        // What Ray fills in on a foreign function is not in its signature.
        let detail = match types.iter().find(|(name, _)| *name == param.name) {
            Some((_, ty)) => format!("{}: {}", param.name, env.type_name(ty)),
            None => format!("{}: {}", param.name, param.ty.path.join(".")),
        };
        let parameter = env.declare_symbol(&param.name, SymbolKind::Parameter, Some(param.span), detail);
        document(env, parameter, param.doc.clone());
        if let Some(doc) = &param.doc {
            listed.push(format!("- `{}`: {}", param.name, doc.replace('\n', " ")));
        }
    }
    // `length: Unsigned64 = values.length` is never run, so it is read here.
    for default in f.params.iter().filter_map(|p| p.default.as_ref()) {
        let ast::ExprKind::Field { base, name_span, .. } = &default.kind else { continue };
        let Some(list) = crate::foreign::length_of(default) else { continue };
        let Some(param) = f.params.iter().find(|p| p.name == list) else { continue };
        let symbol = env.index.as_ref().and_then(|i| i.find(param.span, SymbolKind::Parameter));
        env.record(base.span, symbol);
        if let Some((_, ty)) = types.iter().find(|(name, _)| name == list) {
            let detail = format!("property {}.length: Integer", env.type_name(ty));
            env.record_builtin_at(*name_span, SymbolKind::Field, &detail, None);
        }
    }
    if !listed.is_empty() {
        let about = documentation.map_or_else(String::new, |d| format!("{d}\n\n"));
        env.function_documentation.insert(id, format!("{about}{}", listed.join("\n")));
    }
    if let Some(symbol) = symbol {
        env.function_symbols.insert(id, symbol);
        let returns = env.signatures[id].ret.clone();
        env.set_type_definition(Some(symbol), env.type_definition(&returns));
    }
}

/// The methods of each interface, which calls through it lead to.
fn method_symbols(env: &mut Env) {
    let methods: Vec<(usize, String, Span, Option<String>)> = env
        .interfaces
        .values()
        .flat_map(|i| i.methods.iter().map(|m| (m.dispatcher, m.name.clone(), m.name_span, m.documentation.clone())))
        .collect();
    for (dispatcher, name, span, documentation) in methods {
        let detail = signature(env, dispatcher, &name);
        let symbol = env.declare_symbol(&name, SymbolKind::Function, Some(span), detail);
        document(env, symbol, documentation);
        if let Some(symbol) = symbol {
            env.function_symbols.insert(dispatcher, symbol);
        }
    }
}

/// What answers what. Only once the bodies are checked: methods are matched to
/// their implementers there.
pub fn relations(env: &mut Env) {
    relate_methods(env);
    relate_types(env);
}

/// A method and what answers to it are renamed together.
fn relate_methods(env: &mut Env) {
    // By where they are written: instances of generics are functions and
    // interfaces of their own.
    let symbol = |span| env.index.as_ref()?.find(span, SymbolKind::Function);
    let mut symbols: Vec<(usize, usize)> = env
        .interfaces
        .values()
        .flat_map(|i| i.methods.iter())
        .flat_map(|m| m.answers.iter().map(move |&answer| (m.name_span, answer)))
        .filter_map(|(method, answer)| Some((symbol(method)?, symbol(env.program.functions[answer].span)?)))
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    if let Some(index) = env.indexing() {
        index.related = symbols;
    }
}

/// Which type symbol is which interface; instances of a generic count as it.
fn relate_types(env: &mut Env) {
    let mut pairs: Vec<(usize, usize)> = env
        .implements
        .iter()
        .flat_map(|(&ty, all)| all.iter().map(move |&interface| (ty, interface)))
        .filter_map(|(ty, interface)| Some((env.type_symbol(ty)?, env.type_symbol(interface)?)))
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    if let Some(index) = env.indexing() {
        index.implements = pairs;
    }
}

/// The names listed by each `import` point at what they name.
fn imported_names(env: &mut Env) {
    method_symbols(env);
    let listed: Vec<(usize, usize, String, Span)> =
        env.imported.iter().map(|((module, name), i)| (*module, i.target, name.clone(), i.span)).collect();
    for (_, target, name, span) in listed {
        let scope = &env.scopes[target];
        let symbol = if let Some(ty) = scope.types.get(&name).map(|s| s.item) {
            env.type_symbol(ty)
        } else if let Some(function) = scope.functions.get(&name).map(|s| s.item) {
            env.function_symbols.get(&function).copied()
        } else if let Some((ty, _)) = scope.variants.get(&name).map(|s| s.item) {
            env.member_symbol(ty, &name, SymbolKind::Variant)
        } else {
            let constant = scope.constants.get(&name).map(|s| env.constants[s.item].name_span);
            constant.and_then(|at| env.index.as_ref()?.find(at, SymbolKind::Constant))
        };
        env.record(span, symbol);
    }
}

/// `function name(a: A): R fails E uses p`, from the checked signature.
pub fn signature(env: &Env, id: usize, name: &str) -> String {
    let s = &env.signatures[id];
    let params: Vec<String> = s.params.iter().map(|(n, t)| format!("{n}: {}", env.type_name(t))).collect();
    let mut out = format!("function {name}({})", params.join(", "));
    if s.ret != Type::Unit {
        out.push_str(&format!(": {}", env.type_name(&s.ret)));
    }
    if let Some(fails) = &s.fails {
        out.push_str(&format!(" fails {}", env.type_name(fails)));
    }
    if !s.uses.is_empty() {
        let uses: Vec<String> = s.uses.iter().map(crate::perms::show).collect();
        out.push_str(&format!(" uses {}", uses.join(", ")));
    }
    out
}
