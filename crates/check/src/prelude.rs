//! Types of the standard library.
use crate::env::{Env, Symbol};
use rose_hir::{Field, Type, TypeDef, TypeKind};

pub const HTTP_RESPONSE: usize = 0;
pub const HTTP_ERROR: usize = 1;
pub const JSON_ERROR: usize = 2;
pub const FILE_ERROR: usize = 3;
pub const PROCESS_RESULT: usize = 4;
pub const PROCESS_ERROR: usize = 5;
pub const HTTP_REQUEST: usize = 6;
pub const HTTP_REPLY: usize = 7;

pub fn declare(env: &mut Env) {
    use Type::{Integer, Text};
    let headers = || Type::Map(Box::new(Text), Box::new(Text));
    let records: [(&str, &[(&str, Type)]); 8] = [
        ("HttpResponse", &[("status", Integer), ("body", Text), ("headers", headers())]),
        ("HttpError", &[("status", Integer), ("message", Text)]),
        ("JsonError", &[("message", Text)]),
        ("FileError", &[("path", Text), ("message", Text)]),
        ("ProcessResult", &[("status", Integer), ("output", Text), ("errors", Text)]),
        ("ProcessError", &[("message", Text)]),
        ("HttpRequest", &[("method", Text), ("path", Text), ("query", Text), ("headers", headers()), ("body", Text)]),
        ("HttpReply", &[("status", Integer), ("headers", headers()), ("body", Text)]),
    ];
    for (name, fields) in records {
        let fields = fields.iter().map(|(n, t)| Field { name: n.to_string(), ty: t.clone() }).collect();
        let id = env.program.types.len();
        env.program.types.push(TypeDef { name: name.into(), kind: TypeKind::Record(fields) });
        env.prelude.types.insert(name.into(), Symbol { item: id, public: true });
    }
}
