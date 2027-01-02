//! First pass: imports, type declarations and function signatures.
use crate::env::{Bound, Env, Foreign, ModuleRef, Native, Perm, Signature, Symbol};
use crate::{generics, perms, types, Input, OWN_PREFIX};
use ray_hir::{Field, Function, Type, TypeDef, TypeKind, Variant};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, ItemKind};

pub fn collect(env: &mut Env) {
    let input = env.input;
    for index in 0..input.modules.len() {
        declare_imports(env, index);
    }
    let mut pending = Vec::new();
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            if let ItemKind::Type(decl) = &item.kind {
                let id = env.program.types.len();
                env.type_module.insert(id, index);
                env.type_spans.insert(id, decl.name_span);
                capitalised(env, &decl.name, decl.name_span);
                if BUILT_IN.contains(&decl.name.as_str()) && Some(module.package) != input.library_package {
                    env.report(
                        Diagnostic::error("name", decl.name_span, format!("`{}` is a type of the language", decl.name))
                            .help("give yours another name"),
                    );
                }
                for (name, span) in &decl.type_params {
                    capitalised(env, name, *span);
                }
                // Declared before any type is read, so that every mention is
                // recorded; `record::globals` completes it.
                let detail = format!("type {}", decl.name);
                env.declare_symbol(&decl.name, crate::index::SymbolKind::Type, Some(decl.name_span), detail);
                match &decl.def {
                    ast::TypeDef::Record(fields) => {
                        for field in fields {
                            env.member_spans.insert((id, field.name.clone()), field.span);
                        }
                    }
                    ast::TypeDef::Union(variants) => {
                        for variant in variants {
                            env.member_spans.insert((id, variant.name.clone()), variant.span);
                            for field in &variant.fields {
                                let key = format!("{}.{}", variant.name, field.name);
                                env.member_spans.insert((id, key), field.span);
                            }
                        }
                    }
                    _ => {}
                }
                // Library types show where they come from: `http.Error`.
                let library = Some(module.package) == input.library_package;
                if library && module.path == ["json"] && decl.name == "Value" {
                    env.program.bare.insert(id);
                }
                let shown =
                    if library { format!("{}.{}", module.path.join("."), decl.name) } else { decl.name.clone() };
                env.program.types.push(TypeDef { name: shown, kind: TypeKind::Record(Vec::new()) });
                if decl.foreign {
                    env.foreign_types.insert(id, matches!(decl.def, ast::TypeDef::Native));
                }
                if env.scopes[index].types.insert(decl.name.clone(), Symbol { item: id, public: item.public }).is_some()
                {
                    env.report(duplicate(decl.name_span, &decl.name));
                }
                if !decl.type_params.is_empty() {
                    let params = generics::opaques(env, &decl.type_params);
                    // The generic type itself stands for `Name<T, ...>`.
                    let args: Vec<Type> = params.iter().map(|p| Type::Named(*p)).collect();
                    env.instances.insert((id, args.clone()), id);
                    env.instance_of.insert(id, (id, args));
                    env.generic_types.insert(id, params);
                }
                pending.push((index, id, item.public, decl));
            }
        }
    }
    // Signatures name types, so imported types come before them.
    import_names(env, Kind::Types);
    join_test_files(env);
    for (module, id, public, decl) in pending {
        let params = env.generic_types.get(&id).cloned().unwrap_or_default();
        generics::bind(env, &decl.type_params, &params.iter().map(|p| Type::Named(*p)).collect::<Vec<_>>());
        define_type(env, module, id, public, decl);
        if let ast::TypeDef::Record(fields) = &decl.def {
            env.records.insert(id, fields);
        }
        match &decl.def {
            ast::TypeDef::Record(fields) if fields.iter().any(|f| f.default.is_some()) => {
                env.field_defaults.insert((id, None), (module, fields));
            }
            ast::TypeDef::Union(variants) => {
                for (index, variant) in variants.iter().enumerate() {
                    if variant.fields.iter().any(|f| f.default.is_some()) {
                        env.field_defaults.insert((id, Some(index)), (module, &variant.fields));
                    }
                }
            }
            _ => {}
        }
        env.type_params.clear();
    }
    env.types_defined = true;
    crate::foreign::check_layouts(env);
    generics::fill_pending(env);
    check_type_cycles(env);
    crate::interfaces::declare(env);
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            if let ItemKind::Constant { name, name_span, ty, value } = &item.kind {
                let id = env.constants.len();
                env.constants.push(crate::env::Constant {
                    module: index,
                    name_span: *name_span,
                    ty: ty.as_ref(),
                    value,
                });
                let symbol = Symbol { item: id, public: item.public };
                if env.scopes[index].constants.insert(name.clone(), symbol).is_some()
                    || env.scopes[index].variants.contains_key(name)
                    || env.scopes[index].types.contains_key(name)
                    || env.imports[index].contains_key(name)
                {
                    env.report(duplicate(*name_span, name));
                }
            }
            if let ItemKind::Function(f) = &item.kind {
                declare_function(env, index, item.public, f);
            }
        }
    }
    import_names(env, Kind::Values);
    join_test_files(env);
    crate::interfaces::dispatch(env);
    env.types_complete = true;
    for (ty, span) in std::mem::take(&mut env.key_checks) {
        crate::types::require_key(env, &ty, span);
    }
    let mut declared: Vec<(usize, Span)> = env.type_spans.iter().map(|(id, span)| (*id, *span)).collect();
    declared.sort_unstable_by_key(|d| d.0);
    for (id, span) in declared {
        if crate::types::holds_itself(env, id) {
            let name = env.program.types[id].name.clone();
            env.report(
                Diagnostic::error("type", span, format!("`{name}` could be sent into a channel it holds"))
                    .note("such a cycle would never be freed")
                    .help("send something that does not hold the channel, such as an id"),
            );
        }
    }
}

