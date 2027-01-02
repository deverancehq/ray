//! What the language itself gives. The checker looks names up here, and the
//! editor's tests ask for a description of each one.
use ray_hir::CType;

/// The types of Ray, with how many type parameters each takes.
pub const TYPES: &[(&str, usize)] = &[
    ("Text", 0),
    ("Integer", 0),
    ("Decimal", 0),
    ("Float", 0),
    ("Boolean", 0),
    ("Bytes", 0),
    ("List", 1),
    ("Map", 2),
    ("Set", 1),
    ("Unit", 0),
    ("Never", 0),
];

/// Types that speak of C, besides the numbers.
pub const C_TYPES: &[&str] = &["Pointer", "Address", "Array", "Value", "Retained", "UserData"];

/// The numbers that only exist at the C boundary.
pub const SCALARS: &[(&str, CType)] = &[
    ("Signed8", CType::Signed(8)),
    ("Signed16", CType::Signed(16)),
    ("Signed32", CType::Signed(32)),
    ("Signed64", CType::Signed(64)),
    ("Unsigned8", CType::Unsigned(8)),
    ("Unsigned16", CType::Unsigned(16)),
    ("Unsigned32", CType::Unsigned(32)),
    ("Unsigned64", CType::Unsigned(64)),
    ("Float32", CType::Float(32)),
];

/// Methods and properties, by the type that has them.
pub const METHODS: &[(&str, &[&str])] = &[
    ("Pointer", &["read", "write", "at", "free", "release", "address", "cast"]),
    ("Integer", &["toString"]),
    ("Decimal", &["toString"]),
    ("Float", &["toString"]),
    ("Boolean", &["toString"]),
    (
        "Text",
        &[
            "length",
            "contains",
            "startsWith",
            "endsWith",
            "split",
            "trim",
            "toUpperCase",
            "toLowerCase",
            "replace",
            "slice",
            "toInteger",
            "toDecimal",
            "toFloat",
            "repeat",
            "indexOf",
            "json",
        ],
    ),
    ("List", &["length", "empty", "push", "pop", "insert", "removeAt", "clear", "get", "contains", "join", "sort"]),
    ("Map", &["length", "empty", "get", "has", "keys", "values", "remove", "clear"]),
    ("Set", &["length", "empty", "add", "has", "remove", "clear", "items"]),
    // Any record of yours.
    ("Record", &["with"]),
];

/// The functions that are in no module.
pub const FUNCTIONS: &[&str] = &["range"];
