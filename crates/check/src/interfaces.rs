//! Interfaces. A value of one is a union of the types that declare it `is`
//! that interface, and each method is a function that matches over them: the
//! backend sees nothing new, and calls stay direct.
use crate::env::Bound;
use crate::env::{Env, Perm, Signature};
use crate::{perms, types};
use ray_hir::{Block, Expr, ExprKind, Field, Function, Local, Stmt, Type, TypeKind, UnionArm, Variant};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, ItemKind};

#[derive(Clone)]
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
    /// How many implementers the dispatcher already covers.
    done: usize,
}

#[derive(Clone)]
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
            bind(env, id, &decl.type_params);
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
            env.type_params.clear();
            env.interfaces.insert(id, Interface { module, methods: found, implementers: Vec::new() });
        }
    }
    env.interfaces_ready = true;
    for id in instance_ids(env) {
        materialize(env, id);
    }
    for (module, m) in input.modules.iter().enumerate() {
        for item in &m.ast.items {
            let ItemKind::Type(decl) = &item.kind else { continue };
            let Some(id) = env.scopes[module].types.get(&decl.name).map(|s| s.item) else { continue };
            bind(env, id, &decl.type_params);
            for written in &decl.implements {
                implement(env, module, id, !decl.type_params.is_empty(), written);
            }
            env.type_params.clear();
        }
    }
    for id in instance_ids(env) {
        adopt(env, id);
    }
}

/// The names of the type parameters of the declaration of `id`.
fn bind(env: &mut Env, id: usize, params: &[(String, Span)]) {
    let opaque = env.generic_types.get(&id).cloned().unwrap_or_default();
    crate::generics::bind(env, params, &opaque.into_iter().map(Type::Named).collect::<Vec<_>>());
}

fn instance_ids(env: &Env) -> Vec<usize> {
    let mut ids: Vec<usize> =
        env.instance_of.iter().filter(|(id, (template, _))| *id != template).map(|i| *i.0).collect();
    ids.sort_unstable();
    ids
}

/// What a new instance of a generic type brings with it.
pub fn adopt(env: &mut Env, id: usize) {
    materialize(env, id);
    let Some((template, args)) = env.instance_of.get(&id).cloned() else { return };
    let Some(declared) = env.generic_implements.get(&template).cloned() else { return };
    let bound = env.generic_types[&template].iter().copied().zip(args).collect();
    for interface in declared {
        if let Type::Named(interface) = crate::generics::substitute(env, &interface, &bound) {
            register(env, id, interface);
        }
    }
}

/// `Collection<Integer>` is an interface of its own, made from `Collection<T>`.
fn materialize(env: &mut Env, id: usize) {
    let Some((template, args)) = env.instance_of.get(&id).cloned() else { return };
    if id == template || env.interfaces.contains_key(&id) || !env.interfaces.contains_key(&template) {
        return;
    }
    let bound: crate::generics::Bindings = env.generic_types[&template].iter().copied().zip(args).collect();
    let found = &env.interfaces[&template];
    let module = found.module;
    let mut methods: Vec<Method> = found
        .methods
        .iter()
        .map(|m| Method {
            name: m.name.clone(),
            name_span: m.name_span,
            params: m.params.clone(),
            param_spans: m.param_spans.clone(),
            ret: m.ret.clone(),
            fails: m.fails.clone(),
            uses: m.uses.clone(),
            documentation: m.documentation.clone(),
            dispatcher: 0,
            answers: Vec::new(),
            done: 0,
        })
        .collect();
    for method in &mut methods {
        for param in &mut method.params {
            param.1 = crate::generics::substitute(env, &param.1, &bound);
        }
        method.ret = crate::generics::substitute(env, &method.ret, &bound);
        method.fails = method.fails.take().map(|t| crate::generics::substitute(env, &t, &bound));
    }
    let count = methods.len();
    env.interfaces.insert(id, Interface { module, methods, implementers: Vec::new() });
    if env.dispatchers_ready {
        for index in 0..count {
            declare_dispatcher(env, id, index);
        }
    }
}

/// Whether `ty` still stands for any type: a template being checked.
fn open(env: &Env, ty: usize) -> bool {
    crate::generics::mentions(env, &Type::Named(ty), &env.opaques)
}

