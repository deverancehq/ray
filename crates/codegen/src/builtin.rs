//! Calls into the runtime. Arguments are borrowed and released afterwards.
use crate::function::Lowering;
use rose_hir::{BinaryOp, Builtin, Expr, Type};

impl Lowering<'_, '_> {
    pub fn builtin(&mut self, e: &Expr, builtin: Builtin, args: &[Expr], hosts: &[String], error: Option<&str>) -> String {
        use Builtin as B;
        let v = self.arguments(args);
        // A text is already text: ownership passes through.
        if builtin == B::ToText && self.emitter.repr(&args[0].ty) == Type::Text {
            return v[0].clone();
        }
        let a: Vec<(&str, &str)> = v.iter().map(|v| ("i64", v.as_str())).collect();
        let first = args.first().map(|a| a.ty.clone()).unwrap_or(Type::Unit);
        let error = error.map(|e| ("ptr", e));
        let with_error: Vec<(&str, &str)> = a.iter().copied().chain(error).collect();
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
            B::ListJoin => self.call("rose_list_join", &a),
            B::ListSort => self.described("rose_list_sort", &a, &first),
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
            B::MapValues => self.described("rose_map_values", &a, &first),
            B::TextRepeat => self.call("rose_text_repeat", &a),
            B::TextIndexOf => self.call("rose_text_index_of", &a),
            B::MathAbsolute => {
                if self.emitter.repr(&e.ty) == Type::Float {
                    self.call("rose_float_absolute", &a)
                } else {
                    let negative = self.body.value(format!("icmp slt i64 {}, 0", v[0]));
                    let (flip, done) = (self.body.label("negate"), self.body.label("absolute"));
                    let result = self.body.alloca();
                    self.store(&v[0], &result);
                    self.body.branch(&negative, &flip, &done);
                    self.body.start(&flip);
                    let opposite = self.negate(&v[0], &e.ty, e.span);
                    self.store(&opposite, &result);
                    self.body.jump(&done);
                    self.body.start(&done);
                    self.load(&result)
                }
            }
            B::MathMinimum | B::MathMaximum => {
                let op = if builtin == B::MathMinimum { BinaryOp::Less } else { BinaryOp::Greater };
                let first_wins = self.binary(op, &v[0], &v[1], &e.ty, e.span);
                let condition = self.body.value(format!("icmp ne i64 {first_wins}, 0"));
                self.body.value(format!("select i1 {condition}, i64 {}, i64 {}", v[0], v[1]))
            }
            B::MathSquareRoot => self.call("rose_square_root", &a),
            B::MathPower => self.call("rose_power", &a),
            B::MathFloor | B::MathCeiling | B::MathRound => {
                let name = match builtin {
                    B::MathFloor => "rose_floor",
                    B::MathCeiling => "rose_ceiling",
                    _ => "rose_round",
                };
                let whole = self.call(name, &a);
                self.float_to_integer(&whole, e.span)
            }
            B::ReadLine => self.call("rose_read_line", &[]),
            B::MapHas => self.call("rose_map_has", &a),
            B::Range => self.call("rose_range", &a),
            B::ListLength | B::MapLength => {
                let pointer = self.field_pointer(&v[0], 0, 1);
                self.load(&pointer)
            }
            B::ToText => self.described("rose_show", &a, &first),
            B::ListGet => self.described("rose_list_get", &a, &first),
            B::ListContains => self.described("rose_list_contains", &a, &first),
            B::MapGet => self.described("rose_map_get", &a, &first),
            B::MapKeys => self.described("rose_map_keys", &a, &first),
            B::JsonEncode => self.described("rose_json_encode", &a, &first),
            B::ParseJson => {
                let descriptor = self.emitter.descriptor(&e.ty);
                let mut full = a.clone();
                full.push(("ptr", &descriptor));
                full.extend(error);
                self.call("rose_json_parse", &full)
            }
            B::HttpGet | B::HttpPost | B::HttpRequest => {
                let names: Vec<String> = hosts.iter().map(|h| self.emitter.module.cstring(h)).collect();
                let list = self.array("ptr", &names);
                let count = names.len().to_string();
                let mut full = a.clone();
                full.push(("ptr", &list));
                full.push(("i64", &count));
                full.extend(error);
                let name = match builtin {
                    B::HttpGet => "rose_http_get",
                    B::HttpPost => "rose_http_post",
                    _ => "rose_http_request",
                };
                self.call(name, &full)
            }
            B::HttpReply => self.call("rose_http_reply", &a),
            B::HttpServe => {
                // The runtime releases each reply, so it needs its descriptor.
                let reply = match &args[2].ty {
                    Type::Function(_, reply, _) => self.emitter.descriptor(reply),
                    _ => "null".into(),
                };
                let mut full = a.clone();
                full.push(("ptr", &reply));
                full.extend(error);
                self.call("rose_http_serve", &full)
            }
            B::FilesRead => self.call("rose_files_read", &with_error),
            B::FilesWrite => self.call("rose_files_write", &with_error),
            B::FilesRemove => self.call("rose_files_remove", &with_error),
            B::FilesList => self.call("rose_files_list", &with_error),
            B::ProcessRun => self.call("rose_process_run", &with_error),
            B::FilesExists => self.call("rose_files_exists", &a),
            B::EnvironmentGet => self.call("rose_environment_get", &a),
            B::ProcessArguments => self.call("rose_process_arguments", &a),
            B::ProcessExit => {
                self.call_void("rose_process_exit", &a);
                "0".into()
            }
            B::ClockNow => self.call("rose_clock_now", &a),
            B::ClockSleep => {
                self.call_void("rose_clock_sleep", &a);
                "0".into()
            }
            B::RandomInteger => self.call("rose_random_integer", &a),
            B::IntegerToFloat => self.to_float(&v[0], false),
            B::DecimalToFloat => self.to_float(&v[0], true),
            B::IntegerToDecimal => self.integer_to_decimal(&v[0], e.span),
            B::FloatToInteger => self.float_to_integer(&v[0], e.span),
            B::DecimalToInteger => self.body.value(format!("sdiv i64 {}, 1000000", v[0])),
        };
        self.release_values(&v, args);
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
