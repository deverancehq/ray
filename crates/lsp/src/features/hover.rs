use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;

pub fn hover(workspace: &mut Workspace, params: HoverParams) -> Result<Option<Hover>, String> {
    let position = params.text_document_position_params;
    let (analysis, file, source) = workspace.at(&position.text_document.uri)?;
    let offset = text::offset(&source, position.position) as u32;
    let Some(found) = analysis.index.at(file, offset) else { return Ok(None) };
    let symbol = &analysis.index.symbols[found.symbol];
    let mut value = format!("```rose\n{}\n```", symbol.detail);
    if let Some(documentation) = &symbol.documentation {
        value.push_str(&format!("\n\n{documentation}"));
    }
    if let Some(span) = symbol.type_definition {
        if let Some(uri) = analysis.uri(span.file) {
            let line = analysis.range(span).start.line + 1;
            let name = &analysis.source(span.file)[span.start as usize..span.end as usize];
            value.push_str(&format!("\n\n[Go to `{name}`]({uri}#L{line})"));
        }
    }
    Ok(Some(Hover {
        contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value }),
        range: Some(analysis.range(found.span)),
    }))
}
