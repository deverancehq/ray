//! Quick fixes, "fix all", organising imports and the refactorings.
use crate::analysis::Analysis;
use crate::features::completion::add_import;
use crate::features::{diagnostics, refactor};
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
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
fn title(d: &rose_source::Diagnostic) -> String {
    match &d.help {
        Some(help) => help.chars().take(80).collect(),
        None => format!("Fix: {}", d.message),
    }
}

/// The arms an incomplete `match` asks for, written before its closing brace.
fn missing_arms(source: &str, d: &rose_source::Diagnostic) -> Option<TextEdit> {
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
        for (name, _) in rose_library::LIBRARIES.iter().skip(1) {
            let written = &source[d.span.start as usize..d.span.end as usize];
            let asked = d.help.as_ref().is_some_and(|h| h.contains(&format!("`import {name}`")));
            if asked || (d.code == "name" && written == *name) {
                found.push((format!("Add `import {name}`"), add_import(source, name), true));
            }
        }
        let named = d.help.as_ref().and_then(|h| h.strip_prefix("write `import ")?.strip_suffix('`'));
        if let Some(named) = named.filter(|n| n.ends_with('}')) {
            found.push((format!("Add `import {named}`"), add_import(source, named), true));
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
    let own = format!("{}.", rose_check::OWN_PREFIX);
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