fn register(env: &mut Env, implementer: usize, interface: usize) {
    let declared = env.implements.entry(implementer).or_default();
    if declared.contains(&interface) {
        return;
    }
    declared.push(interface);
    if open(env, implementer) || open(env, interface) {
        return;
    }
    let variant = Variant {
        name: env.program.types[implementer].name.clone(),
        // Unnamed: the runtime shows and encodes what is inside.
        fields: vec![Field { name: String::new(), ty: Type::Named(implementer) }],
    };
    let Some(found) = env.interfaces.get_mut(&interface) else { return };
    found.implementers.push(implementer);
    if let TypeKind::Union(variants) = &mut env.program.types[interface].kind {
        variants.push(variant);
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
        done: 0,
    }
}

fn implement(env: &mut Env, module: usize, id: usize, generic: bool, written: &ast::TypeExpr) {
    let resolved = types::resolve(env, module, written);
    let Type::Named(interface) = resolved else { return };
    let name = written.path.join(".");
    if !env.interfaces.contains_key(&interface) {
        env.report(
            Diagnostic::error("type", written.span, format!("`{name}` is not an interface"))
                .help("only an `interface` can follow `is`"),
        );
        return;
    }
    let twice = if generic {
        let declared = env.generic_implements.entry(id).or_default();
        let twice = declared.contains(&resolved);
        declared.push(resolved);
        twice
    } else {
        env.implements.get(&id).is_some_and(|all| all.contains(&interface))
    };
    if twice {
        env.report(Diagnostic::error("type", written.span, format!("`{name}` is written twice")));
    } else if generic {
        // Seen by the bodies of the template.
        env.implements.entry(id).or_default().push(interface);
    } else {
        register(env, id, interface);
    }
}

/// Once every function is declared: a function per method.
pub fn dispatch(env: &mut Env) {
    let mut ids: Vec<usize> = env.interfaces.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        for index in 0..env.interfaces[&id].methods.len() {
            declare_dispatcher(env, id, index);
        }
    }
    env.dispatchers_ready = true;
}

/// Teaches the dispatchers about implementers seen since the last time: each
/// must have the method, and the right one is called. Whether there were any.
pub fn complete(env: &mut Env) -> bool {
    let mut ids: Vec<usize> = env.interfaces.keys().copied().collect();
    ids.sort_unstable();
    let mut grew = false;
    for id in ids {
        if open(env, id) {
            continue;
        }
        for index in 0..env.interfaces[&id].methods.len() {
            grew |= extend(env, id, index);
        }
    }
    grew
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
        foreign: None,
        substitute: false,
        param_spans,
    };
    let span = method.name_span;
    let name = method.name.clone();
    let locals: Vec<Local> = signature
        .params
        .iter()
        .map(|(n, t)| Local { name: n.clone(), ty: t.clone(), mutable: false, pinned: false, reference: false })
        .collect();
    let subject = read(0, &Type::Named(interface), span);
    let function = Function {
        name,
        params: (0..locals.len()).collect(),
        locals,
        ret: signature.ret.clone(),
        fails: signature.fails.clone(),
        body: Block { stmts: vec![Stmt::MatchUnion { subject, arms: Vec::new() }], locals: Vec::new() },
        span,
    };
    // Instances and lambdas are functions without a signature of their own.
    let dispatcher = env.program.functions.len();
    env.signatures.resize(dispatcher, signature.clone());
    env.signatures.push(signature);
    env.program.functions.push(function);
    if let Some(found) = env.interfaces.get_mut(&interface) {
        found.methods[index].dispatcher = dispatcher;
    }
}

fn read(id: usize, ty: &Type, span: Span) -> Expr {
    Expr { kind: ExprKind::Local { id, moved: false }, ty: ty.clone(), fails: None, span }
}

