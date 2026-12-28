use crate::features::member_docs;
use rose_check::index::SymbolKind;
use crate::builtins;
use crate::features::markdown;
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
    let documentation = symbol.documentation.clone();
    let builtin = || symbol.definition.is_none().then(|| builtins::documentation(&symbol.detail)).flatten();
    if let Some(documentation) = documentation.or_else(builtin) {
        value.push_str(&format!("\n\n{}", markdown(&documentation)));
    }
    // Each documented argument of a function, under what it does.
    if let Some(at) = symbol.definition.filter(|_| symbol.kind == SymbolKind::Function) {
        let listed: Vec<String> = member_docs(&analysis, at)
            .iter()
            .map(|(name, doc)| format!("- `{name}`: {}", doc.replace('\n', " ")))
            .collect();
        if !listed.is_empty() {
            value.push_str(&format!("\n\n{}", listed.join("\n")));
        }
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
