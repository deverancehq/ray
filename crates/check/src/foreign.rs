//! The C boundary: `foreign type`, and the types a `foreign function` speaks of.
use crate::env::Env;
use crate::types;
use ray_hir::{c_type_name, CParam, CSource, CType, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, ExprKind, TypeExpr};

/// Where a C type is written, which decides what it may be.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Field,
    Pointee,
    Parameter,
    Mutable,
    Result,
    CallbackParameter,
    CallbackResult,
}

/// Names that only exist at the C boundary.
pub fn scalar(name: &str) -> Option<CType> {
    Some(match name {
        "Signed8" => CType::Signed(8),
        "Signed16" => CType::Signed(16),
        "Signed32" => CType::Signed(32),
        "Signed64" => CType::Signed(64),
        "Unsigned8" => CType::Unsigned(8),
        "Unsigned16" => CType::Unsigned(16),
        "Unsigned32" => CType::Unsigned(32),
        "Unsigned64" => CType::Unsigned(64),
        "Float32" => CType::Float(32),
        _ => return None,
    })
}

fn report(env: &mut Env, span: Span, message: String, help: &str) -> Option<CType> {
    env.report(Diagnostic::error("ffi", span, message).help(help.to_string()));
    None
}

fn allowed(ty: &CType, place: Place) -> bool {
    use Place::*;
    match ty {
        CType::Unit => matches!(place, Pointee | Result | CallbackResult),
        CType::Signed(_) | CType::Unsigned(_) | CType::Float(_) | CType::Boolean | CType::Pointer(_) => true,
        CType::Text => matches!(place, Field | Parameter | Result | CallbackParameter),
        CType::Bytes | CType::List(_) => matches!(place, Parameter | Mutable),
        CType::Struct(_) => matches!(place, Field | Pointee | Parameter | Mutable | Result),
        CType::Opaque(_) => place == Pointee,
        CType::Array(..) => place == Field,
        CType::ByValue(_) => place == Parameter,
        CType::Nullable(of) => match **of {
            CType::Pointer(_) => place != CallbackResult,
            CType::Text => matches!(place, Field | Parameter | Result | CallbackParameter),
            CType::Struct(_) => place == Parameter,
            _ => false,
        },
        CType::Callback(..) | CType::Retained(..) => place == Parameter,
        CType::UserData => matches!(place, Parameter | CallbackParameter),
        CType::Function(_) => false,
    }
}

fn help_for(place: Place) -> &'static str {
    match place {
        Place::Field => "fields are numbers, Boolean, Text, pointers, `foreign type`s and `Array<T, count>`",
        Place::Pointee => "pointers lead to numbers, Boolean, pointers or a `foreign type`",
        Place::Parameter => {
            "foreign parameters are numbers, Boolean, Text, Bytes, List<T>, pointers, a `foreign type`, \
             callbacks and UserData"
        }
        Place::Mutable => "C can change numbers, Boolean, pointers, a `foreign type`, Bytes and List<T>",
        Place::Result => "foreign results are Unit, numbers, Boolean, Text, Text?, pointers or a `foreign type`",
        Place::CallbackParameter => "callbacks receive numbers, Boolean, Text, pointers and UserData",
        Place::CallbackResult => "callbacks give back Unit, a number, Boolean or a pointer that is never null",
    }
}

/// The C type written as `expr`, or `None` after saying why there is none.
pub fn c_type(env: &mut Env, module: usize, expr: &TypeExpr, place: Place) -> Option<CType> {
    let ty = resolve(env, module, expr, place)?;
    if !allowed(&ty, place) {
        let name = c_type_name(&env.program, &ty);
        let message = format!("`{name}` cannot cross the foreign boundary here");
        return report(env, expr.span, message, help_for(place));
    }
    Some(ty)
}

fn resolve(env: &mut Env, module: usize, expr: &TypeExpr, place: Place) -> Option<CType> {
    if expr.path.is_empty() {
        let (params, result) = with_data(env, module, expr)?;
        return Some(CType::Callback(params, result));
    }
    let base = named(env, module, expr, place)?;
    Some(if expr.optional { CType::Nullable(Box::new(base)) } else { base })
}