/// Which names of `import a.b { .. }` are brought in by a pass.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Types,
    Values,
}

/// Makes the listed names of other modules visible here.
/// A test file sees what its module declares and imports, private or not. What
/// it declares itself comes first.
fn join_test_files(env: &mut Env) {
    for index in 0..env.input.modules.len() {
        let Some(parent) = crate::parent_of(env.input, index) else { continue };
        env.parents.insert(index, parent);
        macro_rules! join {
            ($($names:ident)*) => {$(
                for (name, symbol) in env.scopes[parent].$names.clone() {
                    env.scopes[index].$names.entry(name).or_insert(symbol);
                }
            )*};
        }
        join!(types functions constants variants);
        for (name, module) in env.imports[parent].clone() {
            env.imports[index].entry(name).or_insert(module);
        }
    }
}

fn import_names(env: &mut Env, kind: Kind) {
    let input = env.input;
    for (index, module) in input.modules.iter().enumerate() {
        for import in &module.ast.imports {
            let Some(ModuleRef::User(target)) = resolve_import(input, module.package, &import.path) else { continue };
            for (at, (name, span)) in import.names.iter().enumerate() {
                let removal = match (import.names.get(at + 1), at.checked_sub(1).map(|i| &import.names[i])) {
                    (Some(next), _) => Span { end: next.1.start, ..*span },
                    (None, Some(previous)) => Span { start: previous.1.end, ..*span },
                    (None, None) => import.span,
                };
                import_name(env, kind, index, target, name, *span, removal);
            }
        }
    }
}

