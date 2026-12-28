//! First pass: imports, type declarations and function signatures.
use crate::env::{Env, ModuleRef, Perm, Signature, Symbol};
use crate::{perms, types};
use rose_hir::{Field, Function, Type, TypeDef, TypeKind, Variant};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast::{self, ItemKind};

pub const STD_MODULES: &[&str] = &["http", "json", "files", "environment", "process", "clock", "random"];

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
                env.program.types.push(TypeDef { name: decl.name.clone(), kind: TypeKind::Record(Vec::new()) });
                if env.scopes[index].types.insert(decl.name.clone(), Symbol { item: id, public: item.public }).is_some()
                    || env.prelude.types.contains_key(&decl.name)
                {
                    env.report(duplicate(decl.name_span, &decl.name));
                }
                pending.push((index, id, item.public, decl));
            }
        }
    }
    for (module, id, public, decl) in pending {
        define_type(env, module, id, public, decl);
    }
    check_type_cycles(env);
    for (index, module) in input.modules.iter().enumerate() {
        for item in &module.ast.items {
            if let ItemKind::Function(f) = &item.kind {
                declare_function(env, index, item.public, f);
            }
        }
    }
}

fn duplicate(span: Span, name: &str) -> Diagnostic {
    Diagnostic::error("name", span, format!("`{name}` ya está declarado")).help("usa otro nombre")
}

fn declare_imports(env: &mut Env, index: usize) {
    let input = env.input;
    let module = &input.modules[index];
    for import in &module.ast.imports {
        let Some(target) = resolve_import(env, module.package, &import.path) else {
            let path = import.path.join(".");
            env.report(
                Diagnostic::error("import", import.span, format!("no existe el módulo `{path}`")).help(
                    "usa `std.<módulo>`, `app.<archivo bajo src/>` o el nombre de una dependencia de roseline.toml",
                ),
            );
            continue;
        };
        let prefix = import.path.last().cloned().unwrap_or_default();
        if env.imports[index].insert(prefix.clone(), (target, import.span)).is_some() {
            env.report(duplicate(import.span, &prefix).help("dos imports comparten el prefijo"));
        }
    }
}

fn resolve_import(env: &Env, package: usize, path: &[String]) -> Option<ModuleRef> {
    let (first, rest) = path.split_first()?;
    if first == "std" {
        let [name] = rest else { return None };
        return STD_MODULES.iter().find(|m| *m == name).map(|m| ModuleRef::Std(m));
    }
    let input = env.input;
    let target = if first == "app" {
        package
    } else {
        input.packages[package].dependencies.iter().find(|(n, _)| n == first)?.1
    };
    let find = |wanted: &[String]| {
        input.modules.iter().position(|m| m.package == target && m.path == wanted).map(ModuleRef::User)
    };
    if rest.is_empty() {
        return find(&["lib".to_string()]).or_else(|| find(&["main".to_string()]));
    }
    find(rest)
}

fn define_type(env: &mut Env, module: usize, id: usize, public: bool, decl: &ast::TypeDecl) {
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
        ast::TypeDef::Alias(t) => TypeKind::Newtype(types::resolve(env, module, t)),
        ast::TypeDef::Record(list) => TypeKind::Record(fields(env, list)),
        ast::TypeDef::Union(list) => {
            let mut variants = Vec::new();
            for (index, v) in list.iter().enumerate() {
                let symbol = Symbol { item: (id, index), public };
                if env.scopes[module].variants.insert(v.name.clone(), symbol).is_some()
                    || env.scopes[module].types.contains_key(&v.name)
                {
                    env.report(duplicate(v.span, &v.name));
                }
                variants.push(Variant { name: v.name.clone(), fields: fields(env, &v.fields) });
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
        env.report(Diagnostic::error("type", span.unwrap_or_default(), format!("`{name}` se define con sí mismo")));
    }
}

fn declare_function(env: &mut Env, module: usize, public: bool, f: &ast::Function) {
    let params = f.params.iter().map(|p| (p.name.clone(), types::resolve(env, module, &p.ty))).collect();
    let ret = f.ret.as_ref().map_or(Type::Unit, |t| types::resolve(env, module, t));
    let fails = f.fails.as_ref().map(|t| {
        let ty = types::resolve(env, module, t);
        let heap = matches!(&ty, Type::Named(id) if !matches!(env.program.types[*id].kind, TypeKind::Newtype(_)));
        if !heap && ty != Type::Unknown {
            env.report(
                Diagnostic::error("type", t.span, "el tipo de error debe ser un registro o una unión")
                    .help("declara `type MiError = NotFound(id: Text) | ...`"),
            );
        }
        ty
    });
    let uses: Vec<Perm> = perms::declared(env, &f.uses);
    let package = env.input.modules[module].package;
    let id = env.signatures.len();
    env.signatures.push(Signature { params, ret, fails, uses, package });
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
    let reserved = ["print", "range", "Text", "Integer", "Decimal", "Float", "Map"].contains(&f.name.as_str());
    if reserved
        || env.scopes[module].functions.insert(f.name.clone(), symbol).is_some()
        || env.scopes[module].types.contains_key(&f.name)
        || env.scopes[module].variants.contains_key(&f.name)
        || env.imports[module].contains_key(&f.name)
    {
        env.report(duplicate(f.name_span, &f.name));
    }
}
