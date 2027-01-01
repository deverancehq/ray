//! Operators. Overflow and division by zero stop the program.
use crate::function::Lowering;
use ray_hir::{BinaryOp, Type};
use ray_source::Span;

impl Lowering<'_, '_> {
    fn checked(&mut self, operation: &str, l: &str, r: &str, span: Span) -> String {
        let intrinsic = format!("llvm.{operation}.with.overflow.i64");
        self.emitter.module.declare(format!("declare {{ i64, i1 }} @{intrinsic}(i64, i64)"));
        let pair = self.body.value(format!("call {{ i64, i1 }} @{intrinsic}(i64 {l}, i64 {r})"));
        let result = self.body.value(format!("extractvalue {{ i64, i1 }} {pair}, 0"));
        let overflow = self.body.value(format!("extractvalue {{ i64, i1 }} {pair}, 1"));
        let ok = self.body.value(format!("xor i1 {overflow}, true"));
        self.panic_unless(&ok, "overflow", span);
        result
    }

    /// Truncates a 128-bit intermediate, checking that it fits.
    fn narrow(&mut self, wide: &str, span: Span) -> String {
        let narrow = self.body.value(format!("trunc i128 {wide} to i64"));
        let back = self.body.value(format!("sext i64 {narrow} to i128"));
        let fits = self.body.value(format!("icmp eq i128 {back}, {wide}"));
        self.panic_unless(&fits, "overflow", span);
        narrow
    }

    fn double(&mut self, v: &str) -> String {
        self.body.value(format!("bitcast i64 {v} to double"))
    }

    fn boolean(&mut self, condition: &str) -> String {
        self.body.value(format!("zext i1 {condition} to i64"))
    }

    pub fn binary(&mut self, op: BinaryOp, l: &str, r: &str, ty: &Type, span: Span) -> String {
        use BinaryOp::*;
        let repr = self.emitter.repr(ty);
        if repr == Type::Decimal {
            return self.decimal(op, l, r, span);
        }
        match op {
            Add | Subtract | Multiply | Divide | Remainder => match repr {
                Type::Float => {
                    let (a, b) = (self.double(l), self.double(r));
                    let instruction = match op {
                        Add => "fadd",
                        Subtract => "fsub",
                        Multiply => "fmul",
                        _ => "fdiv",
                    };
                    let out = self.body.value(format!("{instruction} double {a}, {b}"));
                    self.body.value(format!("bitcast double {out} to i64"))
                }
                _ => self.exact(op, l, r, span),
            },
            Equal | NotEqual => {
                let equal = if repr == Type::Text {
                    let v = self.call("ray_text_equals", &[("i64", l), ("i64", r)]);
                    self.body.value(format!("icmp ne i64 {v}, 0"))
                } else if self.emitter.heap(ty) {
                    let descriptor = self.emitter.descriptor(ty);
                    let v = self.call("ray_equals", &[("i64", l), ("i64", r), ("ptr", &descriptor)]);
                    self.body.value(format!("icmp ne i64 {v}, 0"))
                } else if repr == Type::Float {
                    let (a, b) = (self.double(l), self.double(r));
                    self.body.value(format!("fcmp oeq double {a}, {b}"))
                } else {
                    self.body.value(format!("icmp eq i64 {l}, {r}"))
                };
                let out = if op == NotEqual { self.body.value(format!("xor i1 {equal}, true")) } else { equal };
                self.boolean(&out)
            }
            Less | LessEqual | Greater | GreaterEqual => {
                let (signed, ordered) = match op {
                    Less => ("slt", "olt"),
                    LessEqual => ("sle", "ole"),
                    Greater => ("sgt", "ogt"),
                    _ => ("sge", "oge"),
                };
                let condition = match repr {
                    Type::Float => {
                        let (a, b) = (self.double(l), self.double(r));
                        self.body.value(format!("fcmp {ordered} double {a}, {b}"))
                    }
                    Type::Text => {
                        let order = self.call("ray_text_compare", &[("i64", l), ("i64", r)]);
                        self.body.value(format!("icmp {signed} i64 {order}, 0"))
                    }
                    _ => self.body.value(format!("icmp {signed} i64 {l}, {r}")),
                };
                self.boolean(&condition)
            }
            And | Or => unreachable!("short circuit is lowered with the expression"),
        }
    }

    fn exact(&mut self, op: BinaryOp, l: &str, r: &str, span: Span) -> String {
        use BinaryOp::*;
        match op {
            Add => self.checked("sadd", l, r, span),
            Subtract => self.checked("ssub", l, r, span),
            Multiply => self.checked("smul", l, r, span),
            _ => {
                let nonzero = self.body.value(format!("icmp ne i64 {r}, 0"));
                self.panic_unless(&nonzero, "division by zero", span);
                let a = self.body.value(format!("sext i64 {l} to i128"));
                let b = self.body.value(format!("sext i64 {r} to i128"));
                // 128 bits: `MIN / -1` overflows instead of being undefined.
                let instruction = if op == Remainder { "srem" } else { "sdiv" };
                let out = self.body.value(format!("{instruction} i128 {a}, {b}"));
                self.narrow(&out, span)
            }
        }
    }

    /// `Decimal` lives behind a pointer: the runtime does its arithmetic.
    fn decimal(&mut self, op: BinaryOp, l: &str, r: &str, span: Span) -> String {
        use BinaryOp::*;
        let name = match op {
            Add => "ray_decimal_add",
            Subtract => "ray_decimal_subtract",
            Multiply => "ray_decimal_multiply",
            Divide => "ray_decimal_divide",
            _ => {
                let order = self.call("ray_decimal_compare", &[("i64", l), ("i64", r)]);
                let condition = match op {
                    Equal => "eq",
                    NotEqual => "ne",
                    Less => "slt",
                    LessEqual => "sle",
                    Greater => "sgt",
                    _ => "sge",
                };
                let out = self.body.value(format!("icmp {condition} i64 {order}, 0"));
                return self.boolean(&out);
            }
        };
        let at = self.location(span);
        self.call(name, &[("i64", l), ("i64", r), ("ptr", &at)])
    }

    pub fn negate(&mut self, v: &str, ty: &Type, span: Span) -> String {
        if self.emitter.repr(ty) == Type::Float {
            let a = self.double(v);
            let out = self.body.value(format!("fneg double {a}"));
            return self.body.value(format!("bitcast double {out} to i64"));
        }
        if self.emitter.repr(ty) == Type::Decimal {
            let at = self.location(span);
            return self.call("ray_decimal_negate", &[("i64", v), ("ptr", &at)]);
        }
        self.checked("ssub", "0", v, span)
    }

    pub fn float_to_integer(&mut self, v: &str, span: Span) -> String {
        let a = self.double(v);
        let low = self.body.value(format!("fcmp oge double {a}, -9.2233720368547758e18"));
        let high = self.body.value(format!("fcmp olt double {a}, 9.2233720368547758e18"));
        let fits = self.body.value(format!("and i1 {low}, {high}"));
        self.panic_unless(&fits, "the number does not fit in Integer", span);
        self.body.value(format!("fptosi double {a} to i64"))
    }

    pub fn float_of(&mut self, v: &str) -> String {
        let out = self.body.value(format!("sitofp i64 {v} to double"));
        self.body.value(format!("bitcast double {out} to i64"))
    }
}