/// Copies one public name into the scope of `module`, not to be passed on.
fn import_name(env: &mut Env, kind: Kind, module: usize, target: usize, name: &str, span: Span, removal: Span) {
    fn take<T: Copy>(from: &std::collections::HashMap<String, Symbol<T>>, name: &str) -> Option<(T, bool)> {
        from.get(name).map(|s| (s.item, s.public))
    }
    let scope = &env.scopes[target];
    let ty = take(&scope.types, name);
    let function = take(&scope.functions, name);
    let constant = take(&scope.constants, name);
    let variant = take(&scope.variants, name);
    let public = [ty.map(|t| t.1), function.map(|f| f.1), constant.map(|c| c.1), variant.map(|v| v.1)];
    if kind == Kind::Values && !public.contains(&Some(true)) {
        let from = &env.scopes[target];
        let known: Vec<String> = [
            from.types.iter().filter(|s| s.1.public).map(|s| s.0.clone()).collect::<Vec<_>>(),
            from.functions.iter().filter(|s| s.1.public).map(|s| s.0.clone()).collect(),
            from.constants.iter().filter(|s| s.1.public).map(|s| s.0.clone()).collect(),
            from.variants.iter().filter(|s| s.1.public).map(|s| s.0.clone()).collect(),
        ]
        .concat();
        let path = env.input.modules[target].path.join(".");
        let diagnostic = if public.contains(&Some(false)) {
            Diagnostic::error("import", span, format!("`{name}` is not public in `{path}`"))
                .help("mark it `public` there")
        } else {
            Diagnostic::error("import", span, format!("`{path}` has no `{name}`"))
                .help("import a name it declares as `public`")
                .did_you_mean(span, name, known.iter().map(String::as_str))
        };
        env.report(diagnostic);
        return;
    }

    let mine = &env.scopes[module];
    let taken = mine.types.contains_key(name)
        || mine.functions.contains_key(name)
        || mine.constants.contains_key(name)
        || mine.variants.contains_key(name)
        || env.imports[module].contains_key(name);
    let already = env.imported.contains_key(&(module, name.to_string()));
    let mine = &mut env.scopes[module];
    let added = match kind {
        Kind::Types => {
            ty.filter(|t| t.1).map(|(item, _)| mine.types.insert(name.into(), Symbol { item, public: false })).is_some()
        }
        Kind::Values => {
            if let Some((item, true)) = function {
                mine.functions.insert(name.into(), Symbol { item, public: false });
            }
            if let Some((item, true)) = constant {
                mine.constants.insert(name.into(), Symbol { item, public: false });
            }
            if let Some((item, true)) = variant {
                mine.variants.insert(name.into(), Symbol { item, public: false });
            }
            public.contains(&Some(true))
        }
    };
    if !added {
        return;
    }
    // A type brought in by the first pass is there again in the second.
    let type_again = kind == Kind::Values && ty.is_some_and(|t| t.1);
    if taken && !type_again || already && !type_again {
        env.report(duplicate(span, name).help("import the module and use its prefix for one of the two"));
    }
    env.imported.entry((module, name.to_string())).or_insert(crate::env::Imported {
        target,
        span,
        removal,
        used: false,
    });
}

/// A name may be shared by methods of different types of the same file.
fn can_overload(env: &Env, module: usize, first: usize, new: usize) -> bool {
    let own = |f: usize| {
        let ty = env.receiver(f)?;
        let here = env.type_module.get(&ty) == Some(&module);
        here.then_some(ty)
    };
    let Some(ty) = own(new) else { return false };
    env.overloads(first).into_iter().all(|f| own(f).is_some_and(|other| other != ty))
}

const BUILT_IN: [&str; 11] =
    ["Text", "Integer", "Decimal", "Float", "Boolean", "Bytes", "List", "Map", "Set", "Unit", "Never"];

/// Types are told from values by their first letter.
fn capitalised(env: &mut Env, name: &str, span: Span) {
    if name.starts_with(char::is_uppercase) {
        return;
    }
    let mut letters = name.chars();
    let proper: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
    env.report(
        Diagnostic::error("name", span, format!("the type `{name}` must start with a capital letter"))
            .help(format!("call it `{proper}`"))
            .suggest(span, proper),
    );
}

fn duplicate(span: Span, name: &str) -> Diagnostic {
    Diagnostic::error("name", span, format!("`{name}` is already declared")).help("use another name")
}