/// `match self { Square(value) => return area(value) .. }`, one more arm for
/// each new implementer.
fn extend(env: &mut Env, interface: usize, index: usize) -> bool {
    let found = &env.interfaces[&interface];
    let method = &found.methods[index];
    let (done, dispatcher, span) = (method.done, method.dispatcher, method.name_span);
    let implementers = found.implementers.clone();
    if done == implementers.len() {
        return false;
    }
    if let Some(found) = env.interfaces.get_mut(&interface) {
        found.methods[index].done = implementers.len();
    }
    let signature = env.signatures[dispatcher].clone();
    for (variant, &implementer) in implementers.iter().enumerate().skip(done) {
        let Some(function) = concrete(env, interface, index, implementer) else { continue };
        if let Some(found) = env.interfaces.get_mut(&interface) {
            found.methods[index].answers.push(function);
        }
        let ty = Type::Named(implementer);
        let locals = &mut env.program.functions[dispatcher].locals;
        let value = locals.len();
        locals.push(Local { name: "value".into(), ty: ty.clone(), mutable: false, pinned: false, reference: false });
        let mut args = vec![read(value, &ty, span)];
        args.extend((1..signature.params.len()).map(|p| read(p, &signature.params[p].1, span)));
        // The answer may fail less than the interface says.
        let fails = env.program.functions[function]
            .fails
            .clone()
            .or_else(|| env.signatures.get(function).and_then(|s| s.fails.clone()));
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
        let arm = UnionArm {
            variant: Some(variant),
            bindings: vec![Some(value)],
            body: Block { stmts, locals: vec![value] },
        };
        if let Some(Stmt::MatchUnion { arms, .. }) = env.program.functions[dispatcher].body.stmts.first_mut() {
            arms.push(arm);
        }
    }
    ray_hir::mark_moves(&mut env.program.functions[dispatcher]);
    true
}

/// The function of `implementer` that answers a method, if it fits it.
fn concrete(env: &mut Env, interface: usize, index: usize, implementer: usize) -> Option<usize> {
    let declared = env.instance_of.get(&implementer).map_or(implementer, |i| i.0);
    let module = *env.type_module.get(&declared)?;
    let method = &env.interfaces[&interface].methods[index];
    let (name, wanted, ret, fails, uses) =
        (method.name.clone(), method.params.clone(), method.ret.clone(), method.fails.clone(), method.uses.clone());
    let type_name = env.program.types[implementer].name.clone();
    let interface_name = env.program.types[interface].name.clone();
    let at = env.type_spans.get(&declared).copied().unwrap_or_default();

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
    let Some(mut function) = held.map(|f| env.overload_for(f, implementer).unwrap_or(f)) else {
        env.report(
            Diagnostic::error("type", at, format!("`{type_name}` is `{interface_name}` but has no `{name}`"))
                .help(format!("declare `{written}` in the file of `{type_name}`")),
        );
        return None;
    };
    let span = env.program.functions[function].span;
    let mut signature = env.signatures[function].clone();
    let mut answer = function;
    // The method of a generic type, for the arguments of this instance.
    if let Some(generic) = env.generics.get(&function).cloned() {
        let mut bound = crate::generics::Bindings::new();
        if let Some(first) = signature.params.first() {
            crate::generics::unify(env, &first.1, &Type::Named(implementer), &generic.params, &mut bound);
        }
        if let Some(types) = generic.params.iter().map(|p| bound.get(p).cloned()).collect::<Option<Vec<_>>>() {
            signature = crate::generics::signature(env, function, &types);
            answer = crate::generics::instantiate(env, function, &types);
        }
    }
    let fits = signature.params.first().is_some_and(|p| p.1 == Type::Named(implementer))
        && signature.params.len() == wanted.len() + 1
        && !signature.mutable.contains(&true)
        && signature.params[1..].iter().zip(&wanted).all(|(a, b)| a.1 == b.1)
        && signature.ret == ret
        && (signature.fails.is_none() || signature.fails == fails)
        && (answer != function || !env.generics.contains_key(&function));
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
    function = answer;
    // Read by the caller to know whether this one can fail.
    env.program.functions[function].fails = signature.fails;
    Some(function)
}

/// Whether a value of `ty` can be used as `interface`.
pub fn satisfies(env: &Env, ty: &Type, interface: usize) -> bool {
    let Type::Named(id) = ty else { return false };
    *id == interface
        || env.implements.get(id).is_some_and(|all| all.contains(&interface))
        || env.bounds.get(id) == Some(&Bound::Interface(interface))
}
