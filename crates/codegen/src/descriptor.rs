//! Static type descriptors that drive release, equality, display and JSON.
use crate::function::Emitter;
use rose_hir::{Field, Type, TypeKind};

const KINDS: [&str; 14] = [
    "unit", "integer", "decimal", "float", "boolean", "text", "list", "map", "optional", "record", "union", "function",
    "bytes", "handle",
];

fn kind(name: &str) -> usize {
    KINDS.iter().position(|k| *k == name).unwrap_or(0)
}

impl Emitter<'_> {
    /// The representation behind nominal wrappers.
    pub fn repr(&self, ty: &Type) -> Type {
        let mut current = ty.clone();
        while let Type::Named(id) = current {
            let TypeKind::Newtype(inner) = &self.program.types[id].kind else { break };
            current = inner.clone();
        }
        current
    }

    /// Whether values are reference counted.
    pub fn heap(&self, ty: &Type) -> bool {
        matches!(
            self.repr(ty),
            Type::Text
                | Type::Bytes
                | Type::List(_)
                | Type::Map(..)
                | Type::Optional(_)
                | Type::Named(_)
                | Type::Function(..)
        )
    }

    pub fn descriptor(&mut self, ty: &Type) -> String {
        let ty = self.repr(ty);
        if let Some(found) = self.descriptors.get(&ty) {
            return found.clone();
        }
        let name = self.module.global("type");
        // Cached before the children: types may be recursive.
        self.descriptors.insert(ty.clone(), name.clone());
        let (mut a, mut b, mut count, mut variants) = ("null".to_string(), "null".to_string(), 0, "null".to_string());
        let (kind_name, shown) = match &ty {
            Type::Unit | Type::Never | Type::Unknown => ("unit", "Unit".to_string()),
            Type::Integer => ("integer", "Integer".into()),
            Type::Decimal => ("decimal", "Decimal".into()),
            Type::Float => ("float", "Float".into()),
            Type::Boolean => ("boolean", "Boolean".into()),
            Type::Text => ("text", "Text".into()),
            Type::Bytes => ("bytes", "Bytes".into()),
            Type::List(item) => {
                a = self.descriptor(item);
                ("list", "List".into())
            }
            Type::Map(key, value) => {
                a = self.descriptor(key);
                b = self.descriptor(value);
                ("map", "Map".into())
            }
            Type::Optional(inner) => {
                a = self.descriptor(inner);
                ("optional", "Optional".into())
            }
            Type::Function(..) => ("function", "Function".into()),
            Type::Named(id) => {
                let def = self.program.types[*id].clone();
                let (kind_name, list) = match &def.kind {
                    TypeKind::Record(fields) => {
                        // `Pair<Integer, Text>` is shown as `Pair(...)`.
                        let name = def.name.split('<').next().unwrap_or_default().to_string();
                        ("record", vec![(name, fields.clone())])
                    }
                    TypeKind::Union(v) => ("union", v.iter().map(|v| (v.name.clone(), v.fields.clone())).collect()),
                    TypeKind::Newtype(_) => ("unit", Vec::new()),
                    TypeKind::Handle => ("handle", Vec::new()),
                };
                count = list.len();
                variants = self.variants(&list, Some(*id));
                (kind_name, def.name)
            }
        };
        let shown = self.module.cstring(&shown);
        let body = format!(
            "%RoseType {{ i64 {}, ptr {shown}, ptr {a}, ptr {b}, i64 {count}, ptr {variants} }}",
            kind(kind_name)
        );
        self.module.define_global(&name, &body);
        name
    }

    /// The record of values a closure holds.
    pub fn captures(&mut self, types: &[Type]) -> String {
        let fields: Vec<Field> = types.iter().map(|ty| Field { name: "capture".into(), ty: ty.clone() }).collect();
        let variants = self.variants(&[("captures".into(), fields)], None);
        let name = self.module.global("captures");
        let shown = self.module.cstring("captures");
        let body =
            format!("%RoseType {{ i64 {}, ptr {shown}, ptr null, ptr null, i64 1, ptr {variants} }}", kind("record"));
        self.module.define_global(&name, &body);
        name
    }

    fn variants(&mut self, list: &[(String, Vec<Field>)], owner: Option<usize>) -> String {
        let mut entries = Vec::new();
        for (variant, (name, fields)) in list.iter().enumerate() {
            let mut items = Vec::new();
            for (position, field) in fields.iter().enumerate() {
                let field_name = self.module.cstring(&field.name);
                let ty = self.descriptor(&field.ty);
                let default = owner.and_then(|id| self.program.defaults.get(&(id, variant, position)));
                let fill = default.map_or_else(|| "null".to_string(), |f| format!("@rose.{f}"));
                items.push(format!("%RoseField {{ ptr {field_name}, ptr {ty}, ptr {fill} }}"));
            }
            let array = if items.is_empty() {
                "null".to_string()
            } else {
                let global = self.module.global("fields");
                let body = format!("[{} x %RoseField] [{}]", items.len(), items.join(", "));
                self.module.define_global(&global, &body);
                global
            };
            let name = self.module.cstring(name);
            entries.push(format!("%RoseVariant {{ ptr {name}, i64 {}, ptr {array} }}", fields.len()));
        }
        let global = self.module.global("variants");
        let body = format!("[{} x %RoseVariant] [{}]", entries.len(), entries.join(", "));
        self.module.define_global(&global, &body);
        global
    }
}
