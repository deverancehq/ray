//! Interfaces. A value of one is a union of the types that declare it `is`
//! that interface, and each method is a function that matches over them: the
//! backend sees nothing new, and calls stay direct.
use crate::env::Bound;
use crate::env::{Env, Perm, Signature};
use crate::{perms, types};
use rose_hir::{Block, Expr, ExprKind, Field, Function, Local, Stmt, Type, TypeKind, UnionArm, Variant};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast::{self, ItemKind};

pub struct Method {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<(String, Type)>,
    pub param_spans: Vec<Span>,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    pub documentation: Option<String>,
    /// The function that picks the one of the value at hand.
    pub dispatcher: usize,
    /// The function of each implementer, which shares its name.
    pub answers: Vec<usize>,
}

pub struct Interface {
    pub module: usize,
    pub methods: Vec<Method>,
    /// The types that declare they are it, in the order of the variants.
    pub implementers: Vec<usize>,
}

/// Every interface with its method signatures, then who declares each.
pub fn declare(env: &mut Env) {
    let input = env.input;
    for (module, m) in input.modules.iter().enumerate() {
        for item in &m.ast.items {
            let ItemKind::Type(decl) = &item.kind else { continue };
            let ast::TypeDef::Interface(methods) = &decl.def else { continue };
            let Some(id) = env.scopes[module].types.get(&decl.name).map(|s| s.item) else { continue };
            let mut found: Vec<Method> = Vec::new();
            for method in methods {
                if found.iter().any(|f| f.name == method.name) {
                    env.report(Diagnostic::error(
                        "name",
                        method.name_span,
                        format!("`{}` is already declared", method.name),
                    ));
                    continue;
                }
                found.push(signature(env, module, method));
            }
            env.interfaces.insert(id, Interface { module, methods: found, implementers: Vec::new() });
        }
    }
    for (module, m) in input.modules.iter().enumerate() {
        for item in &m.ast.items {
            let ItemKind::Type(decl) = &item.kind else { continue };
            let Some(id) = env.scopes[module].types.get(&decl.name).map(|s| s.item) else { continue };
            for written in &decl.implements {
                implement(env, module, id, decl, written);
            }
        }
    }
}

/// The types of one method, as written in the interface.
fn signature(env: &mut Env, module: usize, method: &ast::MethodSig) -> Method {
    let params = method.params.iter().map(|p| (p.name.clone(), types::resolve(env, module, &p.ty))).collect();
    let ret = method.ret.as_ref().map_or(Type::Unit, |t| types::resolve(env, module, t));
    let fails = method.fails.as_ref().map(|t| types::resolve(env, module, t));
    Method {
        name: method.name.clone(),
        name_span: method.name_span,
        params,
        param_spans: method.params.iter().map(|p| p.span).collect(),
        ret,
        fails,
        uses: perms::declared(env, &method.uses),
        documentation: method.doc.clone(),
        dispatcher: 0,
        answers: Vec::new(),
    }
}

fn implement(env: &mut Env, module: usize, id: usize, decl: &ast::TypeDecl, written: &ast::TypeExpr) {
    let Type::Named(interface) = types::resolve(env, module, written) else { return };
    let name = written.path.join(".");
    let problem = if !env.interfaces.contains_key(&interface) {
        Some((format!("`{name}` is not an interface"), "only an `interface` can follow `is`"))
    } else if !decl.type_params.is_empty() {
        Some(("a generic type cannot be an interface yet".into(), "declare a type of its own for each use"))
    } else {
        None
    };
    if let Some((message, help)) = problem {
        env.report(Diagnostic::error("type", written.span, message).help(help));
        return;
    }
    let declared = env.implements.entry(id).or_default();
    if declared.contains(&interface) {
        env.report(Diagnostic::error("type", written.span, format!("`{name}` is written twice")));
        return;
    }
    declared.push(interface);
    let Some(found) = env.interfaces.get_mut(&interface) else { return };
    found.implementers.push(id);
    let variant = Variant {
        name: decl.name.clone(),
        // Unnamed: the runtime shows and encodes what is inside.
        fields: vec![Field { name: String::new(), ty: Type::Named(id) }],
    };
    if let TypeKind::Union(variants) = &mut env.program.types[interface].kind {
        variants.push(variant);
    }
}

/// Once every function is declared: a function per method, which checks that
/// each implementer has it and calls the right one.
pub fn dispatch(env: &mut Env) {
    let mut ids: Vec<usize> = env.interfaces.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        for index in 0..env.interfaces[&id].methods.len() {
            declare_dispatcher(env, id, index);
            let body = body_of(env, id, index);
            let dispatcher = env.interfaces[&id].methods[index].dispatcher;
            env.program.functions[dispatcher] = body;
        }
    }
}

fn declare_dispatcher(env: &mut Env, interface: usize, index: usize) {
    let found = &env.interfaces[&interface];
    let method = &found.methods[index];
    let mut params = vec![("self".to_string(), Type::Named(interface))];
    params.extend(method.params.iter().cloned());
    let mut param_spans = vec![method.name_span];
    param_spans.extend(method.param_spans.iter().copied());
    let signature = Signature {
        mutable: vec![false; method.params.len() + 1],
        params,
        ret: method.ret.clone(),
        fails: method.fails.clone(),
        uses: method.uses.clone(),
        package: env.input.modules[found.module].package,
        native: None,
        param_spans,
    };
    let function = Function {
        name: method.name.clone(),
        params: Vec::new(),
        locals: Vec::new(),
        ret: Type::Unit,
        fails: None,
        body: Default::default(),
        span: method.name_span,
    };
    let dispatcher = env.signatures.len();
    env.signatures.push(signature);
    env.program.functions.push(function);
    if let Some(found) = env.interfaces.get_mut(&interface) {
        found.methods[index].dispatcher = dispatcher;
    }
}