/// A callback: its parameters, one of them `UserData`, and its result.
/// `callback` as a parameter takes it: with the one `UserData` C gives back.
fn with_data(env: &mut Env, module: usize, expr: &TypeExpr) -> Option<(Vec<CType>, Box<CType>)> {
    let (params, result) = callback(env, module, expr)?;
    if params.iter().filter(|p| **p == CType::UserData).count() != 1 {
        let help = "write it where C passes the data back, or pass `ffi.callback<...>(f)` as an `Address`";
        report(env, expr.span, "a callback takes exactly one `UserData`".into(), help);
        return None;
    }
    Some((params, result))
}

/// The parameters and result of a C function type written as `(...) => R`.
pub fn callback(env: &mut Env, module: usize, expr: &TypeExpr) -> Option<(Vec<CType>, Box<CType>)> {
    if expr.fails.is_some() {
        report(env, expr.span, "a callback cannot fail".into(), "C has no errors to pass on: return a status");
        return None;
    }
    let (result, params) = expr.args.split_last()?;
    let params: Vec<Option<CType>> = params.iter().map(|p| c_type(env, module, p, Place::CallbackParameter)).collect();
    let result = if result.path == ["Unit"] && !result.optional {
        Some(CType::Unit)
    } else {
        c_type(env, module, result, Place::CallbackResult)
    };
    let params: Vec<CType> = params.into_iter().collect::<Option<_>>()?;
    Some((params, Box::new(result?)))
}

fn named(env: &mut Env, module: usize, expr: &TypeExpr, place: Place) -> Option<CType> {
    let name = expr.path.join(".");
    let args = &expr.args;
    if let Some(id) = env.lookup(module, &expr.path, |s| &s.types) {
        let symbol = env.type_symbol(id);
        env.record(types::written(expr), symbol);
        if let [prefix, _] = expr.path.as_slice() {
            env.record_prefix(module, prefix, expr.span);
        }
        return match env.foreign_types.get(&id) {
            Some(true) => Some(CType::Opaque(id)),
            Some(false) => Some(CType::Struct(id)),
            None => report(
                env,
                expr.span,
                format!("`{name}` has no C layout"),
                "declare it as `foreign type Name { field: Type }`",
            ),
        };
    }
    let arity = match name.as_str() {
        "Pointer" | "List" | "Retained" | "Value" => Some(1),
        "Array" => Some(2),
        "Integer" | "Float" | "Boolean" | "Text" | "Bytes" | "Unit" | "Address" | "UserData" => Some(0),
        other => scalar(other).map(|_| 0),
    };
    let Some(arity) = arity else {
        let message = format!("`{name}` cannot cross the foreign boundary: there is no C type for it");
        return report(env, expr.span, message, help_for(place));
    };
    if args.len() != arity {
        return report(env, expr.span, format!("`{name}` takes {arity} type parameters"), "see `Pointer<T>`");
    }
    Some(match name.as_str() {
        "Integer" => CType::Signed(64),
        "Float" => CType::Float(64),
        "Boolean" => CType::Boolean,
        "Text" => CType::Text,
        "Bytes" => CType::Bytes,
        "Unit" => CType::Unit,
        "Address" => CType::Pointer(Box::new(CType::Unit)),
        "UserData" => CType::UserData,
        "Pointer" => CType::Pointer(Box::new(pointee(env, module, &args[0])?)),
        "List" => {
            let item = match args[0].path.as_slice() {
                [text] if text == "Text" && !args[0].optional => CType::Text,
                _ => pointee(env, module, &args[0])?,
            };
            if matches!(item, CType::Opaque(_)) || (item == CType::Text && place == Place::Mutable) {
                let name = c_type_name(&env.program, &item);
                return report(env, args[0].span, format!("C cannot fill a list of `{name}`"), help_for(place));
            }
            CType::List(Box::new(item))
        }
        "Array" => {
            let item = c_type(env, module, &args[0], Place::Field)?;
            let count = args[1].path.first().and_then(|d| d.replace('_', "").parse::<u32>().ok());
            let Some(count) = count.filter(|n| (1..=1 << 20).contains(n)) else {
                return report(env, args[1].span, "an array has from 1 to 1048576 items".into(), "`Array<T, 4>`");
            };
            CType::Array(Box::new(item), count)
        }
        "Value" => match pointee(env, module, &args[0])? {
            of @ CType::Struct(_) => CType::ByValue(Box::new(of)),
            _ => return report(env, args[0].span, "`Value` takes a `foreign type`".into(), "`Value<Point>`"),
        },
        "Retained" => {
            if !args[0].path.is_empty() {
                let help = "write the C signature, as in `Retained<(Signed32, UserData) => Unit>`";
                return report(env, args[0].span, "`Retained` takes a callback".into(), help);
            }
            let (params, result) = with_data(env, module, &args[0])?;
            CType::Retained(params, result)
        }
        other => scalar(other)?,
    })
}

