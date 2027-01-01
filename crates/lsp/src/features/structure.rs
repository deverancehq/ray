//! Outline, project symbols, folding and growing the selection.
use crate::analysis::Analysis;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use ray_check::index::SymbolKind as Kind;
use ray_source::Span;
use ray_syntax::ast::{ItemKind, TypeDef};

#[allow(deprecated)] // the protocol still requires the field
fn outline(
    analysis: &Analysis,
    name: &str,
    kind: SymbolKind,
    whole: Span,
    at: Span,
    children: Vec<DocumentSymbol>,
) -> DocumentSymbol {
    DocumentSymbol {
        name: name.to_string(),
        detail: None,
        kind,
        tags: None,
        deprecated: None,
        range: analysis.range(whole.to(at)),
        selection_range: analysis.range(at),
        children: (!children.is_empty()).then_some(children),
    }
}

pub fn document_symbols(
    workspace: &mut Workspace,
    params: DocumentSymbolParams,
) -> Result<DocumentSymbolResponse, String> {
    let (analysis, file, _) = workspace.at(&params.text_document.uri)?;
    let a = &analysis;
    let items = a.module_of(file).map(|m| m.ast.items.as_slice()).unwrap_or_default();
    let symbols = items
        .iter()
        .filter_map(|item| {
            let span = item.span;
            Some(match &item.kind {
                ItemKind::Function(f) => outline(a, &f.name, SymbolKind::FUNCTION, span, f.name_span, Vec::new()),
                ItemKind::Constant { name, name_span, .. } => {
                    outline(a, name, SymbolKind::CONSTANT, span, *name_span, Vec::new())
                }
                ItemKind::Test(f) if !f.name.starts_with(ray_check::EXAMPLE) => outline(
                    a,
                    f.name.trim_start_matches(ray_check::BENCHMARK),
                    SymbolKind::EVENT,
                    span,
                    f.name_span,
                    Vec::new(),
                ),
                ItemKind::Test(_) => return None,
                ItemKind::Type(t) => {
                    let (kind, children) = match &t.def {
                        TypeDef::Record(fields) => (
                            SymbolKind::STRUCT,
                            fields
                                .iter()
                                .map(|f| outline(a, &f.name, SymbolKind::FIELD, f.span, f.span, Vec::new()))
                                .collect(),
                        ),
                        TypeDef::Union(variants) => (
                            SymbolKind::ENUM,
                            variants
                                .iter()
                                .map(|v| outline(a, &v.name, SymbolKind::ENUM_MEMBER, v.span, v.span, Vec::new()))
                                .collect(),
                        ),
                        TypeDef::Interface(methods) => (
                            SymbolKind::INTERFACE,
                            methods
                                .iter()
                                .map(|m| outline(a, &m.name, SymbolKind::METHOD, m.span, m.name_span, Vec::new()))
                                .collect(),
                        ),
                        _ => (SymbolKind::CLASS, Vec::new()),
                    };
                    outline(a, &t.name, kind, span, t.name_span, children)
                }
            })
        })
        .collect();
    Ok(DocumentSymbolResponse::Nested(symbols))
}

#[allow(deprecated)]
pub fn workspace_symbols(
    workspace: &mut Workspace,
    params: WorkspaceSymbolParams,
) -> Result<Vec<SymbolInformation>, String> {
    let query = params.query.to_lowercase();
    let mut found: Vec<SymbolInformation> = Vec::new();
    for analysis in workspace.projects() {
        let mut add = |name: &str, kind, at: Span| {
            let matches = name.to_lowercase().contains(&query) && analysis.editable(at.file);
            if let Some(location) = matches.then(|| analysis.location(at)).flatten() {
                found.push(SymbolInformation {
                    name: name.to_string(),
                    kind,
                    tags: None,
                    deprecated: None,
                    location,
                    container_name: None,
                });
            }
        };
        for symbol in &analysis.index.symbols {
            let kind = match symbol.kind {
                Kind::Function => SymbolKind::FUNCTION,
                Kind::Type => SymbolKind::STRUCT,
                Kind::Variant => SymbolKind::ENUM_MEMBER,
                Kind::Constant => SymbolKind::CONSTANT,
                Kind::Field => SymbolKind::FIELD,
                _ => continue,
            };
            if let Some(at) = symbol.definition {
                add(&symbol.name, kind, at);
            }
        }
        for item in analysis.loaded.input.modules.iter().flat_map(|m| &m.ast.items) {
            match &item.kind {
                ItemKind::Test(f) if !f.name.starts_with(ray_check::EXAMPLE) => {
                    add(f.name.trim_start_matches(ray_check::BENCHMARK), SymbolKind::EVENT, f.name_span)
                }
                _ => {}
            }
        }
    }
    // Names that start with what was typed come first.
    found.sort_by_key(|s| {
        let at = (s.location.uri.clone(), s.location.range.start.line, s.location.range.start.character);
        (!s.name.to_lowercase().starts_with(&query), s.name.clone(), at)
    });
    Ok(found)
}