fn declare_imports(env: &mut Env, index: usize) {
    let input = env.input;
    let module = &input.modules[index];
    for import in &module.ast.imports {
        let mut wanted = import.path.clone();
        // The old name of the prefix: say so, and go on as if it were right.
        if wanted.len() > 1 && wanted[0] == "app" {
            let at = Span { start: import.span.start + "import ".len() as u32, ..import.span };
            let at = Span { end: at.start + "app".len() as u32, ..at };
            env.report(
                Diagnostic::error("import", import.span, format!("there is no `app`: write `{OWN_PREFIX}`"))
                    .help("files of this project are imported by the directory they are in")
                    .fix(at, OWN_PREFIX),
            );
            wanted[0] = OWN_PREFIX.into();
        }
        let Some(target) = resolve_import(env.input, module.package, &wanted) else {
            let path = import.path.join(".");
            let standard = env.library_names().into_iter().map(String::from);
            // The old spelling of the bundled libraries.
            if let ["std", name] = import.path.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                let meant = if *name == "clock" { "time" } else { name };
                if env.library_names().contains(&meant) {
                    let at = Span { start: import.span.start + "import ".len() as u32, ..import.span };
                    env.report(
                        Diagnostic::error("import", import.span, format!("there is no `std`: write `import {meant}`"))
                            .help("the libraries of Ray are imported by their name")
                            .fix(at, meant),
                    );
                    continue;
                }
            }
            let own = env.input.modules.iter().filter(|m| m.package == module.package);
            let known: Vec<String> =
                standard.chain(own.map(|m| format!("{OWN_PREFIX}.{}", m.path.join(".")))).collect();
            let at = Span { start: import.span.start + "import ".len() as u32, ..import.span };
            env.report(
                Diagnostic::error("import", import.span, format!("there is no module `{path}`"))
                    .help("use a library of Ray, `source.<file under source/>` or a dependency of rayline.toml")
                    .did_you_mean(at, &path, known.iter().map(String::as_str)),
            );
            continue;
        };
        let prefix = import.path.last().cloned().unwrap_or_default();
        let ModuleRef::User(found) = target;
        let top = Span { file: input.modules[found].file, start: 0, end: 0 };
        let symbol =
            env.declare_symbol(&prefix, crate::index::SymbolKind::Module, Some(top), format!("module {prefix}"));
        let documentation = input.modules[found].ast.doc.clone();
        if let (Some(id), Some(index)) = (symbol, env.indexing()) {
            index.symbols[id].documentation = documentation;
        }
        // The path alone: the braces after it hold other names.
        let start = import.span.start + "import ".len() as u32;
        let written = Span { start, end: start + import.path.join(".").len() as u32, ..import.span };
        env.record(written, symbol);
        if import.names.is_empty() && env.imports[index].insert(prefix.clone(), (target, import.span)).is_some() {
            env.report(duplicate(import.span, &prefix).help("two imports share the prefix"));
        }
    }
}

pub fn resolve_import(input: &Input, package: usize, path: &[String]) -> Option<ModuleRef> {
    let (first, rest) = path.split_first()?;
    // A bundled library is imported by its bare name.
    if rest.is_empty() {
        let library = input
            .modules
            .iter()
            .position(|m| Some(m.package) == input.library_package && m.path.len() == 1 && m.path[0] == *first);
        if let Some(found) = library.filter(|i| Some(*i) != input.prelude) {
            return Some(ModuleRef::User(found));
        }
    }
    let target = if first == OWN_PREFIX {
        package
    } else {
        input.packages[package].dependencies.iter().find(|(n, _)| n == first)?.1
    };
    let find = |wanted: &[String]| {
        input.modules.iter().position(|m| m.package == target && m.path == wanted).map(ModuleRef::User)
    };
    if rest.is_empty() {
        return find(&["index".to_string()]).or_else(|| find(&["main".to_string()]));
    }
    find(rest)
}

fn define_type<'a>(env: &mut Env<'a>, module: usize, id: usize, public: bool, decl: &'a ast::TypeDecl) {
    let fields = |env: &mut Env, list: &[ast::Field]| {
        let mut out: Vec<Field> = Vec::new();
        for f in list {
            if out.iter().any(|o| o.name == f.name) {
                env.report(duplicate(f.span, &f.name));
            }
            let ty = types::resolve(env, module, &f.ty);
            out.push(Field { name: f.name.clone(), ty });
        }
        out
    };
    let kind = match &decl.def {
        ast::TypeDef::Native => {
            // An opaque C type has no values, only pointers to it.
            if !decl.foreign {
                require_library(env, module, decl.name_span);
            }
            TypeKind::Handle
        }
        ast::TypeDef::Record(list) if decl.foreign => TypeKind::Record(crate::foreign::fields(env, module, id, list)),
        ast::TypeDef::Alias(t) => {
            if let Some(condition) = &decl.condition {
                env.conditions.push((id, module, &**condition));
            }
            TypeKind::Newtype(types::resolve(env, module, t))
        }
        // Its variants are the types that declare it: `interfaces` adds them.
        ast::TypeDef::Interface(_) => TypeKind::Union(Vec::new()),
        ast::TypeDef::Record(list) => TypeKind::Record(fields(env, list)),
        ast::TypeDef::Union(list) => {
            // The members of a C union speak of C types, which only its layout reads.
            let mut members = decl.foreign.then(|| crate::foreign::union_members(env, module, id, list).into_iter());
            let mut variants = Vec::new();
            for (index, v) in list.iter().enumerate() {
                let symbol = Symbol { item: (id, index), public };
                if env.scopes[module].variants.insert(v.name.clone(), symbol).is_some()
                    || env.scopes[module].types.contains_key(&v.name)
                {
                    env.report(duplicate(v.span, &v.name));
                }
                // `Float(...)` would be read as the conversion, never as this variant.
                if !v.fields.is_empty() && matches!(v.name.as_str(), "Text" | "Integer" | "Decimal" | "Float" | "Map") {
                    env.report(
                        Diagnostic::error(
                            "name",
                            v.span,
                            format!("a variant with fields cannot be called `{}`", v.name),
                        )
                        .note(format!("`{}(...)` already means the type of that name", v.name))
                        .help("give it another name"),
                    );
                }
                if let Some(taken) = v.fields.iter().find(|f| f.name == "kind") {
                    env.report(
                        Diagnostic::error("name", taken.span, "a field of a variant cannot be called `kind`")
                            .note("in JSON, `kind` says which variant it is")
                            .help("give it another name"),
                    );
                }
                let fields = match &mut members {
                    Some(members) => members.next().unwrap_or_default(),
                    None => fields(env, &v.fields),
                };
                variants.push(Variant { name: v.name.clone(), fields });
            }
            TypeKind::Union(variants)
        }
    };
    env.program.types[id].kind = kind;
}