/// What a `Pointer<...>` leads to.
pub fn pointee(env: &mut Env, module: usize, expr: &TypeExpr) -> Option<CType> {
    c_type(env, module, expr, Place::Pointee)
}

/// The fields of a `foreign type`: their Ray types, and their C layout.
pub fn fields(env: &mut Env, module: usize, id: usize, list: &[ast::Field]) -> Vec<ray_hir::Field> {
    let mut layout = Vec::new();
    let fields = list
        .iter()
        .map(|f| {
            let ty = c_type(env, module, &f.ty, Place::Field).unwrap_or(CType::Signed(64));
            let ray = ty.ray();
            layout.push(ty);
            ray_hir::Field { name: f.name.clone(), ty: ray }
        })
        .collect();
    env.program.layouts.insert(id, layout);
    fields
}

/// The members of a `foreign type` written as variants, which is a C union:
/// records its layout and gives the Ray fields of each variant.
pub fn union_members(env: &mut Env, module: usize, id: usize, list: &[ast::Variant]) -> Vec<Vec<ray_hir::Field>> {
    let mut layout = Vec::new();
    let members = list
        .iter()
        .map(|variant| {
            let [member] = variant.fields.as_slice() else {
                let help = "write one variant for each member, as in `Floats(values: Array<Float32, 4>)`";
                report(env, variant.span, "a member of a C union is one field".into(), help);
                return Vec::new();
            };
            let ty = c_type(env, module, &member.ty, Place::Field).unwrap_or(CType::Signed(64));
            let ray = ty.ray();
            layout.push(ty);
            vec![ray_hir::Field { name: member.name.clone(), ty: ray }]
        })
        .collect();
    env.program.layouts.insert(id, layout);
    env.program.unions.insert(id);
    members
}

/// Whether C memory of this type says nothing about which member it holds, or
/// holds a text inside a union, which no member may.
pub fn holds_union(env: &Env, ty: &CType) -> bool {
    match ty {
        CType::Struct(id) => {
            env.program.unions.contains(id)
                || env.program.layouts.get(id).is_some_and(|l| l.iter().any(|f| holds_union(env, f)))
        }
        CType::Array(of, _) | CType::List(of) => holds_union(env, of),
        _ => false,
    }
}

/// A struct that holds itself by value would never end.
pub fn check_layouts(env: &mut Env) {
    fn holds(env: &Env, ty: &CType, target: usize, seen: &mut Vec<usize>) -> bool {
        match ty {
            CType::Array(item, _) => holds(env, item, target, seen),
            CType::Struct(id) if *id == target => true,
            CType::Struct(id) if !seen.contains(id) => {
                seen.push(*id);
                env.program.layouts.get(id).is_some_and(|l| l.iter().any(|f| holds(env, f, target, seen)))
            }
            _ => false,
        }
    }
    // Without padding, which is enough for a bound that keeps offsets from wrapping.
    fn size(env: &Env, ty: &CType) -> u64 {
        match ty {
            CType::Signed(bits) | CType::Unsigned(bits) | CType::Float(bits) => u64::from(*bits) / 8,
            CType::Array(item, count) => size(env, item).saturating_mul(u64::from(*count)),
            CType::Struct(id) => env.program.layouts.get(id).map_or(0, |l| sum(env, l)),
            _ => 8,
        }
    }
    fn sum(env: &Env, fields: &[CType]) -> u64 {
        fields.iter().fold(0, |total, f| total.saturating_add(size(env, f)))
    }
    let looping: Vec<usize> = env
        .program
        .layouts
        .iter()
        .filter(|(&id, layout)| layout.iter().any(|f| holds(env, f, id, &mut Vec::new())))
        .map(|(&id, _)| id)
        .collect();
    for id in looping {
        refuse(env, id, "holds itself, so it has no size", "use a `Pointer<...>` for the inner one");
    }

    let huge: Vec<usize> =
        env.program.layouts.iter().filter(|(_, layout)| sum(env, layout) > MAXIMUM_SIZE).map(|(&id, _)| id).collect();
    for id in huge {
        refuse(env, id, "is larger than 2 GiB", "allocate its items and reach them through a `Pointer<...>`");
    }
}

const MAXIMUM_SIZE: u64 = 1 << 31;

