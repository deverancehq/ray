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
