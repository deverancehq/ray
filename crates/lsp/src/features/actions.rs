//! Quick fixes, "fix all", organising imports and the refactorings.
use crate::analysis::Analysis;
use crate::features::completion::add_import;
use crate::features::{diagnostics, refactor};
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use ray_source::Remedy;
use std::collections::HashMap;

pub fn action(title: impl Into<String>, kind: CodeActionKind, uri: &Url, edits: Vec<TextEdit>) -> CodeAction {
    CodeAction {
        title: title.into(),
        kind: Some(kind),
        edit: Some(WorkspaceEdit { changes: Some(HashMap::from([(uri.clone(), edits)])), ..Default::default() }),
        ..Default::default()
    }
}

fn replace(source: &str, start: u32, end: u32, new: &str) -> TextEdit {
    TextEdit { range: text::range(source, start as usize, end as usize), new_text: new.to_string() }
}

/// What the user sees in the menu for a fix.
fn title(d: &ray_source::Diagnostic) -> String {
    match &d.help {
        Some(help) => help.chars().take(80).collect(),
        None => format!("Fix: {}", d.message),
    }
}

/// The arms an incomplete `match` asks for, written before its closing brace.
fn missing_arms(source: &str, d: &ray_source::Diagnostic) -> Option<TextEdit> {
    if d.code != "match" || !d.message.starts_with("incomplete `match`") {
        return None;
    }
    // The help lists the patterns between backticks.
    let arms: Vec<&str> = d
        .help
        .as_ref()?
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|a| a.ends_with("=> ...") && !a.starts_with('_'))
        .collect();
    let open = d.span.start as usize + source[d.span.start as usize..].find('{')?;
    let mut depth = 0;
    let close = source[open..].char_indices().find_map(|(i, c)| {
        depth += match c {
            '{' => 1,
            '}' => -1,
            _ => 0,
        };
        (depth == 0).then_some(open + i)
    })?;
    let line = source[..close].rfind('\n').map_or(0, |i| i + 1);
    let indent = &source[line..close];
    let new: String = arms.iter().map(|a| format!("{indent}  {}{{}}\n", a.trim_end_matches("..."))).collect();
    (!arms.is_empty()).then(|| TextEdit { range: text::range(source, line, line), new_text: new })
}

/// Whether the code between the offsets is a whole value by itself, so that
/// nothing around it could take part of it.
fn alone(source: &str, start: usize, end: usize) -> bool {
    let before = source[..start].trim_end_matches(' ');
    let after = source[end..].trim_start_matches(' ');
    (before.ends_with(['(', ',', '=', ':', '[', '\n']) || before.ends_with("return"))
        && (after.is_empty() || after.starts_with([')', ',', ']', '}', '\n']) || after.starts_with("//"))
}

/// The title and the edit of a remedy, where it can be written as it is.
fn solve(source: &str, file: u32, remedy: &Remedy) -> Option<(String, TextEdit)> {
    let span = match remedy {
        Remedy::Default { span, .. } | Remedy::Match { span, .. } | Remedy::Wrap { span, .. } => *span,
    };
    if span.file != file {
        return None;
    }
    let (start, end) = (span.start as usize, span.end as usize);
    let written = source.get(start..end)?;
    match remedy {
        Remedy::Default { value, .. } => {
            let new = format!("{written} or {value}");
            let new = if alone(source, start, end) { new } else { format!("({new})") };
            let title = format!("Use `{value}` when it is `none`");
            Some((title, replace(source, span.start, span.end, &new)))
        }
        Remedy::Match { ty, .. } => {
            let line = source[..start].rfind('\n').map_or(0, |i| i + 1);
            let stop = source[end..].find('\n').map_or(source.len(), |i| end + i);
            let statement = &source[line..stop];
            let code = statement.trim_start();
            let indent = &statement[..statement.len() - code.len()];
            // Only a variable, in a call on a line of its own: what a line
            // declares or returns could not be moved into an arm.
            let name = written.chars().all(|c| c.is_alphanumeric() || c == '_') && !written.is_empty();
            let balanced = |open: char, close: char| code.matches(open).count() == code.matches(close).count();
            let call = code.ends_with(')') && !code.contains(" = ") && !code.starts_with("return ");
            if !name || !call || !balanced('(', ')') || !balanced('{', '}') {
                return None;
            }
            let found = if code.contains("found") { "present" } else { "found" };
            let (from, to) = (start - line - indent.len(), end - line - indent.len());
            let used = format!("{}{found}{}", &code[..from], &code[to..]);
            let new = format!(
                "{indent}match {written} {{\n{indent}  {found}: {ty} => {used}\n{indent}  none => {{}}\n{indent}}}"
            );
            let edit = replace(source, line as u32, stop as u32, &new);
            Some(("Handle `none` with `match`".into(), edit))
        }
        Remedy::Wrap { before, after, .. } => {
            // A part of a larger expression would stay wrong inside a text.
            let plain = alone(source, start, end) && !written.contains(['"', '\n']);
            let title = "Write it inside a text".to_string();
            plain.then(|| (title, replace(source, span.start, span.end, &format!("{before}{written}{after}"))))
        }
    }
}