/// Reports a `foreign type` and empties its layout, so that nothing walks it.
fn refuse(env: &mut Env, id: usize, problem: &str, help: &str) {
    let name = env.program.types[id].name.clone();
    let span = env.input.modules.iter().flat_map(|m| &m.ast.items).find_map(|item| match &item.kind {
        ast::ItemKind::Type(d) if d.foreign && d.name == name => Some(d.name_span),
        _ => None,
    });
    report(env, span.unwrap_or_default(), format!("`{name}` {problem}"), help);
    env.program.layouts.insert(id, Vec::new());
}

fn promoted(ty: &CType) -> bool {
    match ty {
        CType::Signed(bits) | CType::Unsigned(bits) => *bits >= 32,
        CType::Float(bits) => *bits == 64,
        CType::Boolean | CType::Text | CType::Pointer(_) | CType::Nullable(_) | CType::Bytes | CType::List(_) => true,
        _ => false,
    }
}

/// Structs by value go through a C function that `clang` compiles, which
/// follows the ABI of the target.
fn needs_shim(boundary: &Boundary) -> bool {
    matches!(boundary.result, CType::Struct(_)) || boundary.params.iter().any(|p| matches!(p.ty, CType::ByValue(_)))
}

/// The C name of `ty`, adding to `types` the declarations it needs.
fn c_name(env: &Env, ty: &CType, types: &mut String, done: &mut Vec<usize>) -> String {
    match ty {
        CType::Unit => "void".into(),
        CType::Signed(bits) => format!("int{bits}_t"),
        CType::Unsigned(bits) => format!("uint{bits}_t"),
        CType::Float(32) => "float".into(),
        CType::Float(_) => "double".into(),
        CType::Boolean => "int64_t".into(),
        CType::ByValue(of) => c_name(env, of, types, done),
        CType::Struct(id) => {
            if !done.contains(id) {
                done.push(*id);
                let mut body = String::new();
                for (index, field) in env.program.layouts.get(id).cloned().unwrap_or_default().iter().enumerate() {
                    let (of, count) = match field {
                        CType::Array(of, count) => (&**of, format!("[{count}]")),
                        other => (other, String::new()),
                    };
                    let name = c_name(env, of, types, done);
                    body.push_str(&format!(" {name} f{index}{count};"));
                }
                let kind = if env.program.unions.contains(id) { "union" } else { "struct" };
                // Every shim carries the declarations it needs, once.
                types.push_str(&format!(
                    "#ifndef RAY_S{id}\n#define RAY_S{id}\ntypedef {kind} {{{body} }} s{id};\n#endif\n"
                ));
            }
            format!("s{id}")
        }
        _ => "void *".into(),
    }
}

/// The name and source of the function that calls `target` with the values
/// its arguments point at.
fn shim(env: &Env, boundary: &Boundary) -> (String, String) {
    let (mut types, mut done) = (String::new(), Vec::new());
    let result = c_name(env, &boundary.result, &mut types, &mut done);
    let taken: Vec<String> = boundary
        .params
        .iter()
        .map(|p| {
            let name = c_name(env, &p.ty, &mut types, &mut done);
            // What C changes, it takes the address of.
            if matches!(p.source, CSource::Out(_)) {
                "void *".into()
            } else {
                name
            }
        })
        .collect();
    let slots: String = taken.iter().enumerate().map(|(i, t)| format!(", {t} *a{i}")).collect();
    let values: Vec<String> = (0..taken.len()).map(|i| format!("*a{i}")).collect();
    let signature = if taken.is_empty() { "void".into() } else { taken.join(", ") };
    let call = format!("(({result} (*)({signature}))target)({})", values.join(", "));
    let (out, body) = if boundary.result == CType::Unit {
        (String::new(), format!("    (void)out;\n    {call};\n"))
    } else {
        (format!("    {result} *to = out;\n"), format!("    *to = {call};\n"))
    };
    let body = format!("{{\n{out}{body}}}\n");
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&(&types, &slots, &body), &mut hash);
    let name = format!("ray_shim_{:016x}", std::hash::Hasher::finish(&hash));
    let source = format!("{types}void {name}(void *target, void *out{slots}) {body}");
    (name, source)
}

/// `data.length`: the parameter whose number of items C also takes.
pub fn length_of(value: &ast::Expr) -> Option<&str> {
    match &value.kind {
        ExprKind::Field { base, name, .. } if name == "length" => match &base.kind {
            ExprKind::Name(list) => Some(list),
            _ => None,
        },
        _ => None,
    }
}