/// `type A = B` chains must end in a concrete type.
fn check_type_cycles(env: &mut Env) {
    for id in 0..env.program.types.len() {
        let repr = types::repr(env, &Type::Named(id));
        let cyclic = matches!(repr, Type::Named(other)
            if matches!(env.program.types[other].kind, TypeKind::Newtype(_)));
        if !cyclic {
            continue;
        }
        let name = env.program.types[id].name.clone();
        let span = env.input.modules.iter().flat_map(|m| &m.ast.items).find_map(|i| match &i.kind {
            ItemKind::Type(d) if d.name == name => Some(d.name_span),
            _ => None,
        });
        env.program.types[id].kind = TypeKind::Newtype(Type::Unknown);
        env.report(Diagnostic::error(
            "type",
            span.unwrap_or_default(),
            format!("`{name}` is defined in terms of itself"),
        ));
    }
}

/// `native` would let any package do anything without declaring it.
fn require_library(env: &mut Env, module: usize, span: Span) {
    if Some(env.input.modules[module].package) != env.input.library_package {
        env.report(
            Diagnostic::error("syntax", span, "`native` is only for the libraries that come with Ray")
                .help("write the body in Ray"),
        );
    }
}

fn valid_symbol(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn declare_function<'a>(env: &mut Env<'a>, module: usize, public: bool, f: &'a ast::Function) {
    if f.native {
        require_library(env, module, f.name_span);
    }
    if f.foreign.is_some() {
        if !f.type_params.is_empty() {
            env.report(
                Diagnostic::error("ffi", f.name_span, "foreign functions cannot be generic")
                    .help("write one declaration for each concrete type"),
            );
        }
        if f.fails.is_some() {
            env.report(
                Diagnostic::error("ffi", f.name_span, "foreign functions cannot fail")
                    .help("return `Text?` or an integer status and handle it in Ray"),
            );
        }
    }
    for (name, span) in &f.type_params {
        capitalised(env, name, *span);
    }
    let generic = generics::opaques(env, &f.type_params);
    for (name, bound) in &f.bounds {
        let bound = match bound.as_str() {
            "Number" => Bound::Number,
            "Ordered" => Bound::Ordered,
            other => {
                let named = env.lookup(module, &[other.to_string()], |s| &s.types);
                match named.filter(|id| env.interfaces.contains_key(id)) {
                    Some(interface) => Bound::Interface(interface),
                    None => {
                        env.report(
                            Diagnostic::error("type", f.name_span, format!("there is no bound `{other}`"))
                                .help("the bounds are `Number`, `Ordered` and any interface"),
                        );
                        continue;
                    }
                }
            }
        };
        if let Some(index) = f.type_params.iter().position(|p| p.0 == *name) {
            env.bounds.insert(generic[index], bound);
        }
    }
    generics::bind(env, &f.type_params, &generic.iter().map(|p| Type::Named(*p)).collect::<Vec<_>>());
    let boundary = f.foreign.as_ref().map(|spec| crate::foreign::signature(env, module, f, spec.library.is_none()));
    let (params, ret): (Vec<(String, Type)>, Type) = match &boundary {
        Some(boundary) => (boundary.ray.clone(), boundary.result.ray()),
        None => (
            f.params.iter().map(|p| (p.name.clone(), types::resolve(env, module, &p.ty))).collect(),
            f.ret.as_ref().map_or(Type::Unit, |t| types::resolve(env, module, t)),
        ),
    };
    // The parameters Ray code passes: a call fills the others.
    let visible: Vec<&ast::Param> =
        f.params.iter().filter(|p| boundary.is_none() || !crate::foreign::hidden(p)).collect();
    let fails = f.fails.as_ref().map(|t| {
        let ty = types::resolve(env, module, t);
        let heap = matches!(&ty, Type::Named(id) if !matches!(env.program.types[*id].kind, TypeKind::Newtype(_)));
        if !heap && ty != Type::Unknown {
            env.report(
                Diagnostic::error("type", t.span, "the error type must be a record or a union")
                    .help("declare `type MyError = NotFound(id: Text) | ...`"),
            );
        }
        ty
    });
    let mut uses: Vec<Perm> = perms::declared(env, &f.uses);
    let package = env.input.modules[module].package;
    env.type_params.clear();
    let id = env.signatures.len();
    // `program.functions` and `signatures` share indices here.
    if !generic.is_empty() {
        env.generics.insert(id, crate::env::Generic { params: generic, module, ast: f });
    }
    let foreign = f.foreign.as_ref().zip(boundary).map(|(spec, boundary)| {
        if spec.library.as_ref().is_some_and(|l| l.trim().is_empty() || l.chars().any(char::is_whitespace)) {
            env.report(
                Diagnostic::error("ffi", f.name_span, "the library name is empty or has spaces")
                    .help("use `from \"c\"`, `from \"m\"` or a path to a shared library"),
            );
        }
        let symbol = spec.symbol.clone().unwrap_or_else(|| f.name.clone());
        if !valid_symbol(&symbol) {
            env.report(
                Diagnostic::error("ffi", f.name_span, format!("`{symbol}` is not a C symbol"))
                    .help("write the C name with letters, digits and underscores after `as`"),
            );
        }
        if !uses.iter().any(|p| p.name == "ffi") {
            uses.push(Perm { name: "ffi".into(), host: None });
        }
        if let Some(library) = spec.library.as_ref().filter(|l| !env.program.links.contains(l)) {
            env.program.links.push(library.clone());
        }
        let address = spec.library.is_none();
        let (params, result, variadic, shim) = (boundary.params, boundary.result, boundary.variadic, boundary.shim);
        Foreign { symbol, address, params, result, variadic, shim }
    });
    let native = f.native.then(|| {
        let path = env.input.modules[module].path.join("_");
        let reaches = uses.iter().any(|p| p.name == "network");
        let host = f.params.iter().position(|p| reaches && matches!(p.name.as_str(), "url" | "host" | "path"));
        Native { symbol: format!("ray_{path}_{}", f.name), host }
    });
    let param_spans = visible.iter().map(|p| p.span).collect();
    let mutable = visible.iter().map(|p| p.mutable).collect();
    if visible.iter().any(|p| p.default.is_some()) {
        env.defaults.insert(env.signatures.len(), (module, f));
    }
    env.signatures.push(Signature {
        params,
        mutable,
        ret,
        fails,
        uses,
        package,
        native,
        foreign,
        param_spans,
        substitute: f.substitute,
    });
    env.program.functions.push(Function {
        name: f.name.clone(),
        params: Vec::new(),
        locals: Vec::new(),
        ret: Type::Unit,
        fails: None,
        body: Default::default(),
        span: f.name_span,
    });
    let symbol = Symbol { item: id, public };
    let reserved = ["range", "Text", "Integer", "Decimal", "Float", "Map"].contains(&f.name.as_str());
    let mut repeated = false;
    match env.scopes[module].functions.get(&f.name).map(|s| (s.item, s.public)) {
        Some((first, public)) if can_overload(env, module, first, id) => {
            if public != symbol.public {
                env.report(
                    Diagnostic::error(
                        "name",
                        f.name_span,
                        format!("every `{}` must be as public as the first", f.name),
                    )
                    .help("mark them all `public`, or none"),
                );
            }
            env.overloads.entry(first).or_insert_with(|| vec![first]).push(id);
        }
        Some(_) => repeated = true,
        None => {
            env.scopes[module].functions.insert(f.name.clone(), symbol);
        }
    }
    if reserved
        || repeated
        || env.scopes[module].types.contains_key(&f.name)
        || env.scopes[module].variants.contains_key(&f.name)
        || env.scopes[module].constants.contains_key(&f.name)
        || env.imports[module].contains_key(&f.name)
    {
        env.report(duplicate(f.name_span, &f.name));
    }
}
