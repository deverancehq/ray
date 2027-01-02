//! Refactorings. Each one is tried on the compiler first and only offered when
//! the program still checks.
use crate::analysis::Analysis;
use crate::features::actions::action;
use crate::features::completion::add_import;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use ray_check::index::SymbolKind;
use ray_syntax::ast::{Function, ItemKind};
use std::collections::{BTreeMap, HashMap};

/// A change to one file: byte ranges and their new text.
type Edits = Vec<(usize, usize, String)>;

struct Ctx<'a> {
    workspace: &'a mut Workspace,
    analysis: &'a Analysis,
    file: u32,
    source: &'a str,
}

fn apply(source: &str, edits: &Edits) -> String {
    let mut sorted = edits.clone();
    sorted.sort_by_key(|e| (e.0, e.1));
    let mut out = source.to_string();
    for (start, end, new) in sorted.iter().rev() {
        out.replace_range(*start..*end, new);
    }
    out
}

fn to_lsp(source: &str, edits: &Edits) -> Vec<TextEdit> {
    edits.iter().map(|(s, e, new)| TextEdit { range: text::range(source, *s, *e), new_text: new.clone() }).collect()
}

/// Errors that are not merely "unused", which a refactoring may leave behind
/// for a moment.
fn errors(analysis: &Analysis) -> usize {
    analysis.diagnostics.iter().filter(|d| d.code != "unused").count()
}

impl Ctx<'_> {
    fn still_checks(&mut self, edits: &Edits) -> bool {
        let Some(path) = self.analysis.paths[self.file as usize].clone() else { return false };
        let changed = apply(self.source, edits);
        self.workspace.what_if(&[(path, changed)]).is_ok_and(|after| errors(&after) <= errors(self.analysis))
    }

    /// A name not yet written anywhere in the file.
    fn fresh(&self, base: &str) -> String {
        let taken = |name: &str| self.source.split(|c: char| !text::is_word(c)).any(|w| w == name);
        std::iter::once(base.to_string())
            .chain((2..).map(|i| format!("{base}{i}")))
            .find(|n| !taken(n))
            .unwrap_or_else(|| base.to_string())
    }

    /// The function whose body holds `at`.
    fn enclosing(&self, at: usize) -> Option<(usize, usize, &Function)> {
        let module = self.analysis.module_of(self.file)?;
        module.ast.items.iter().find_map(|item| match &item.kind {
            ItemKind::Function(f) if (f.body.span.start as usize) < at && at < f.body.span.end as usize => {
                Some((item.span.start as usize, item.span.end as usize, f))
            }
            _ => None,
        })
    }
}

/// `x = value` to `x: T = value`, on the lines of the selection.
fn annotate_type(ctx: &mut Ctx, start: usize, end: usize) -> Option<(String, Edits)> {
    let from = line_start(ctx.source, start);
    let to = ctx.source[end..].find('\n').map_or(ctx.source.len(), |i| end + i);
    let (at, ty) = ctx.analysis.index.type_hints.iter().find_map(|(span, ty)| {
        let at = span.end as usize;
        (span.file == ctx.file && from <= at && at <= to).then(|| (at, ty.clone()))
    })?;
    let edits = vec![(at, at, format!(": {ty}"))];
    ctx.still_checks(&edits).then(|| ("Add the type".to_string(), edits))
}

/// A value of `ty` to start from.
fn placeholder(ty: &str, name: &str) -> String {
    match ty {
        "Integer" => "0".into(),
        "Decimal" | "Float" => "0.0".into(),
        "Boolean" => "false".into(),
        "Text" => "\"\"".into(),
        _ if ty.ends_with('?') => "none".into(),
        _ if ty.starts_with("List<") => "[]".into(),
        _ if ty.starts_with("Map<") => "{}".into(),
        // Not known: the compiler will point at it.
        _ => name.into(),
    }
}

