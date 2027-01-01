//! Calls into the runtime. Arguments are borrowed and released afterwards.
use crate::function::Lowering;
use ray_hir::{Builtin, Expr, Type};

fn ffi_return(ty: &Type) -> &'static str {
    match ty {
        Type::Unit => "void",
        Type::Float => "double",
        Type::Text => "ptr",
        Type::Optional(inner) if **inner == Type::Text => "ptr",
        _ => "i64",
    }
}

impl Lowering<'_, '_> {
    /// A method of a built-in type, or `range` and the conversions.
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
            B::TextLength => self.call("ray_text_length", &a),
            B::TextContains => self.call("ray_text_contains", &a),
            B::TextStartsWith => self.call("ray_text_starts_with", &a),
            B::TextEndsWith => self.call("ray_text_ends_with", &a),
            B::TextSplit => self.call("ray_text_split", &a),
            B::TextTrim => self.call("ray_text_trim", &a),
            B::TextUpper => self.call("ray_text_upper", &a),
            B::TextLower => self.call("ray_text_lower", &a),
            B::TextReplace => self.call("ray_text_replace", &a),
            B::TextSlice => self.call("ray_text_slice", &a),
            B::TextToInteger => self.call("ray_text_to_integer", &a),
            B::TextToDecimal => self.call("ray_text_to_decimal", &a),
            B::TextToFloat => self.call("ray_text_to_float", &a),
            B::TextRepeat => self.call("ray_text_repeat", &a),
            B::TextIndexOf => self.call("ray_text_index_of", &a),
            B::ListJoin => self.call("ray_list_join", &a),
            B::MapHas => self.call("ray_map_has", &a),
            B::Range => self.call("ray_range", &a),
            B::SampleNext => self.call("ray_sample_next", &[]),
            B::Sample => {
                let descriptor = self.emitter.descriptor(&e.ty);
                self.call("ray_sample", &[("ptr", &descriptor), ("i64", &v[0])])
            }
            B::ListLength | B::MapLength => {
                let pointer = self.field_pointer(&v[0], 0, 1);
                self.load(&pointer)
            }
            B::ToText => self.described("ray_show", &a, &first),
            B::ListGet => self.described("ray_list_get", &a, &first),
            B::ListContains => self.described("ray_list_contains", &a, &first),
            B::ListSort => self.described("ray_list_sort", &a, &first),
            B::MapGet => self.described("ray_map_get", &a, &first),
            B::MapKeys => self.described("ray_map_keys", &a, &first),
            B::MapValues => self.described("ray_map_values", &a, &first),
            B::ListSortByKeys => {
                let items = self.emitter.descriptor(&args[0].ty);
                let keys = self.emitter.descriptor(&args[1].ty);
                let mut full = a.clone();
                full.push(("ptr", &items));
                full.push(("ptr", &keys));
                self.call("ray_list_sort_by", &full)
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
                // The runtime borrows its arguments, and may leave this task
                // without coming back: the frame has to hold them meanwhile.
                let held = self.temps.len();
                for (value, arg) in v.iter().zip(args) {
                    self.push_temp(value, &arg.ty);
                }
                let out = self.call("ray_parallel_map", &full);
                self.drop_temps(held);
                out
            }
            B::ParseJson => {
                let descriptor = self.emitter.descriptor(&e.ty);
                let mut full = a.clone();
                full.push(("ptr", &descriptor));
                full.extend(error);
                self.call("ray_json_parse", &full)
            }
            B::IntegerToFloat => self.float_of(&v[0]),
            B::DecimalToFloat => self.call("ray_decimal_to_float", &a),
            B::IntegerToDecimal => self.call("ray_decimal_from_integer", &a),
            B::FloatToInteger => self.float_to_integer(&v[0], e.span),
            B::DecimalToInteger => {
                let at = self.location(e.span);
                self.call("ray_decimal_to_integer", &[("i64", &v[0]), ("ptr", &at)])
            }
        };
        self.release_values(&v, args);
        out
    }

    /// A library function implemented in C: arguments are borrowed, then come
    /// the allowed hosts, the type descriptors, the place and the error slot.
    pub fn native(
        &mut self,
        symbol: &str,
        args: &[Expr],
        describe: &[Type],
        hosts: Option<&[String]>,
        at: Option<ray_source::Span>,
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
        if let Some(span) = at {
            extra.push(("ptr", self.location(span)));
        }
        let mut full: Vec<(&str, &str)> = values.iter().map(|v| ("i64", v.as_str())).collect();
        full.extend(extra.iter().map(|(t, v)| (*t, v.as_str())));
        full.extend(error.map(|e| ("ptr", e)));
        let out = self.call(symbol, &full);
        self.release_values(&values, args);
        out
    }

    /// Calls a C symbol through the small FFI ABI.
    pub fn foreign(&mut self, symbol: &str, args: &[Expr], ret: &Type) -> String {
        let values = self.arguments(args);
        let mut c_args = Vec::new();
        let mut c_strings = Vec::new();
        let mut types = Vec::new();
        for (value, arg) in values.iter().zip(args) {
            match &arg.ty {
                Type::Integer | Type::Boolean => {
                    types.push("i64".to_string());
                    c_args.push(format!("i64 {value}"));
                }
                Type::Float => {
                    types.push("double".to_string());
                    let as_float = self.body.value(format!("bitcast i64 {value} to double"));
                    c_args.push(format!("double {as_float}"));
                }
                Type::Text => {
                    types.push("ptr".to_string());
                    self.emitter.module.declare("declare ptr @ray_ffi_text(i64)".into());
                    let text = self.body.value(format!("call ptr @ray_ffi_text(i64 {value})"));
                    c_args.push(format!("ptr {text}"));
                    c_strings.push(text);
                }
                _ => unreachable!("the checker rejected this type across FFI"),
            }
        }
        let declared = format!("declare {} @{symbol}({})", ffi_return(ret), types.join(", "));
        self.emitter.module.declare(declared);
        let call_args = c_args.join(", ");
        let result = match ret {
            Type::Unit => {
                self.body.line(format!("call void @{symbol}({call_args})"));
                "0".into()
            }
            Type::Float => {
                let bits = self.body.value(format!("call double @{symbol}({call_args})"));
                self.body.value(format!("bitcast double {bits} to i64"))
            }
            Type::Text => {
                let pointer = self.body.value(format!("call ptr @{symbol}({call_args})"));
                self.call("ray_ffi_read_text", &[("ptr", &pointer)])
            }
            Type::Optional(inner) if **inner == Type::Text => {
                let pointer = self.body.value(format!("call ptr @{symbol}({call_args})"));
                self.call("ray_ffi_read_optional_text", &[("ptr", &pointer)])
            }
            _ => self.body.value(format!("call i64 @{symbol}({call_args})")),
        };
        if !c_strings.is_empty() {
            self.emitter.module.declare("declare void @ray_ffi_free(ptr)".into());
            for text in &c_strings {
                self.body.line(format!("call void @ray_ffi_free(ptr {text})"));
            }
        }
        self.release_values(&values, args);
        result
    }

    /// A runtime call that also needs the descriptor of its first argument.
    fn described(&mut self, name: &str, args: &[(&str, &str)], ty: &Type) -> String {
        let descriptor = self.emitter.descriptor(ty);
        let mut full = args.to_vec();
        full.push(("ptr", &descriptor));
        self.call(name, &full)
    }
}
