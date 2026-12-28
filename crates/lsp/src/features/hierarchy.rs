//! Who calls a function, and what it calls.
use crate::analysis::Analysis;
use crate::features::navigation::symbol_at;
use crate::workspace::Workspace;
use lsp_types::*;
use rose_check::index::SymbolKind as Kind;
use rose_source::Span;
use rose_syntax::ast::ItemKind;

fn item(analysis: &Analysis, symbol: usize) -> Option<CallHierarchyItem> {
    let found = &analysis.index.symbols[symbol];
    let at = found.definition.filter(|_| found.kind == Kind::Function)?;
    Some(CallHierarchyItem {
        name: found.name.clone(),
        kind: SymbolKind::FUNCTION,
        tags: None,
        detail: Some(found.detail.clone()),
        uri: analysis.uri(at.file)?,
        range: analysis.range(at),
        selection_range: analysis.range(at),
        data: None,
    })
}

/// Every function body of the project: its symbol and the span it covers.
fn bodies(analysis: &Analysis) -> Vec<(usize, Span)> {
    analysis
        .loaded
        .input
        .modules
        .iter()
        .flat_map(|m| &m.ast.items)
        .filter_map(|i| match &i.kind {
            ItemKind::Function(f) => Some((analysis.index.find(f.name_span, Kind::Function)?, i.span)),
            _ => None,
        })
        .collect()
}

fn contains(outer: Span, inner: Span) -> bool {
    outer.file == inner.file && outer.start <= inner.start && inner.end <= outer.end
}

pub fn prepare(
    workspace: &mut Workspace,
    params: CallHierarchyPrepareParams,
) -> Result<Option<Vec<CallHierarchyItem>>, String> {
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position_params)? else {
        return Ok(None);
    };
    Ok(item(&analysis, symbol).map(|i| vec![i]))
}

/// The symbol an item of the hierarchy stands for.
fn of(workspace: &mut Workspace, item: &CallHierarchyItem) -> Result<Option<(std::rc::Rc<Analysis>, usize)>, String> {
    let position = TextDocumentPositionParams {
        text_document: TextDocumentIdentifier { uri: item.uri.clone() },
        position: item.selection_range.start,
    };
    Ok(symbol_at(workspace, &position)?.map(|(a, _, s)| (a, s)))
}

pub fn incoming(
    workspace: &mut Workspace,
    params: CallHierarchyIncomingCallsParams,
) -> Result<Vec<CallHierarchyIncomingCall>, String> {
    let Some((analysis, symbol)) = of(workspace, &params.item)? else { return Ok(Vec::new()) };
    let uses = analysis.index.uses(symbol);
    Ok(bodies(&analysis)
        .into_iter()
        .filter_map(|(caller, body)| {
            let ranges: Vec<Range> = uses
                .iter()
                .filter(|o| !o.is_definition && contains(body, o.span))
                .map(|o| analysis.range(o.span))
                .collect();
            if ranges.is_empty() {
                return None;
            }
            Some(CallHierarchyIncomingCall { from: item(&analysis, caller)?, from_ranges: ranges })
        })
        .collect())
}

pub fn outgoing(
    workspace: &mut Workspace,
    params: CallHierarchyOutgoingCallsParams,
) -> Result<Vec<CallHierarchyOutgoingCall>, String> {
    let Some((analysis, symbol)) = of(workspace, &params.item)? else { return Ok(Vec::new()) };
    let Some((_, body)) = bodies(&analysis).into_iter().find(|b| b.0 == symbol) else { return Ok(Vec::new()) };
    let mut found: Vec<(usize, Vec<Range>)> = Vec::new();
    for o in analysis.index.occurrences.iter().filter(|o| !o.is_definition && contains(body, o.span)) {
        if analysis.index.symbols[o.symbol].kind != Kind::Function {
            continue;
        }
        let range = analysis.range(o.span);
        match found.iter_mut().find(|f| f.0 == o.symbol) {
            Some(entry) if !entry.1.contains(&range) => entry.1.push(range),
            Some(_) => {}
            None => found.push((o.symbol, vec![range])),
        }
    }
    Ok(found
        .into_iter()
        .filter_map(|(callee, from_ranges)| {
            Some(CallHierarchyOutgoingCall { to: item(&analysis, callee)?, from_ranges })
        })
        .collect())
}