/// Writes the fields a record or call still lacks.
fn fill_arguments(ctx: &mut Ctx, start: usize, _end: usize) -> Option<(String, Edits)> {
    let call = ctx
        .analysis
        .index
        .calls
        .iter()
        .filter(|c| c.span.file == ctx.file && c.span.start as usize <= start && start <= c.span.end as usize)
        .min_by_key(|c| c.span.end - c.span.start)?;
    let close = call.span.end as usize - 1;
    if ctx.source.as_bytes().get(close) != Some(&b')') {
        return None;
    }
    let missing: Vec<String> = call
        .parameters
        .iter()
        .enumerate()
        .filter(|(i, _)| !call.arguments.iter().any(|a| a.1 == *i))
        .filter_map(|(_, p)| p.split_once(": "))
        .map(|(name, ty)| format!("{name}: {}", placeholder(ty, name)))
        .collect();
    if missing.is_empty() {
        return None;
    }
    let comma = if ctx.source[..close].trim_end().ends_with(['(', ',']) { "" } else { ", " };
    Some(("Add the missing arguments".to_string(), vec![(close, close, format!("{comma}{}", missing.join(", ")))]))
}

/// A function for a call to one that does not exist yet.
fn create_function(ctx: &mut Ctx, start: usize, _end: usize) -> Option<(String, Edits)> {
    let found = ctx.analysis.diagnostics.iter().find(|d| {
        d.code == "name" && d.span.file == ctx.file && d.span.start as usize <= start && start <= d.span.end as usize
    })?;
    let (from, to) = (found.span.start as usize, found.span.end as usize);
    let name = ctx.source.get(from..to)?;
    if !name.chars().all(text::is_word) || !ctx.source[to..].starts_with('(') {
        return None;
    }
    let inside = &ctx.source[to + 1..to + 1 + ctx.source[to + 1..].find(')')?];
    let (body, end, _) = ctx.enclosing(from)?;
    let mut parameters = Vec::new();
    for (i, argument) in inside.split(',').map(str::trim).filter(|a| !a.is_empty()).enumerate() {
        // The arguments of an unknown call are not checked, so a name is
        // looked up among the locals of the function around it.
        let known = ctx.analysis.index.symbols.iter().find_map(|s| {
            let local = matches!(s.kind, SymbolKind::Local | SymbolKind::Parameter);
            let at = s.definition.filter(|d| d.file == ctx.file && local && s.name == argument)?;
            (body..from)
                .contains(&(at.start as usize))
                .then(|| s.detail.split_once(": ").map(|(_, t)| t.to_string()))?
        });
        let ty = match argument {
            _ if argument.starts_with('"') => "Text".to_string(),
            "true" | "false" => "Boolean".to_string(),
            _ if argument.chars().all(|c| c.is_ascii_digit() || c == '_') => "Integer".to_string(),
            _ => known?,
        };
        let parameter = if argument.chars().all(text::is_word) && !argument.starts_with(|c: char| c.is_ascii_digit()) {
            argument.to_string()
        } else {
            format!("value{}", i + 1)
        };
        parameters.push(format!("{parameter}: {ty}"));
    }
    let new = format!("\n\nfunction {name}({}) {{\n}}", parameters.join(", "));
    Some((format!("Create function `{name}`"), vec![(end, end, new)]))
}

