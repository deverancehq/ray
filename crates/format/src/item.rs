use crate::printer::{Printer, WIDTH};
use ray_syntax::ast::*;

/// A field as written: its own span stops at the name.
fn field_span(field: &Field) -> ray_source::Span {
    field.span.to(field.default.as_ref().map_or(field.ty.span, |d| d.span))
}

impl Printer<'_> {
    pub fn module(&mut self, module: &Module) {
        // Only a module imported whole is used as a prefix.
        let whole = module.imports.iter().filter(|i| i.names.is_empty());
        self.modules = whole.filter_map(|i| i.path.last().cloned()).collect();
        self.imports(&module.imports);
        let suite_of = |item: &Item| match &item.kind {
            ItemKind::Test(Function { suite: Some(suite), .. }) => Some((**suite).clone()),
            _ => None,
        };
        // Where the open suite started.
        let mut open: Option<Suite> = None;
        for (i, item) in module.items.iter().enumerate() {
            let suite = suite_of(item);
            let starts = |open: &Option<Suite>| open.as_ref().map(|g| g.span.start);
            let joins = suite.as_ref().map(|g| g.span.start) == starts(&open);
            if let Some(done) = open.take_if(|_| !joins) {
                self.close_suite(done.span.end);
            }
            // Constants written together stay together.
            let grouped = i > 0
                && matches!(item.kind, ItemKind::Constant { .. })
                && matches!(module.items[i - 1].kind, ItemKind::Constant { .. })
                && self.slice(module.items[i - 1].span.to(item.span)).matches("\n\n").count() == 0;
            let first = suite.is_some() && !joins;
            if (i > 0 || !module.imports.is_empty()) && !grouped {
                self.separate();
            }
            if let (true, Some(suite), ItemKind::Test(f)) = (first, &suite, &item.kind) {
                self.flush(suite.span.start);
                self.newline();
                self.open_suite(f, suite);
                self.indent += 1;
                open = Some(suite.clone());
            }
            // The blank line belongs before the comments of the item.
            self.flush(item.span.start);
            self.newline();
            if item.public {
                self.push("public ");
            }
            match &item.kind {
                ItemKind::Constant { name, ty, value, .. } => {
                    self.push(name);
                    if let Some(ty) = ty {
                        self.push(": ");
                        self.type_expr(ty);
                    }
                    self.push(" = ");
                    self.expr(value);
                }
                ItemKind::Type(decl) => self.type_decl(decl, item),
                ItemKind::Function(f) => self.function(f),
                ItemKind::Test(f) => self.test(f),
            }
            self.end_line(item.span.end);
        }
        if let Some(done) = open {
            self.close_suite(done.span.end);
        }
    }

    /// The libraries of Ray, then dependencies, then the package itself, each
    /// by name. Comments among them keep the order written.
    fn imports(&mut self, imports: &[Import]) {
        let Some((first, last)) = imports.first().zip(imports.last()) else { return };
        let end = last.span.end + self.rest_of_line(last.span.end) as u32;
        let end = self.source[last.span.end as usize..].find('\n').map_or(end, |at| last.span.end + at as u32);
        let commented = self.comments_within(first.span.start, end);
        let group = |import: &Import| match import.path.first().map(String::as_str) {
            Some("source") => 2,
            Some(name) if ray_library::LIBRARIES.iter().any(|l| l.0 == name) => 0,
            _ => 1,
        };
        let mut ordered: Vec<&Import> = imports.iter().collect();
        if !commented {
            ordered.sort_by(|a, b| (group(a), &a.path).cmp(&(group(b), &b.path)));
        }
        let mut previous = None;
        for import in ordered {
            if commented {
                self.start_line(import.span.start);
            } else {
                // The comments above the imports stay above them.
                self.newline();
                self.flush(first.span.start);
                if previous.is_some_and(|p| p != group(import)) {
                    self.separate();
                }
                previous = Some(group(import));
            }
            self.import(import);
            if commented {
                self.end_line(import.span.end);
            }
        }
    }

    fn import(&mut self, import: &Import) {
        let path = import.path.join(".");
        self.push(&format!("import {path}"));
        let names: Vec<&str> = import.names.iter().map(|n| n.0.as_str()).collect();
        if names.is_empty() {
            return;
        }
        let joined = names.join(", ");
        if "import  {  }".len() + path.len() + joined.len() <= WIDTH {
            self.push(&format!(" {{ {joined} }}"));
        } else {
            let lines: String = names.iter().map(|n| format!("  {n},\n")).collect();
            self.push(&format!(" {{\n{lines}}}"));
        }
    }

    fn type_decl(&mut self, decl: &TypeDecl, item: &Item) {
        let multiline = self.broken(item.span.start, item.span.end);
        if matches!(decl.def, TypeDef::Native) {
            let kind = if decl.foreign { "foreign" } else { "native" };
            self.push(&format!("{kind} type {}", decl.name));
            self.type_params(&decl.type_params);
            return;
        }
        if let TypeDef::Interface(methods) = &decl.def {
            return self.interface(decl, methods, item.span.end);
        }
        let prefix = if decl.foreign { "foreign " } else { "" };
        self.push(&format!("{prefix}type {}", decl.name));
        self.type_params(&decl.type_params);
        match &decl.def {
            TypeDef::Native | TypeDef::Interface(_) => {}
            TypeDef::Alias(t) => {
                self.push(" = ");
                self.type_expr(t);
                if let Some(condition) = &decl.condition {
                    self.push(" where ");
                    self.expr(condition);
                }
            }
            TypeDef::Record(fields) => {
                self.push(" ");
                self.list(("{", "}"), fields, multiline, field_span, Self::field);
            }
            TypeDef::Union(variants) => {
                self.push(" =");
                // One variant per line when they do not fit together.
                let multiline = multiline
                    || variants.len() > 1
                        && self.overflows(item.span.start, item.span.end, |p| {
                            for variant in variants {
                                p.push(" | ");
                                p.push(&variant.name);
                                if !variant.fields.is_empty() {
                                    p.list(("(", ")"), &variant.fields, false, field_span, Self::field);
                                }
                            }
                        });
                self.indent += 1;
                for (i, variant) in variants.iter().enumerate() {
                    if multiline {
                        self.start_line(variant.span.start);
                        self.push("| ");
                    } else {
                        let lone = variants.len() == 1 && variant.fields.is_empty();
                        self.push(if i > 0 || lone { " | " } else { " " });
                    }
                    self.push(&variant.name);
                    if !variant.fields.is_empty() {
                        self.list(("(", ")"), &variant.fields, false, field_span, Self::field);
                    }
                }
                self.indent -= 1;
            }
        }
        for (i, interface) in decl.implements.iter().enumerate() {
            self.push(if i == 0 { " is " } else { ", " });
            self.type_expr(interface);
        }
    }

    fn interface(&mut self, decl: &TypeDecl, methods: &[MethodSig], end: u32) {
        self.push(&format!("interface {}", decl.name));
        self.type_params(&decl.type_params);
        self.push(" {");
        self.indent += 1;
        for method in methods {
            self.start_line(method.span.start);
            self.push(&format!("{}(self", method.name));
            for param in &method.params {
                self.push(&format!(", {}: ", param.name));
                self.type_expr(&param.ty);
            }
            self.push(")");
            if let Some(ret) = &method.ret {
                self.push(": ");
                self.type_expr(ret);
            }
            if let Some(fails) = &method.fails {
                self.push(" fails ");
                self.type_expr(fails);
            }
            for (i, p) in method.uses.iter().enumerate() {
                self.push(if i == 0 { " uses " } else { ", " });
                self.push(&p.name);
                if let Some(host) = &p.host {
                    self.push(&format!("(\"{host}\")"));
                }
            }
            self.end_line(method.span.end);
        }
        // Comments before the closing brace stay inside.
        self.flush(end.saturating_sub(1));
        self.indent -= 1;
        self.newline();
        self.push("}");
    }

    fn type_params(&mut self, params: &[(String, ray_source::Span)]) {
        if !params.is_empty() {
            self.list(("<", ">"), params, false, |p| p.1, |printer, p| printer.push(&p.0));
        }
    }

    fn field(&mut self, field: &Field) {
        self.push(&format!("{}: ", field.name));
        self.type_expr(&field.ty);
        if let Some(default) = &field.default {
            self.push(" = ");
            self.expr(default);
        }
    }

    pub fn type_expr(&mut self, t: &TypeExpr) {
        if t.path.is_empty() {
            let (result, params) = t.args.split_last().expect("a function type has a result");
            self.list(("(", ")"), params, false, |a| a.span, Self::type_expr);
            self.push(" => ");
            self.type_expr(result);
            if let Some(fails) = &t.fails {
                self.push(" fails ");
                self.type_expr(fails);
            }
            return;
        }
        self.push(&t.path.join("."));
        if !t.args.is_empty() {
            self.list(("<", ">"), &t.args, false, |a| a.span, Self::type_expr);
        }
        if t.optional {
            self.push("?");
        }
    }

    fn uses(&mut self, uses: &[Permission]) {
        self.push("uses ");
        for (i, p) in uses.iter().enumerate() {
            if i > 0 {
                self.push(", ");
            }
            // The source slice keeps the escapes of the host.
            let text = self.slice(p.span);
            self.push(text);
        }
    }

    fn function(&mut self, f: &Function) {
        if f.native {
            self.push("native ");
            if f.substitute {
                self.push("substitute ");
            }
        } else if f.foreign.is_some() {
            self.push("foreign ");
        }
        self.push(&format!("function {}", f.name));
        if !f.type_params.is_empty() {
            self.list(
                ("<", ">"),
                &f.type_params,
                false,
                |p| p.1,
                |printer, p| {
                    printer.push(&p.0);
                    if let Some(bound) = f.bounds.iter().find(|b| b.0 == p.0) {
                        printer.push(&format!(": {}", bound.1));
                    }
                },
            );
        }
        let multiline = f.params.first().is_some_and(|p| self.broken(f.name_span.end, p.span.start));
        self.list(
            ("(", ")"),
            &f.params,
            multiline,
            |p| p.span.to(p.default.as_ref().map_or(p.ty.span, |d| d.span)),
            |printer, p| {
                if p.name == "..." {
                    return printer.push("...");
                }
                let lent = if p.mutable { "mutable " } else { "" };
                printer.push(&format!("{lent}{}: ", p.name));
                printer.type_expr(&p.ty);
                if let Some(default) = &p.default {
                    printer.push(" = ");
                    printer.expr(default);
                }
            },
        );
        if let Some(ret) = &f.ret {
            self.push(": ");
            self.type_expr(ret);
        }
        if let Some(fails) = &f.fails {
            self.push(" fails ");
            self.type_expr(fails);
        }
        let length: usize = f.uses.iter().map(|p| self.slice(p.span).len() + 2).sum();
        let has_body = !f.native && f.foreign.is_none();
        if f.uses.is_empty() {
            if has_body {
                self.push(" ");
            }
        } else if self.column() + length + " uses {".len() <= WIDTH {
            self.push(" ");
            self.uses(&f.uses);
            if has_body {
                self.push(" ");
            }
        } else {
            self.indent += 1;
            self.newline();
            self.uses(&f.uses);
            self.indent -= 1;
            if has_body {
                self.newline();
            }
        }
        if let Some(foreign) = &f.foreign {
            let mut clause = match &foreign.library {
                Some(library) => format!("from \"{library}\""),
                None => "from address".to_string(),
            };
            if let Some(symbol) = &foreign.symbol {
                clause.push_str(&format!(" as \"{symbol}\""));
            }
            if self.column() + 1 + clause.len() <= WIDTH {
                self.push(" ");
                self.push(&clause);
            } else {
                self.indent += 1;
                self.newline();
                self.push(&clause);
                self.indent -= 1;
            }
        }
        if has_body {
            self.block(&f.body);
        }
    }

    fn close_suite(&mut self, end: u32) {
        self.newline();
        self.flush(end);
        self.indent -= 1;
        self.newline();
        self.push("}");
        self.end_line(end);
    }

    /// `suite "name" with ... uses ... {`, from what its first test holds.
    fn open_suite(&mut self, f: &Function, suite: &Suite) {
        self.push(&format!("suite {} ", self.slice(suite.name_span)));
        let provided = f.body.stmts.iter().take(suite.with).filter_map(|s| match &s.kind {
            StmtKind::With(value) => Some(value),
            _ => None,
        });
        for (index, value) in provided.enumerate() {
            self.push(if index == 0 { "with " } else { ", " });
            self.expr(value);
        }
        if suite.with > 0 {
            self.push(" ");
        }
        if suite.uses > 0 {
            self.uses(&f.uses[..suite.uses]);
            self.push(" ");
        }
        self.push("{");
    }

    fn test(&mut self, f: &Function) {
        let name = self.slice(f.name_span);
        let word = if f.name.starts_with(BENCHMARK) { "benchmark" } else { "test" };
        self.push(&format!("{word} {name} "));
        if !f.params.is_empty() {
            self.list(
                ("(", ")"),
                &f.params,
                false,
                |p| p.span.to(p.ty.span),
                |printer, p| {
                    printer.push(&format!("{}: ", p.name));
                    printer.type_expr(&p.ty);
                },
            );
            self.push(" ");
        }
        let (with, uses) = f.suite.as_ref().map_or((0, 0), |g| (g.with, g.uses));
        let provided: Vec<&Expr> = f
            .body
            .stmts
            .iter()
            .map_while(|s| match &s.kind {
                StmtKind::With(value) => Some(value),
                _ => None,
            })
            .skip(with)
            .collect();
        // A comment among the substitutes needs one line for each.
        let commented = !provided.is_empty() && self.has_comments_before(f.body.span.start);
        self.indent += usize::from(commented);
        for (index, value) in provided.iter().enumerate() {
            if index == 0 {
                self.push("with ");
            } else if commented {
                self.push(",");
                self.end_line(provided[index - 1].span.end);
                self.start_line(value.span.start);
            } else {
                self.push(", ");
            }
            self.expr(value);
        }
        if let Some(last) = provided.last() {
            if commented {
                self.end_line(last.span.end);
                self.indent -= 1;
                self.start_line(f.body.span.start);
            } else {
                self.push(" ");
            }
        }
        if f.uses.len() > uses {
            self.uses(&f.uses[uses..]);
            self.push(" ");
        }
        self.block(&f.body);
    }
}
