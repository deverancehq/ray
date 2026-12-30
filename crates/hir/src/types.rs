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