/// Matching brackets, as byte offsets, ignoring texts and comments.
fn brackets(source: &str) -> Vec<(usize, usize)> {
    let Ok((tokens, _)) = ray_syntax::lex(0, source, 0, source.len()) else { return Vec::new() };
    let (mut open, mut pairs) = (Vec::new(), Vec::new());
    for token in tokens {
        match token.kind {
            ray_syntax::TokenKind::Punct("{" | "(" | "[") => open.push(token.span.start as usize),
            ray_syntax::TokenKind::Punct("}" | ")" | "]") => {
                if let Some(start) = open.pop() {
                    pairs.push((start, token.span.end as usize));
                }
            }
            _ => {}
        }
    }
    pairs
}

pub fn folding(workspace: &mut Workspace, params: FoldingRangeParams) -> Result<Vec<FoldingRange>, String> {
    let (_, _, source) = workspace.at(&params.text_document.uri)?;
    let fold = |start: u32, end: u32, kind| FoldingRange {
        start_line: start,
        end_line: end,
        start_character: None,
        end_character: None,
        kind,
        collapsed_text: None,
    };
    let mut out: Vec<FoldingRange> = brackets(&source)
        .into_iter()
        .filter_map(|(s, e)| {
            let (start, end) = (text::position(&source, s).line, text::position(&source, e).line);
            (end > start + 1).then(|| fold(start, end - 1, None))
        })
        .collect();
    // Runs of imports and of comment lines.
    let lines: Vec<&str> = source.lines().collect();
    for (prefix, kind) in [("import ", FoldingRangeKind::Imports), ("//", FoldingRangeKind::Comment)] {
        let mut start = None;
        for i in 0..=lines.len() {
            let inside = lines.get(i).is_some_and(|l| l.trim_start().starts_with(prefix));
            match (start, inside) {
                (None, true) => start = Some(i),
                (Some(s), false) => {
                    if i - s > 1 {
                        out.push(fold(s as u32, i as u32 - 1, Some(kind.clone())));
                    }
                    start = None;
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// Word, then each enclosing bracket, its line and the whole file.
pub fn selection(workspace: &mut Workspace, params: SelectionRangeParams) -> Result<Vec<SelectionRange>, String> {
    let (_, _, source) = workspace.at(&params.text_document.uri)?;
    let pairs = brackets(&source);
    Ok(params
        .positions
        .into_iter()
        .map(|position| {
            let at = text::offset(&source, position);
            let mut spans = vec![text::word_at(&source, at), (0, source.len())];
            for &(s, e) in &pairs {
                if s < at && at < e {
                    spans.push((s + 1, e - 1));
                    spans.push((s, e));
                }
            }
            let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
            let end = source[at..].find('\n').map_or(source.len(), |i| at + i);
            spans.push((start, end));
            // Each step must contain the one before it.
            spans.sort_by_key(|&(s, e)| e - s);
            let mut chain: Vec<(usize, usize)> = Vec::new();
            for (s, e) in spans {
                if chain.last().is_none_or(|&(cs, ce)| s <= cs && e >= ce && (s, e) != (cs, ce)) && s <= at && at <= e {
                    chain.push((s, e));
                }
            }
            let mut result: Option<SelectionRange> = None;
            for (s, e) in chain.into_iter().rev() {
                result = Some(SelectionRange { range: text::range(&source, s, e), parent: result.map(Box::new) });
            }
            result.unwrap_or(SelectionRange { range: Range::new(position, position), parent: None })
        })
        .collect())
}
