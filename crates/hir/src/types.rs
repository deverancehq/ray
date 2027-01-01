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
    /// The error type of a function that cannot fail, in generic arguments.
    Never,
    /// Produced after an error so it is not reported twice.
    Unknown,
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
        Type::Never => "Never".into(),
        Type::Unknown => "?".into(),
    }
}
