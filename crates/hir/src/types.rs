use super::stmt::Program;

pub type TypeId = usize;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Unit,
    Integer,
    Decimal,
    Float,
    Boolean,
    Text,
    Bytes,
    List(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Optional(Box<Type>),
    Named(TypeId),
    /// Parameters, result and the error it can fail with.
    Function(Vec<Type>, Box<Type>, Option<Box<Type>>),
    /// A C address, `Pointer<T>`, or a retained callback, `Retained<F>`.
    Pointer(Box<CType>),
    /// The error type of a function that cannot fail, in generic arguments.
    Never,
    /// Produced after an error so it is not reported twice.
    Unknown,
}

/// A type as C lays it out: what `foreign` declarations speak of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CType {
    /// `void`; behind a pointer, `Address`.
    Unit,
    /// Signed integer of so many bits.
    Signed(u8),
    Unsigned(u8),
    /// 32 or 64 bits.
    Float(u8),
    /// `Boolean`, an `int64_t` holding 0 or 1.
    Boolean,
    Text,
    Bytes,
    Struct(TypeId),
    Opaque(TypeId),
    Pointer(Box<CType>),
    /// A pointer, text or struct parameter that may be `NULL`.
    Nullable(Box<CType>),
    /// A fixed array inside a struct.
    Array(Box<CType>, u32),
    /// `Value<T>`: a struct passed to C by value rather than by pointer.
    ByValue(Box<CType>),
    /// An array parameter, passed as a pointer to its items.
    List(Box<CType>),
    /// A function pointer valid for the call, and its result.
    Callback(Vec<CType>, Box<CType>),
    /// A function pointer backed by a registration made with `ffi.retain`.
    Retained(Vec<CType>, Box<CType>),
    /// What `Retained<F>` points at: the Ray function type.
    Function(Box<Type>),
    /// Where the C side keeps the caller's data; Ray code never sees it.
    UserData,
}

impl CType {
    /// The Ray type that code reads and writes for this C type.
    pub fn ray(&self) -> Type {
        match self {
            CType::Unit | CType::UserData => Type::Unit,
            CType::Signed(_) | CType::Unsigned(_) => Type::Integer,
            CType::Float(_) => Type::Float,
            CType::Boolean => Type::Boolean,
            CType::Text => Type::Text,
            CType::Bytes => Type::Bytes,
            CType::Struct(id) | CType::Opaque(id) => Type::Named(*id),
            CType::Pointer(to) => Type::Pointer(to.clone()),
            CType::Nullable(of) => Type::Optional(Box::new(of.ray())),
            CType::ByValue(of) => of.ray(),
            CType::Array(item, _) | CType::List(item) => Type::List(Box::new(item.ray())),
            CType::Callback(params, result) => function_of(params, result),
            CType::Retained(params, result) => {
                Type::Pointer(Box::new(CType::Function(Box::new(function_of(params, result)))))
            }
            CType::Function(ty) => (**ty).clone(),
        }
    }
}

fn function_of(params: &[CType], result: &CType) -> Type {
    let params = params.iter().filter(|p| **p != CType::UserData).map(CType::ray).collect();
    Type::Function(params, Box::new(result.ray()), None)
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    /// A resource of the runtime, closed when the last reference goes.
    Handle,
    /// Nominal wrapper; same representation as the inner type.
    Newtype(Type),
    Record(Vec<Field>),
    Union(Vec<Variant>),
}

#[derive(Clone, Debug)]
pub struct TypeDef {
    pub name: String,
    pub kind: TypeKind,
}

/// The representation behind nominal wrappers.
pub fn repr(program: &Program, ty: &Type) -> Type {
    let mut current = ty.clone();
    // Bounded: a cyclic alias is reported elsewhere.
    for _ in 0..32 {
        let Type::Named(id) = current else { break };
        let TypeKind::Newtype(inner) = &program.types[id].kind else { break };
        current = inner.clone();
    }
    current
}

/// The refined type a nominal type is built on, following newtypes: `type B = A`
/// with `A` refined gives `A`.
pub fn refined_id(program: &Program, ty: &Type) -> Option<usize> {
    let mut current = ty.clone();
    // Bounded, as in `repr`.
    for _ in 0..32 {
        let Type::Named(id) = current else { return None };
        if program.refined.contains_key(&id) {
            return Some(id);
        }
        let TypeKind::Newtype(inner) = &program.types[id].kind else { return None };
        current = inner.clone();
    }
    None
}

/// Whether values of this type are reference counted.
pub fn heap(program: &Program, ty: &Type) -> bool {
    matches!(
        repr(program, ty),
        Type::Text
            | Type::Decimal
            | Type::Bytes
            | Type::List(_)
            | Type::Map(..)
            | Type::Optional(_)
            | Type::Named(_)
            | Type::Function(..)
    )
}

/// A type as written to people and agents.
pub fn type_name(program: &Program, ty: &Type) -> String {
    match ty {
        Type::Unit => "Unit".into(),
        Type::Integer => "Integer".into(),
        Type::Decimal => "Decimal".into(),
        Type::Float => "Float".into(),
        Type::Boolean => "Boolean".into(),
        Type::Text => "Text".into(),
        Type::Bytes => "Bytes".into(),
        Type::List(item) => format!("List<{}>", type_name(program, item)),
        Type::Map(key, value) if **value == Type::Never => format!("Set<{}>", type_name(program, key)),
        Type::Map(key, value) => format!("Map<{}, {}>", type_name(program, key), type_name(program, value)),
        Type::Optional(inner) => format!("{}?", type_name(program, inner)),
        Type::Named(id) => program.types.get(*id).map_or("?".into(), |t| t.name.clone()),
        Type::Function(params, result, fails) => {
            let params = params.iter().map(|p| type_name(program, p)).collect::<Vec<_>>().join(", ");
            let fails = fails.as_ref().map_or_else(String::new, |f| format!(" fails {}", type_name(program, f)));
            format!("({params}) => {}{fails}", type_name(program, result))
        }
        Type::Pointer(to) => match &**to {
            CType::Unit => "Address".into(),
            CType::Function(function) => format!("Retained<{}>", type_name(program, function)),
            to => format!("Pointer<{}>", c_type_name(program, to)),
        },
        Type::Never => "Never".into(),
        Type::Unknown => "?".into(),
    }
}

/// A C type as written.
pub fn c_type_name(program: &Program, ty: &CType) -> String {
    match ty {
        CType::Signed(bits) => format!("Signed{bits}"),
        CType::Unsigned(bits) => format!("Unsigned{bits}"),
        CType::Float(32) => "Float32".into(),
        CType::Nullable(of) => format!("{}?", c_type_name(program, of)),
        CType::Array(item, count) => format!("Array<{}, {count}>", c_type_name(program, item)),
        CType::ByValue(of) => format!("Value<{}>", c_type_name(program, of)),
        CType::List(item) => format!("List<{}>", c_type_name(program, item)),
        CType::UserData => "UserData".into(),
        other => type_name(program, &other.ray()),
    }
}
