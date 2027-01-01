//! Lines that do not fit are broken; what the author broke stays broken.
use crate::printer::{Printer, WIDTH};
use ray_syntax::ast::*;

impl Printer<'_> {
    /// What `write` would put on the current line without breaking anything,
    /// as (columns it takes, whether it spans lines by itself). Nothing stays.
    pub fn measure(&mut self, write: impl FnOnce(&mut Self)) -> (usize, bool) {
        let mark = self.mark();
        let column = self.column();
        let outer = std::mem::replace(&mut self.flat, true);
        write(self);
        self.flat = outer;
        let written = self.written_since(mark);
        let first = written.lines().next().unwrap_or_default().chars().count();
        let found = (column + first, written.contains('\n'));
        self.rewind(mark);
        found
    }

    /// The characters that have to follow `end` on its line: up to what could
    /// itself go on another one, or to the brace that opens a block.
    pub fn rest_of_line(&self, end: u32) -> usize {
        let line = self.source[end as usize..].lines().next().unwrap_or_default();
        let line = line.split("//").next().unwrap_or_default().trim_end();
        let stops = ["|", "=>", ".", " and ", " or "];
        let next = stops.iter().filter_map(|stop| line.find(stop)).min().unwrap_or(line.len());
        let brace = line.find('{').map_or(line.len(), |at| at + 1);
        line[..next.min(brace)].chars().count()
    }

    /// Whether the code between the offsets fits however it is spaced, so
    /// that there is no need to print it to find out. Written on one line, a
    /// token gains at most a space on each side.
    pub fn surely_fits(&self, from: u32, end: u32) -> bool {
        let text = &self.source[from as usize..end as usize];
        text.len() < WIDTH / 3
            && !text.contains('\n')
            && self.column() + 3 * text.len() + self.rest_of_line(end) + 4 <= WIDTH
    }

    /// Whether `write`, from `from` to `end` of the source, needs to be broken.
    pub fn overflows(&mut self, from: u32, end: u32, write: impl FnOnce(&mut Self)) -> bool {
        if self.flat || self.surely_fits(from, end) {
            return false;
        }
        let after = self.rest_of_line(end);
        self.measure(write).0 + after > WIDTH
    }

    /// `base.a().b()`: one call per line when long or written so. Returns false
    /// for what is not a chain of at least two calls.
    pub fn chain(&mut self, e: &Expr) -> bool {
        let mut links = Vec::new();
        let mut base = e;
        while let ExprKind::Call { callee, .. } = &base.kind {
            let ExprKind::Field { base: inner, name_span, .. } = &callee.kind else { break };
            links.push((base, *name_span));
            base = inner;
        }
        links.reverse();
        // `files.read(path)` is one name: a module stays with its function.
        if matches!(&base.kind, ExprKind::Name(name) if self.modules.contains(name)) && !links.is_empty() {
            base = links.remove(0).0;
        }
        if links.len() < 2 || self.flat {
            return false;
        }
        let mut from = base.span.end;
        let written = links.iter().any(|(call, name)| {
            let broken = self.broken(from, name.start);
            from = call.span.end;
            broken
        });
        if !written && !self.overflows(e.span.start, e.span.end, |p| p.expr(e)) {
            return false;
        }
        self.expr(base);
        self.indent += 1;
        for (call, name) in links {
            let ExprKind::Call { callee, args, type_args } = &call.kind else { continue };
            let ExprKind::Field { name: method, .. } = &callee.kind else { continue };
            self.newline();
            self.flush(name.start);
            self.push(&format!(".{method}"));
            self.arguments(callee, type_args, args);
            self.end_line(call.span.end);
        }
        self.indent -= 1;
        true
    }

    /// `a and b and c`: each condition on its line, led by the word.
    pub fn logical(&mut self, e: &Expr) -> bool {
        let ExprKind::Binary { op: op @ (BinaryOp::And | BinaryOp::Or), .. } = &e.kind else { return false };
        let mut operands = Vec::new();
        let mut next = e;
        while let ExprKind::Binary { op: found, left, right } = &next.kind {
            if found != op {
                break;
            }
            operands.push(&**right);
            next = left;
        }
        operands.push(next);
        operands.reverse();
        if self.flat {
            return false;
        }
        let written = operands.windows(2).any(|pair| self.broken(pair[0].span.end, pair[1].span.start));
        if !written && !self.overflows(e.span.start, e.span.end, |p| p.expr(e)) {
            return false;
        }
        self.expr(operands[0]);
        self.indent += 1;
        for operand in &operands[1..] {
            self.end_line(operand.span.start);
            self.newline();
            self.flush(operand.span.start);
            self.push(&format!("{} ", op.symbol()));
            self.expr(operand);
        }
        self.indent -= 1;
        true
    }
}
