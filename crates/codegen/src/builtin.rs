//! Calls into the runtime. Arguments are borrowed and released afterwards.
use crate::function::Lowering;
use rose_hir::{Builtin, Expr, Type};

impl Lowering<'_, '_> {
    /// A method of a built-in type, or `print`, `range` and the conversions.
    pub fn builtin(&mut self, e: &Expr, builtin: Builtin, args: &[Expr], error: Option<&str>) -> String {
        use Builtin as B;
        let v = self.arguments(args);
        // A text is already text: ownership passes through.
        if builtin == B::ToText && self.emitter.repr(&args[0].ty) == Type::Text {
            return v[0].clone();
        }
        let a: Vec<(&str, &str)> = v.iter().map(|v| ("i64", v.as_str())).collect();
        let first = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unit);
        let error = error.map(|e| ("ptr", e));
        let out = match builtin {
            B::Print => {
                self.call_void("rose_print", &a);
                "0".into()
            }
            B::TextLength => self.call("rose_text_length", &a),
            B::TextContains => self.call("rose_text_contains", &a),
            B::TextStartsWith => self.call("rose_text_starts_with", &a),
            B::TextEndsWith => self.call("rose_text_ends_with", &a),
            B::TextSplit => self.call("rose_text_split", &a),
            B::TextTrim => self.call("rose_text_trim", &a),
            B::TextUpper => self.call("rose_text_upper", &a),
            B::TextLower => self.call("rose_text_lower", &a),
            B::TextReplace => self.call("rose_text_replace", &a),
            B::TextSlice => self.call("rose_text_slice", &a),
            B::TextToInteger => self.call("rose_text_to_integer", &a),
            B::TextToDecimal => self.call("rose_text_to_decimal", &a),
            B::TextToFloat => self.call("rose_text_to_float", &a),
            B::TextRepeat => self.call("rose_text_repeat", &a),
            B::TextIndexOf => self.call("rose_text_index_of", &a),
            B::ListJoin => self.call("rose_list_join", &a),
            B::MapHas => self.call("rose_map_has", &a),
            B::Range => self.call("rose_range", &a),
            B::ListLength | B::MapLength => {
                let pointer = self.field_pointer(&v[0], 0, 1);
                self.load(&pointer)
            }
            B::ToText => self.described("rose_show", &a, &first),
            B::ListGet => self.described("rose_list_get", &a, &first),
            B::ListContains => self.described("rose_list_contains", &a, &first),
            B::ListSort => self.described("rose_list_sort", &a, &first),
            B::MapGet => self.described("rose_map_get", &a, &first),
            B::MapKeys => self.described("rose_map_keys", &a, &first),
            B::MapValues => self.described("rose_map_values", &a, &first),
            B::ListSortByKeys => {
                let items = self.emitter.descriptor(&args[0].ty);
                let keys = self.emitter.descriptor(&args[1].ty);
                let mut full = a.clone();
                full.push(("ptr", &items));
                full.push(("ptr", &keys));
                self.call("rose_list_sort_by", &full)
            }
            B::ListParallelMap => {
                let results = self.emitter.descriptor(&e.ty);
                let item = self.emitter.descriptor(&first);
                let (failure, fallible) = match &args[1].ty {
                    Type::Function(_, _, Some(error)) => (self.emitter.descriptor(error), "1"),
                    _ => ("null".to_string(), "0"),
                };
                let slot = error.map_or("null", |e| e.1);
                let mut full = a.clone();
                full.extend([("ptr", item.as_str()), ("ptr", results.as_str()), ("ptr", failure.as_str())]);
                full.extend([("i64", fallible), ("ptr", slot)]);
                self.call("rose_parallel_map", &full)
            }
            B::ParseJson => {
                let descriptor = self.emitter.descriptor(&e.ty);
                let mut full = a.clone();
                full.push(("ptr", &descriptor));
                full.extend(error);
                self.call("rose_json_parse", &full)
            }
            B::IntegerToFloat => self.to_float(&v[0], false),
            B::DecimalToFloat => self.to_float(&v[0], true),
            B::IntegerToDecimal => self.integer_to_decimal(&v[0], e.span),
            B::FloatToInteger => self.float_to_integer(&v[0], e.span),
            B::DecimalToInteger => self.body.value(format!("sdiv i64 {}, 1000000", v[0])),
        };
        self.release_values(&v, args);
        out
    }

    /// A library function implemented in C: arguments are borrowed, then come
    /// the allowed hosts, the type descriptors and the error slot.
    pub fn native(
        &mut self,
        symbol: &str,
        args: &[Expr],
        describe: &[Type],
        hosts: Option<&[String]>,
        error: Option<&str>,
    ) -> String {
        let values = self.arguments(args);
        let mut extra: Vec<(&str, String)> = Vec::new();
        if let Some(hosts) = hosts {
            let names: Vec<String> = hosts.iter().map(|h| self.emitter.module.cstring(h)).collect();
            extra.push(("ptr", self.array("ptr", &names)));
            extra.push(("i64", names.len().to_string()));
        }
        for ty in describe {
            extra.push(("ptr", self.emitter.descriptor(ty)));
        }
        let mut full: Vec<(&str, &str)> = values.iter().map(|v| ("i64", v.as_str())).collect();
        full.extend(extra.iter().map(|(t, v)| (*t, v.as_str())));
        full.extend(error.map(|e| ("ptr", e)));
        let out = self.call(symbol, &full);
        self.release_values(&values, args);
        out
    }

    /// A runtime call that also needs the descriptor of its first argument.
    fn described(&mut self, name: &str, args: &[(&str, &str)], ty: &Type) -> String {
        let descriptor = self.emitter.descriptor(ty);
        let mut full = args.to_vec();
        full.push(("ptr", &descriptor));
        self.call(name, &full)
    }
}
