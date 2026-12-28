//! Types the author did not write, and names of positional arguments.
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;

pub fn hints(workspace: &mut Workspace, params: InlayHintParams) -> Result<Vec<InlayHint>, String> {
    let (analysis, file, source) = workspace.at(&params.text_document.uri)?;
    let from = text::offset(&source, params.range.start) as u32;
    let to = text::offset(&source, params.range.end) as u32;
    let visible = |at: u32| at >= from && at <= to;
    let hint = |offset: u32, label: String, kind| InlayHint {
        position: text::position(&source, offset as usize),
        label: InlayHintLabel::String(label),
        kind: Some(kind),
        text_edits: None,
        tooltip: None,
        padding_left: None,
        padding_right: Some(kind == InlayHintKind::PARAMETER),
        data: None,
    };
    let mut found: Vec<InlayHint> = analysis
        .index
        .type_hints
        .iter()
        .filter(|(span, _)| span.file == file && visible(span.end))
        .map(|(span, ty)| hint(span.end, format!(": {ty}"), InlayHintKind::TYPE))
        .collect();
    for call in analysis.index.calls.iter().filter(|c| c.span.file == file && c.parameters.len() > 1) {
        for (span, parameter, named) in &call.arguments {
            let name = call.parameters[*parameter].split(':').next().unwrap_or_default();
            // Saying what the argument already says helps nobody.
            let written = &source[span.start as usize..span.end as usize];
            if !named && visible(span.start) && written != name {
                found.push(hint(span.start, format!("{name}:"), InlayHintKind::PARAMETER));
            }
        }
    }
    found.sort_by_key(|h| (h.position.line, h.position.character));
    found.dedup_by_key(|h| (h.position.line, h.position.character));
    Ok(found)
}