/// `match self { Square(value) => return area(value) .. }`
fn body_of(env: &mut Env, interface: usize, index: usize) -> Function {
    let implementers = env.interfaces[&interface].implementers.clone();
    let dispatcher = env.interfaces[&interface].methods[index].dispatcher;
    let signature = env.signatures[dispatcher].clone();
    let name = env.interfaces[&interface].methods[index].name.clone();
    let span = env.interfaces[&interface].methods[index].name_span;

    let mut locals: Vec<Local> = signature
        .params
        .iter()
        .map(|(n, t)| Local { name: n.clone(), ty: t.clone(), mutable: false, pinned: false, reference: false })
        .collect();
    let params: Vec<usize> = (0..locals.len()).collect();
    let read =
        |id: usize, ty: &Type| Expr { kind: ExprKind::Local { id, moved: false }, ty: ty.clone(), fails: None, span };
    let mut arms = Vec::new();
    for (variant, &implementer) in implementers.iter().enumerate() {
        let Some(function) = concrete(env, interface, index, implementer) else { continue };
        if let Some(found) = env.interfaces.get_mut(&interface) {
            found.methods[index].answers.push(function);
        }
        let value = locals.len();
        let ty = Type::Named(implementer);
        locals.push(Local { name: "value".into(), ty: ty.clone(), mutable: false, pinned: false, reference: false });
        let mut args = vec![read(value, &ty)];
        args.extend(params.iter().skip(1).map(|&p| read(p, &signature.params[p].1)));
        let fails = env.signatures[function].fails.clone();
        let mut call = Expr { kind: ExprKind::Call { function, args }, ty: signature.ret.clone(), fails, span };
        if call.fails.is_some() {
            let fails = call.fails.clone();
            let kind = ExprKind::Try { call: Box::new(call), on_error: None };
            call = Expr { kind, ty: signature.ret.clone(), fails, span };
        }
        let stmts = if signature.ret == Type::Unit {
            vec![Stmt::Expr(call), Stmt::Return(None)]
        } else {
            vec![Stmt::Return(Some(call))]
        };
        arms.push(UnionArm {
            variant: Some(variant),
            bindings: vec![Some(value)],
            body: Block { stmts, locals: vec![value] },
        });
    }
    let subject = read(0, &Type::Named(interface));
    let mut function = Function {
        name,
        params,
        locals,
        ret: signature.ret,
        fails: signature.fails,
        body: Block { stmts: vec![Stmt::MatchUnion { subject, arms }], locals: Vec::new() },
        span,
    };
    rose_hir::mark_moves(&mut function);
    function
}

/// The function of `implementer` that answers a method, if it fits it.
fn concrete(env: &mut Env, interface: usize, index: usize, implementer: usize) -> Option<usize> {
    let module = *env.type_module.get(&implementer)?;
    let method = &env.interfaces[&interface].methods[index];
    let (name, wanted, ret, fails, uses) =
        (method.name.clone(), method.params.clone(), method.ret.clone(), method.fails.clone(), method.uses.clone());
    let type_name = env.program.types[implementer].name.clone();
    let interface_name = env.program.types[interface].name.clone();
    let at = env.type_spans.get(&implementer).copied().unwrap_or_default();

    let written = {
        let params = std::iter::once(format!("value: {type_name}"))
            .chain(wanted.iter().map(|(n, t)| format!("{n}: {}", env.type_name(t))))
            .collect::<Vec<_>>()
            .join(", ");
        let mut out = format!("function {name}({params})");
        if ret != Type::Unit {
            out.push_str(&format!(": {}", env.type_name(&ret)));
        }
        if let Some(fails) = &fails {
            out.push_str(&format!(" fails {}", env.type_name(fails)));
        }
        out
    };
    let held = env.scopes[module].functions.get(&name).map(|s| s.item);
    // Among those of the name, the one for this type; else the one to fix.
    let Some(function) = held.map(|f| env.overload_for(f, implementer).unwrap_or(f)) else {
        env.report(
            Diagnostic::error("type", at, format!("`{type_name}` is `{interface_name}` but has no `{name}`"))
                .help(format!("declare `{written}` in the file of `{type_name}`")),
        );
        return None;
    };
    let signature = env.signatures[function].clone();
    let span = env.program.functions[function].span;
    let fits = signature.params.first().is_some_and(|p| p.1 == Type::Named(implementer))
        && signature.params.len() == wanted.len() + 1
        && !signature.mutable.contains(&true)
        && signature.params[1..].iter().zip(&wanted).all(|(a, b)| a.1 == b.1)
        && signature.ret == ret
        && (signature.fails.is_none() || signature.fails == fails)
        && !env.generics.contains_key(&function);
    if !fits {
        env.report(
            Diagnostic::error("type", span, format!("`{name}` does not match `{interface_name}`"))
                .help(format!("write it as `{written}`")),
        );
        return None;
    }
    if let Some(more) = signature.uses.iter().find(|need| !perms::covers(&uses, need)) {
        let shown = perms::show(more);
        env.report(
            Diagnostic::error(
                "permission",
                span,
                format!("`{name}` uses `{shown}`, which `{interface_name}.{name}` does not allow"),
            )
            .note("whoever calls through the interface only sees its permissions")
            .help(format!("add `uses {shown}` to the method in the interface")),
        );
        return None;
    }
    Some(function)
}

/// Whether a value of `ty` can be used as `interface`.
pub fn satisfies(env: &Env, ty: &Type, interface: usize) -> bool {
    let Type::Named(id) = ty else { return false };
    *id == interface
        || env.implements.get(id).is_some_and(|all| all.contains(&interface))
        || env.bounds.get(id) == Some(&Bound::Interface(interface))
}