/// Whether the call fills this parameter, so that Ray code never passes it.
pub fn hidden(p: &ast::Param) -> bool {
    p.name == "..." || p.ty.path == ["UserData"] || p.default.as_ref().is_some_and(|d| length_of(d).is_some())
}

/// What the C function takes and gives, and the parameters Ray code sees.
pub struct Boundary {
    pub params: Vec<CParam>,
    pub result: CType,
    pub ray: Vec<(String, Type)>,
    /// How many parameters come before `...`.
    pub variadic: Option<u32>,
    /// The C function that makes the call, for structs by value.
    pub shim: Option<Box<str>>,
}

pub fn signature(env: &mut Env, module: usize, f: &ast::Function, address: bool) -> Boundary {
    let visible: Vec<&ast::Param> = f.params.iter().filter(|p| !hidden(p)).collect();
    let mut params = Vec::new();
    let mut ray = Vec::new();
    let mut callbacks = 0;
    let mut data = 0;
    let mut broken = false;
    let mut variadic = None;
    for p in &f.params {
        if p.name == "..." {
            variadic = Some(params.len() as u32);
            continue;
        }
        let position = params.len();
        let place = if p.mutable { Place::Mutable } else { Place::Parameter };
        let ty = c_type(env, module, &p.ty, place);
        // Its error is already said; do not count what is missing.
        broken |= ty.is_none();
        let ty = ty.unwrap_or(CType::Signed(64));
        if variadic.is_some() && !promoted(&ty) {
            let help =
                "after `...` C takes `Signed32`, `Unsigned32`, 64-bit numbers, `Float`, Boolean, Text and pointers";
            report(env, p.span, "C promotes smaller values after `...`".into(), help);
        }
        if p.mutable && !broken && holds_union(env, &ty) {
            let help = "C cannot say which member it wrote: use a `Pointer<...>` and `cast` it";
            report(env, p.span, "a C union is only written by Ray".into(), help);
        }
        callbacks += usize::from(matches!(ty, CType::Callback(..) | CType::Retained(..)));
        let source = if address && position == 0 {
            if ty != CType::Pointer(Box::new(CType::Unit)) || hidden(p) || p.mutable {
                report(
                    env,
                    p.span,
                    "`from address` calls its first parameter".into(),
                    "make the first parameter `address: Address`",
                );
            }
            CSource::Value(0)
        } else if ty == CType::UserData {
            data += 1;
            CSource::UserData
        } else if let Some(list) = p.default.as_ref().and_then(length_of) {
            let found = visible.iter().position(|q| q.name == list);
            let found = found.filter(|&i| matches!(visible[i].ty.path.as_slice(), [t] if t == "List" || t == "Bytes"));
            if !matches!(ty, CType::Signed(_) | CType::Unsigned(_)) || p.mutable {
                report(env, p.span, "a length is an integer".into(), "write `count: Unsigned64 = data.length`");
            }
            match found {
                Some(i) => CSource::Length(i),
                None => {
                    let help = "`.length` names a `List<T>` or `Bytes` parameter of this function";
                    report(env, p.span, format!("there is no list or bytes called `{list}`"), help);
                    CSource::UserData
                }
            }
        } else if p.mutable {
            CSource::Out(ray.len())
        } else {
            CSource::Value(ray.len())
        };
        if !hidden(p) {
            ray.push((p.name.clone(), ty.ray()));
        }
        params.push(CParam { ty, source });
    }
    if !broken && callbacks != data {
        report(
            env,
            f.name_span,
            "each callback goes with its own `UserData` parameter".into(),
            "write one `data: UserData` for each callback, in the order of the callbacks",
        );
    }
    let result = match &f.ret {
        None => CType::Unit,
        Some(t) if t.path == ["Unit"] && !t.optional => CType::Unit,
        Some(t) => c_type(env, module, t, Place::Result).unwrap_or(CType::Unit),
    };
    let mut boundary = Boundary { params, result, ray, variadic, shim: None };
    if needs_shim(&boundary) && !broken {
        if variadic.is_some() {
            let help = "declare it with `Pointer<...>` parameters, or wrap it in C";
            report(env, f.name_span, "`...` does not mix with structs by value".into(), help);
            boundary.variadic = None;
        } else {
            let (name, source) = shim(env, &boundary);
            env.program.shims.insert(name.clone(), source);
            boundary.shim = Some(name.into());
        }
    }
    boundary
}
