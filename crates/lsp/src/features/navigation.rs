use crate::analysis::Analysis;
use crate::builtins;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use std::rc::Rc;

/// The symbol under the cursor.
pub fn symbol_at(
    workspace: &mut Workspace,
    position: &TextDocumentPositionParams,
) -> Result<Option<(Rc<Analysis>, u32, usize)>, String> {
    let (analysis, file, source) = workspace.at(&position.text_document.uri)?;
    let offset = text::offset(&source, position.position) as u32;
    let found = analysis.index.at(file, offset).map(|o| o.symbol);
    Ok(found.map(|symbol| (analysis, file, symbol)))
}

pub fn definition(workspace: &mut Workspace, params: GotoDefinitionParams) -> Result<Option<Location>, String> {
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position_params)? else {
        return Ok(None);
    };
    let symbol = &analysis.index.symbols[symbol];
    Ok(match symbol.definition {
        Some(span) => analysis.location(span),
        None => builtins::location(&symbol.detail),
    })
}

pub fn type_definition(workspace: &mut Workspace, params: GotoDefinitionParams) -> Result<Option<Location>, String> {
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position_params)? else {
        return Ok(None);
    };
    Ok(analysis.index.symbols[symbol].type_definition.and_then(|span| analysis.location(span)))
}

/// The types that are an interface, or the functions that answer to one of its
/// methods.
pub fn implementation(workspace: &mut Workspace, params: GotoDefinitionParams) -> Result<Vec<Location>, String> {
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position_params)? else {
        return Ok(Vec::new());
    };
    let index = &analysis.index;
    let types = index.implements.iter().filter(|p| p.1 == symbol).map(|p| p.0);
    let functions = index.related.iter().filter(|p| p.0 == symbol).map(|p| p.1);
    let mut spans: Vec<_> = types.chain(functions).filter_map(|s| index.symbols[s].definition).collect();
    spans.sort_by_key(|s| (s.file, s.start));
    spans.dedup();
    Ok(spans.into_iter().filter_map(|s| analysis.location(s)).collect())
}

pub fn references(workspace: &mut Workspace, params: ReferenceParams) -> Result<Vec<Location>, String> {
    let Some((analysis, _, symbol)) = symbol_at(workspace, &params.text_document_position)? else {
        return Ok(Vec::new());
    };
    let declarations = params.context.include_declaration;
    Ok(analysis
        .index
        .uses(symbol)
        .into_iter()
        .filter(|o| declarations || !o.is_definition)
        .filter_map(|o| analysis.location(o.span))
        .collect())
}

pub fn highlights(
    workspace: &mut Workspace,
    params: DocumentHighlightParams,
) -> Result<Vec<DocumentHighlight>, String> {
    let Some((analysis, file, symbol)) = symbol_at(workspace, &params.text_document_position_params)? else {
        return Ok(Vec::new());
    };
    Ok(analysis
        .index
        .uses(symbol)
        .into_iter()
        .filter(|o| o.span.file == file)
        .map(|o| DocumentHighlight {
            range: analysis.range(o.span),
            kind: Some(if o.is_definition { DocumentHighlightKind::WRITE } else { DocumentHighlightKind::READ }),
        })
        .collect())
}
