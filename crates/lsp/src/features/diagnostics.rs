use crate::analysis::Analysis;
use crate::workspace::Workspace;
use lsp_types::*;

pub fn convert(analysis: &Analysis, d: &ray_source::Diagnostic) -> Diagnostic {
    let mut message = d.message.clone();
    for note in &d.notes {
        message.push_str(&format!("\nnote: {note}"));
    }
    if let Some(help) = &d.help {
        message.push_str(&format!("\nhelp: {help}"));
    }
    let related = d
        .secondary
        .iter()
        .filter_map(|l| {
            Some(DiagnosticRelatedInformation { location: analysis.location(l.span)?, message: l.text.clone() })
        })
        .collect::<Vec<_>>();
    Diagnostic {
        range: analysis.range(d.span),
        severity: Some(match d.severity {
            ray_source::Severity::Error => DiagnosticSeverity::ERROR,
            ray_source::Severity::Warning => DiagnosticSeverity::WARNING,
        }),
        code: Some(NumberOrString::String(d.code.into())),
        source: Some("rayline".into()),
        message,
        related_information: (!related.is_empty()).then_some(related),
        // Editors fade out what is not used.
        tags: (d.code == "unused").then(|| vec![DiagnosticTag::UNNECESSARY]),
        ..Default::default()
    }
}

/// Every file of the project that can be changed, with its problems; an empty
/// list clears what was there.
pub fn publish(workspace: &mut Workspace, uri: &Url) -> Vec<PublishDiagnosticsParams> {
    if uri.to_file_path().is_ok_and(|p| crate::builtins::is(&p)) {
        return Vec::new();
    }
    let analysis = match workspace.at(uri) {
        Ok((analysis, ..)) => analysis,
        Err(message) => {
            // Something stops the whole project, such as a broken manifest.
            let diagnostic = Diagnostic { severity: Some(DiagnosticSeverity::ERROR), message, ..Default::default() };
            return vec![PublishDiagnosticsParams { uri: uri.clone(), diagnostics: vec![diagnostic], version: None }];
        }
    };
    (0..analysis.loaded.map.len() as u32)
        .filter(|&file| analysis.editable(file))
        .filter_map(|file| {
            let diagnostics =
                analysis.diagnostics.iter().filter(|d| d.span.file == file).map(|d| convert(&analysis, d)).collect();
            Some(PublishDiagnosticsParams { uri: analysis.uri(file)?, diagnostics, version: None })
        })
        .collect()
}
