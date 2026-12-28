pub mod actions;
pub mod completion;
pub mod diagnostics;
pub mod format;
pub mod hierarchy;
pub mod hints;
pub mod hover;
pub mod lens;
pub mod navigation;
pub mod refactor;
pub mod rename;
pub mod signature;
pub mod structure;
pub mod tokens;

/// `///` text as editors show it. Examples without a language are Rose, as the
/// compiler reads them.
pub fn markdown(documentation: &str) -> String {
    let mut inside = false;
    let lines = documentation.lines().map(|line| {
        let fence = line.trim_start().starts_with("```");
        let bare = fence && !inside && line.trim() == "```";
        inside ^= fence;
        if bare {
            format!("{line}rose")
        } else {
            line.to_string()
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub fn documented(documentation: &str) -> lsp_types::Documentation {
    let value = markdown(documentation);
    lsp_types::Documentation::MarkupContent(lsp_types::MarkupContent { kind: lsp_types::MarkupKind::Markdown, value })
}

fn field_docs(fields: &[rose_syntax::ast::Field]) -> Vec<(&str, &str)> {
    fields.iter().filter_map(|f| Some((f.name.as_str(), f.doc.as_deref()?))).collect()
}

/// The `///` text of each parameter or field of what is declared at `at`.
pub fn member_docs(analysis: &crate::analysis::Analysis, at: rose_source::Span) -> Vec<(&str, &str)> {
    use rose_syntax::ast::{ItemKind, TypeDef};
    let items = analysis.module_of(at.file).map(|m| m.ast.items.as_slice()).unwrap_or_default();
    for item in items {
        match &item.kind {
            ItemKind::Function(f) if f.name_span == at => {
                return f.params.iter().filter_map(|p| Some((p.name.as_str(), p.doc.as_deref()?))).collect();
            }
            ItemKind::Type(t) => match &t.def {
                TypeDef::Record(fields) if t.name_span == at => return field_docs(fields),
                TypeDef::Union(variants) => {
                    if let Some(variant) = variants.iter().find(|v| v.span == at) {
                        return field_docs(&variant.fields);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    Vec::new()
}