fn line_start(source: &str, at: usize) -> usize {
    source[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn indent_of(source: &str, at: usize) -> &str {
    let line = &source[line_start(source, at)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn extract_variable(ctx: &mut Ctx, start: usize, end: usize) -> Option<(String, Edits)> {
    let selected = &ctx.source[start..end];
    if selected.contains('\n') || ctx.enclosing(start).is_none() {
        return None;
    }
    let name = ctx.fresh("extracted");
    let at = line_start(ctx.source, start);
    let edits = vec![(at, at, format!("{}{name} = {selected}\n", indent_of(ctx.source, start))), (start, end, name)];
    ctx.still_checks(&edits).then(|| ("Extract into variable".to_string(), edits))
}

fn extract_constant(ctx: &mut Ctx, start: usize, end: usize) -> Option<(String, Edits)> {
    let selected = &ctx.source[start..end];
    let (from, _, _) = ctx.enclosing(start)?;
    let name = ctx.fresh("extractedConstant");
    // Above the function and its documentation.
    let mut at = line_start(ctx.source, from);
    while at > 0 && ctx.source[line_start(ctx.source, at - 1)..at].starts_with("///") {
        at = line_start(ctx.source, at - 1);
    }
    let edits = vec![(at, at, format!("{name} = {selected}\n\n")), (start, end, name)];
    ctx.still_checks(&edits).then(|| ("Extract into constant".to_string(), edits))
}

/// Whole lines of statements become a function taking what they read.
fn extract_function(ctx: &mut Ctx, start: usize, end: usize) -> Option<(String, Edits)> {
    let from = line_start(ctx.source, start);
    let to = ctx.source[end..].find('\n').map_or(ctx.source.len(), |i| end + i);
    let chosen = &ctx.source[from..to];
    let words: Vec<&str> = chosen.split(|c: char| !text::is_word(c)).collect();
    if chosen.trim().is_empty() || words.iter().any(|w| matches!(*w, "return" | "break" | "continue")) {
        return None;
    }
    let (_, item_end, function) = ctx.enclosing(start)?;
    let index = &ctx.analysis.index;
    let inside = |at: u32| (from as u32..to as u32).contains(&at);
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    for (id, symbol) in index.symbols.iter().enumerate() {
        let local = matches!(symbol.kind, SymbolKind::Local | SymbolKind::Parameter);
        let Some(declared) = symbol.definition.filter(|d| local && d.file == ctx.file) else { continue };
        let used: Vec<u32> = index.uses(id).iter().filter(|o| !o.is_definition).map(|o| o.span.start).collect();
        if inside(declared.start) {
            if used.iter().any(|&u| u as usize >= to) {
                outputs.push(symbol.name.clone());
            }
        } else if used.iter().any(|&u| inside(u)) && declared.start >= function.name_span.start {
            inputs.push(symbol.detail.clone());
        }
    }
    if outputs.len() > 1 {
        return None;
    }
    let name = ctx.fresh("extracted");
    let names: Vec<&str> = inputs.iter().map(|d| d.split(':').next().unwrap_or_default()).collect();
    let passed = if names.len() > 1 {
        names.iter().map(|n| format!("{n}: {n}")).collect::<Vec<_>>().join(", ")
    } else {
        names.join("")
    };
    let fails = words.iter().any(|w| matches!(*w, "try" | "fail"));
    let failure = match (&function.fails, fails) {
        (Some(t), true) => format!(" fails {}", &ctx.source[t.span.start as usize..t.span.end as usize]),
        _ => String::new(),
    };
    let uses = match function.uses.first().zip(function.uses.last()) {
        Some((a, b)) => format!(" uses {}", &ctx.source[a.span.start as usize..b.span.end as usize]),
        None => String::new(),
    };
    let result = match outputs.first() {
        Some(output) => {
            let detail =
                index.symbols.iter().find(|s| s.name == *output && s.definition.is_some_and(|d| inside(d.start)))?;
            format!(": {}", detail.detail.split_once(": ")?.1)
        }
        None => String::new(),
    };
    let indent = indent_of(ctx.source, from);
    let body: String = chosen.lines().map(|l| format!("  {}\n", l.strip_prefix(indent).unwrap_or(l))).collect();
    let returned = outputs.first().map_or(String::new(), |o| format!("  return {o}\n"));
    let attempt = if failure.is_empty() { "" } else { "try " };
    let call = match outputs.first() {
        Some(output) => format!("{indent}{output} = {attempt}{name}({passed})"),
        None => format!("{indent}{attempt}{name}({passed})"),
    };
    let new = format!("\n\nfunction {name}({}){result}{failure}{uses} {{\n{body}{returned}}}", inputs.join(", "));
    let edits = vec![(from, to, call), (item_end, item_end, new)];
    ctx.still_checks(&edits).then(|| ("Extract into function".to_string(), edits))
}

/// `name = value` disappears and its uses take the value.
fn inline_variable(ctx: &mut Ctx, at: usize) -> Option<(String, Edits)> {
    let index = &ctx.analysis.index;
    let found = index.at(ctx.file, at as u32)?;
    let symbol = &index.symbols[found.symbol];
    let declared = symbol.definition.filter(|_| symbol.kind == SymbolKind::Local)?;
    let from = line_start(ctx.source, declared.start as usize);
    let to = ctx.source[from..].find('\n').map_or(ctx.source.len(), |i| from + i + 1);
    let line = ctx.source[from..to].trim();
    let value = line.strip_prefix(&symbol.name)?.trim_start().strip_prefix("= ")?.to_string();
    let simple = value.chars().all(|c| text::is_word(c) || c == '.' || c == '"');
    let value = if simple { value } else { format!("({value})") };
    let mut edits: Edits = vec![(from, to, String::new())];
    for o in index.uses(found.symbol) {
        let span = (o.span.start as usize, o.span.end as usize);
        if !o.is_definition && o.span.file == ctx.file {
            // Assigned again: it is not one value.
            if ctx.source[span.1..].trim_start().starts_with("= ") {
                return None;
            }
            let interpolated = ctx.source[..span.0].ends_with('{') && value.contains('"');
            if interpolated {
                return None;
            }
            edits.push((span.0, span.1, value.clone()));
        }
    }
    (edits.len() > 1 && ctx.still_checks(&edits)).then(|| (format!("Inline `{}`", symbol.name), edits))
}

/// A top-level function or type goes to its own file, and this one uses it
/// from there.
fn move_to_file(ctx: &mut Ctx, at: usize, uri: &Url) -> Option<CodeAction> {
    let analysis = ctx.analysis;
    let module = analysis.module_of(ctx.file)?;
    let item = module.ast.items.iter().find(|i| {
        let name = match &i.kind {
            ItemKind::Function(f) => f.name_span,
            ItemKind::Type(t) => t.name_span,
            _ => return false,
        };
        (name.start as usize..=name.end as usize).contains(&at)
    })?;
    let (name, name_span) = match &item.kind {
        ItemKind::Function(f) if f.name != "main" => (f.name.clone(), f.name_span),
        ItemKind::Type(t) => (t.name.clone(), t.name_span),
        _ => return None,
    };
    let file_name = name.to_lowercase();
    let target = analysis.root.join("source").join(format!("{file_name}.ray"));
    if target.exists() || !analysis.root.join("source").is_dir() {
        return None;
    }
    let mut from = item.span.start as usize;
    while from > 0 && ctx.source[line_start(ctx.source, from - 1)..from].starts_with("///") {
        from = line_start(ctx.source, from - 1);
    }
    let end = item.span.end as usize;
    let mut moved = ctx.source[from..end].to_string();
    if !item.public {
        let declaration = item.span.start as usize - from;
        moved.insert_str(declaration, "public ");
    }
    // Only the imports the moved code writes.
    let imports: String = module
        .ast
        .imports
        .iter()
        .filter(|i| i.path.last().is_some_and(|last| moved.contains(&format!("{last}."))))
        .map(|i| format!("import {}\n", i.path.join(".")))
        .collect();
    let new_file = if imports.is_empty() { format!("{moved}\n") } else { format!("{imports}\n{moved}\n") };

    let mut edits: Edits = vec![(from, (end + 1).min(ctx.source.len()), String::new())];
    let symbol = analysis.index.at(ctx.file, name_span.start)?.symbol;
    // The module's test and benchmark files use it through the same import.
    let input = &analysis.loaded.input;
    let companion = |file: u32| {
        let found = input.modules.iter().position(|m| m.file == file);
        let parent = found.and_then(|index| ray_check::parent_of(input, index));
        parent.is_some_and(|p| input.modules[p].file == ctx.file)
    };
    let mut others: BTreeMap<u32, Edits> = BTreeMap::new();
    for o in analysis.index.uses(symbol) {
        let at = o.span.start as usize;
        let prefix = (at, at, format!("{file_name}."));
        if o.is_definition {
        } else if o.span.file == ctx.file && !(from..end).contains(&at) {
            edits.push(prefix);
        } else if companion(o.span.file) {
            others.entry(o.span.file).or_default().push(prefix);
        }
    }
    let line = add_import(ctx.source, &format!("{}.{file_name}", ray_check::OWN_PREFIX));
    let import_at = text::offset(ctx.source, line.range.start);
    edits.push((import_at, import_at, line.new_text));

    let path = analysis.paths[ctx.file as usize].clone()?;
    let mut changes = vec![(path, apply(ctx.source, &edits)), (target.clone(), new_file.clone())];
    for (&file, edits) in &others {
        changes.push((analysis.paths[file as usize].clone()?, apply(analysis.source(file), edits)));
    }
    let after = ctx.workspace.what_if(&changes).ok()?;
    if errors(&after) > errors(analysis) {
        return None;
    }
    let created = Url::from_file_path(&target).ok()?;
    let mut operations = vec![
        DocumentChangeOperation::Op(ResourceOp::Create(CreateFile {
            uri: created.clone(),
            options: None,
            annotation_id: None,
        })),
        DocumentChangeOperation::Edit(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier { uri: created, version: None },
            edits: vec![OneOf::Left(TextEdit { range: Range::default(), new_text: new_file })],
        }),
        DocumentChangeOperation::Edit(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier { uri: uri.clone(), version: None },
            edits: to_lsp(ctx.source, &edits).into_iter().map(OneOf::Left).collect(),
        }),
    ];
    for (file, edits) in others {
        let edits = to_lsp(analysis.source(file), &edits).into_iter().map(OneOf::Left).collect();
        operations.push(DocumentChangeOperation::Edit(TextDocumentEdit {
            text_document: OptionalVersionedTextDocumentIdentifier { uri: analysis.uri(file)?, version: None },
            edits,
        }));
    }
    Some(CodeAction {
        title: format!("Move `{name}` to source/{file_name}.ray"),
        kind: Some(CodeActionKind::new("refactor.move")),
        edit: Some(WorkspaceEdit {
            changes: None::<HashMap<Url, Vec<TextEdit>>>,
            document_changes: Some(DocumentChanges::Operations(operations)),
            change_annotations: None,
        }),
        ..Default::default()
    })
}

pub fn all(
    workspace: &mut Workspace,
    analysis: &Analysis,
    file: u32,
    source: &str,
    uri: &Url,
    range: Range,
) -> Vec<CodeAction> {
    let mut start = text::offset(source, range.start);
    let mut end = text::offset(source, range.end);
    let selected = &source[start..end];
    start += selected.len() - selected.trim_start().len();
    end -= selected.len() - selected.trim_end().len();
    let mut ctx = Ctx { workspace, analysis, file, source };
    let mut found = Vec::new();
    if start < end {
        let extract = CodeActionKind::REFACTOR_EXTRACT;
        found.extend(extract_variable(&mut ctx, start, end).map(|f| (f, extract.clone())));
        found.extend(extract_constant(&mut ctx, start, end).map(|f| (f, extract.clone())));
        // Only a selection of whole statements.
        let whole = source[line_start(source, start)..start].trim().is_empty()
            && source[end..].split('\n').next().is_some_and(|rest| rest.trim().is_empty());
        if whole {
            found.extend(extract_function(&mut ctx, start, end).map(|f| (f, extract)));
        }
    }
    found.extend(inline_variable(&mut ctx, start).map(|f| (f, CodeActionKind::REFACTOR_INLINE)));
    for write in [annotate_type, fill_arguments, create_function] {
        found.extend(write(&mut ctx, start, end).map(|f| (f, CodeActionKind::REFACTOR_REWRITE)));
    }
    let mut out: Vec<CodeAction> =
        found.into_iter().map(|((title, edits), kind)| action(title, kind, uri, to_lsp(source, &edits))).collect();
    out.extend(move_to_file(&mut ctx, start, uri));
    out
}