fn quick_fixes(analysis: &Analysis, file: u32, source: &str, uri: &Url, range: Range) -> Vec<CodeAction> {
    let from = text::offset(source, range.start) as u32;
    let to = text::offset(source, range.end) as u32;
    let mut out = Vec::new();
    for d in analysis.diagnostics.iter().filter(|d| d.span.file == file && d.span.start <= to && from <= d.span.end) {
        let fixes = d.fix.iter().filter(|f| f.span.file == file);
        let mut found: Vec<(String, TextEdit, bool)> =
            fixes.map(|f| (title(d), replace(source, f.span.start, f.span.end, &f.replacement), f.safe)).collect();
        if let Some(edit) = missing_arms(source, d) {
            found.push(("Add the missing cases".into(), edit, true));
        }
        // A library used, or named, without its import.
        for (name, _) in ray_library::LIBRARIES.iter().skip(1) {
            let written = &source[d.span.start as usize..d.span.end as usize];
            let asked = d.help.as_ref().is_some_and(|h| h.contains(&format!("`import {name}`")));
            if asked || (d.code == "name" && written == *name) {
                found.push((format!("Add `import {name}`"), add_import(source, name), true));
            }
        }
        if let Some(named) = d.help.as_deref().and_then(named_import) {
            found.push((format!("Add `import {named}`"), add_import(source, &named), true));
        }
        for remedy in &d.remedies {
            found.extend(solve(source, file, remedy).map(|(title, edit)| (title, edit, false)));
        }
        for (title, edit, preferred) in found {
            let mut quick = action(title, CodeActionKind::QUICKFIX, uri, vec![edit]);
            quick.diagnostics = Some(vec![diagnostics::convert(analysis, d)]);
            quick.is_preferred = Some(preferred);
            out.push(quick);
        }
    }
    out
}

/// `path { name }`, when the help asks for a name to be imported.
fn named_import(help: &str) -> Option<String> {
    if let Some((name, path)) = help.strip_prefix("add `").and_then(|h| h.split_once("` to the braces of `import ")) {
        return Some(format!("{} {{ {name} }}", path.strip_suffix('`')?));
    }
    let last = help.strip_suffix('`')?.rsplit('`').next()?;
    last.strip_prefix("import ").filter(|import| import.ends_with('}')).map(String::from)
}

fn fix_all(analysis: &Analysis, file: u32, source: &str, uri: &Url) -> Option<CodeAction> {
    let mut fixes: Vec<_> = analysis
        .diagnostics
        .iter()
        .filter_map(|d| d.fix.as_ref())
        .filter(|f| f.safe && f.span.file == file)
        .map(|f| (f.span.start, f.span.end, f.replacement.as_str()))
        .collect();
    fixes.sort();
    fixes.dedup();
    // Overlapping changes cannot go together.
    let mut limit = 0;
    fixes.retain(|&(start, end, _)| {
        let keep = start >= limit;
        if keep {
            limit = end.max(start + 1);
        }
        keep
    });
    let edits: Vec<TextEdit> = fixes.iter().map(|&(s, e, new)| replace(source, s, e, new)).collect();
    (!edits.is_empty())
        .then(|| action("Fix all problems with a sure solution", CodeActionKind::SOURCE_FIX_ALL, uri, edits))
}

/// Sorted, without the unused ones: libraries, then this project.
fn organise_imports(analysis: &Analysis, file: u32, source: &str, uri: &Url) -> Option<CodeAction> {
    let module = analysis.module_of(file)?;
    let first = module.ast.imports.first()?.span.start as usize;
    let last = module.ast.imports.last()?.span.end as usize;
    let unused: Vec<u32> = analysis
        .diagnostics
        .iter()
        .filter(|d| d.code == "unused" && d.span.file == file)
        .map(|d| d.span.start)
        .collect();
    let mut names: Vec<String> = module
        .ast
        .imports
        .iter()
        .filter(|i| !unused.contains(&i.span.start))
        .filter_map(|i| {
            let path = i.path.join(".");
            if i.names.is_empty() {
                return Some(path);
            }
            let mut kept: Vec<&str> =
                i.names.iter().filter(|n| !unused.contains(&n.1.start)).map(|n| n.0.as_str()).collect();
            kept.sort_unstable();
            (!kept.is_empty()).then(|| format!("{path} {{ {} }}", kept.join(", ")))
        })
        .collect();
    let own = format!("{}.", ray_check::OWN_PREFIX);
    names.sort_by_key(|n| (n.starts_with(&own), n.clone()));
    names.dedup();
    let new: String = names.iter().map(|n| format!("import {n}")).collect::<Vec<_>>().join("\n");
    // Comments between imports would be lost: leave those files alone.
    let block = &source[first..last];
    if block == new || block.contains("//") {
        return None;
    }
    let edit = replace(source, first as u32, last as u32, &new);
    Some(action("Organise imports", CodeActionKind::SOURCE_ORGANIZE_IMPORTS, uri, vec![edit]))
}

pub fn actions(workspace: &mut Workspace, params: CodeActionParams) -> Result<Vec<CodeAction>, String> {
    let uri = params.text_document.uri;
    let (analysis, file, source) = workspace.at(&uri)?;
    if !analysis.editable(file) {
        return Ok(Vec::new());
    }
    let only = params.context.only.clone();
    let wanted = |kind: &CodeActionKind| {
        only.as_ref().is_none_or(|list| list.iter().any(|k| kind.as_str().starts_with(k.as_str())))
    };
    let mut out = quick_fixes(&analysis, file, &source, &uri, params.range);
    out.extend(fix_all(&analysis, file, &source, &uri));
    out.extend(organise_imports(&analysis, file, &source, &uri));
    if only.as_ref().is_none_or(|list| list.iter().any(|k| k.as_str().starts_with("refactor"))) {
        out.extend(refactor::all(workspace, &analysis, file, &source, &uri, params.range));
    }
    out.retain(|a| a.kind.as_ref().is_some_and(wanted));
    Ok(out)
}
