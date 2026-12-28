//! Renaming, checked: a rename that would break the program is refused.
use crate::analysis::Analysis;
use crate::features::navigation::symbol_at;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use rose_check::index::SymbolKind;
use std::collections::HashMap;
use std::path::PathBuf;

fn renameable(analysis: &Analysis, symbol: usize) -> Result<(), String> {
    let found = &analysis.index.symbols[symbol];
    if found.kind == SymbolKind::Module {
        return Err("rename the file to rename a module".into());
    }
    match found.definition {
        Some(span) if analysis.editable(span.file) => Ok(()),
        _ => Err(format!("`{}` belongs to a library", found.name)),
    }
}

pub fn prepare(
    workspace: &mut Workspace,
    params: TextDocumentPositionParams,
) -> Result<Option<PrepareRenameResponse>, String> {
    let Some((analysis, file, symbol)) = symbol_at(workspace, &params)? else { return Ok(None) };
    renameable(&analysis, symbol)?;
    let offset = text::offset(analysis.source(file), params.position) as u32;
    Ok(analysis.index.at(file, offset).map(|o| PrepareRenameResponse::Range(analysis.range(o.span))))
}

const KEYWORDS: &[&str] = &[
    "type", "function", "fails", "uses", "return", "fail", "try", "or", "match", "if", "else", "for", "in", "while",
    "break", "continue", "mutable", "import", "public", "test", "expect", "parallel", "true", "false", "none",
];

pub fn rename(workspace: &mut Workspace, params: RenameParams) -> Result<Option<WorkspaceEdit>, String> {
    let new = params.new_name;
    let valid = !KEYWORDS.contains(&new.as_str())
        && new.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && new.chars().all(text::is_word);
    if !valid {
        return Err(format!("`{new}` is not a valid name"));
    }
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position)? else { return Ok(None) };
    renameable(&analysis, symbol)?;
    let old = analysis.index.symbols[symbol].name.clone();

    let mut spans: HashMap<u32, Vec<(usize, usize)>> = HashMap::new();
    for o in analysis.index.uses(symbol) {
        let written = &analysis.source(o.span.file)[o.span.start as usize..o.span.end as usize];
        // Some occurrences cover more than the name; change only the name.
        if let Some(at) = written.rfind(&old).filter(|_| analysis.editable(o.span.file)) {
            let start = o.span.start as usize + at;
            spans.entry(o.span.file).or_default().push((start, start + old.len()));
        }
    }

    let mut changes = HashMap::new();
    let mut results: Vec<(PathBuf, String)> = Vec::new();
    for (file, mut list) in spans {
        list.sort_unstable();
        list.dedup();
        let source = analysis.source(file);
        let mut result = source.to_string();
        for &(start, end) in list.iter().rev() {
            result.replace_range(start..end, &new);
        }
        let edits = list.iter().map(|&(s, e)| TextEdit { range: text::range(source, s, e), new_text: new.clone() });
        if let (Some(uri), Some(path)) = (analysis.uri(file), analysis.paths[file as usize].clone()) {
            changes.insert(uri, edits.collect());
            results.push((path, result));
        }
    }
    if results.is_empty() {
        return Ok(None);
    }
    let after = workspace.what_if(&results)?;
    if after.diagnostics.len() > analysis.diagnostics.len() {
        let why = after.diagnostics.iter().find(|d| !analysis.diagnostics.iter().any(|o| o.message == d.message));
        let why = why.map_or_else(|| "it would not compile".to_string(), |d| d.message.clone());
        return Err(format!("cannot rename to `{new}`: {why}"));
    }
    Ok(Some(WorkspaceEdit { changes: Some(changes), ..Default::default() }))
}

/// The dotted name of a file below `source/`.
fn module_name(analysis: &Analysis, path: &std::path::Path) -> Option<Vec<String>> {
    let relative = path.strip_prefix(analysis.root.join("source")).ok()?.with_extension("");
    Some(relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect())
}

/// Moving a file changes the name it is imported and used by.
pub fn files(workspace: &mut Workspace, params: RenameFilesParams) -> Result<Option<WorkspaceEdit>, String> {
    let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
    for moved in params.files {
        let (Ok(old), Ok(new)) = (Url::parse(&moved.old_uri), Url::parse(&moved.new_uri)) else { continue };
        let (Ok(old), Ok(new)) = (old.to_file_path(), new.to_file_path()) else { continue };
        let analysis = workspace.analysis(&old)?;
        let (Some(from), Some(to)) = (module_name(&analysis, &old), module_name(&analysis, &new)) else { continue };
        let (Some(last), Some(next)) = (from.last(), to.last()) else { continue };
        let imported = format!("app.{}", from.join("."));
        for module in &analysis.loaded.input.modules {
            if !analysis.editable(module.file) || !module.ast.imports.iter().any(|i| i.path.join(".") == imported) {
                continue;
            }
            let source = analysis.source(module.file);
            let mut edits = Vec::new();
            for import in module.ast.imports.iter().filter(|i| i.path.join(".") == imported) {
                let (start, end) = (import.span.start as usize, import.span.end as usize);
                edits.push(TextEdit { range: text::range(source, start, end), new_text: format!("import app.{}", to.join(".")) });
            }
            // `old.name` becomes `new.name`.
            for (at, _) in source.match_indices(&format!("{last}.")) {
                let alone = !source[..at].ends_with(|c: char| text::is_word(c) || c == '.');
                if alone && last != next {
                    edits.push(TextEdit { range: text::range(source, at, at + last.len()), new_text: next.clone() });
                }
            }
            if let Some(uri) = analysis.uri(module.file) {
                changes.entry(uri).or_default().extend(edits);
            }
        }
    }
    Ok((!changes.is_empty()).then(|| WorkspaceEdit { changes: Some(changes), ..Default::default() }))
}
