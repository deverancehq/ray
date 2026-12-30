use crate::builtins;
use crate::features::completion::patched;
use crate::features::member_docs;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;

pub fn help(workspace: &mut Workspace, params: SignatureHelpParams) -> Result<Option<SignatureHelp>, String> {
    let position = params.text_document_position_params;
    let path = position.text_document.uri.to_file_path().map_err(|()| "not a file")?;
    let (_, _, source) = workspace.at(&position.text_document.uri)?;
    let offset = text::offset(&source, position.position);
    // The call is usually half written: complete it before looking.
    let (changed, cursor) = patched(&source, offset);
    let analysis = workspace.probe(&path, changed)?;
    let Some(file) = analysis.file(&path) else { return Ok(None) };
    let around = |start: u32, end: u32| start < cursor as u32 && cursor as u32 <= end;
    let call = analysis
        .index
        .calls
        .iter()
        .filter(|c| c.span.file == file && around(c.span.start, c.span.end))
        .min_by_key(|c| c.span.end - c.span.start);
    let Some(call) = call else { return Ok(None) };
    let active = call
        .arguments
        .iter()
        .find(|(span, ..)| span.start <= cursor as u32 && cursor as u32 <= span.end)
        .map_or(call.arguments.len(), |(_, parameter, _)| *parameter);
    // The name before the parenthesis says what is called.
    let written = &analysis.source(file)[call.span.start as usize..call.span.end as usize];
    let callee = written.find('(').and_then(|paren| analysis.index.at(file, call.span.start + paren as u32));
    let documentation = callee.and_then(|o| {
        let symbol = &analysis.index.symbols[o.symbol];
        let own = symbol.documentation.clone();
        own.or_else(|| symbol.definition.is_none().then(|| builtins::documentation(&symbol.detail)).flatten())
    });
    let definition = callee.and_then(|o| analysis.index.symbols[o.symbol].definition);
    let members = definition.map(|at| member_docs(&analysis, at)).unwrap_or_default();
    Ok(Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label: call.label.clone(),
            documentation: documentation.as_deref().map(crate::features::documented),
            parameters: Some(
                call.parameters
                    .iter()
                    .map(|p| {
                        let name = p.split(':').next().unwrap_or_default();
                        let documentation =
                            members.iter().find(|m| m.0 == name).map(|m| crate::features::documented(m.1));
                        ParameterInformation { label: ParameterLabel::Simple(p.clone()), documentation }
                    })
                    .collect(),
            ),
            active_parameter: Some(active as u32),
        }],
        active_signature: Some(0),
        active_parameter: Some(active as u32),
    }))
}
