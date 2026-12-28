use crate::{Diagnostic, Severity, SourceMap};
use std::fmt::Write;

fn severity(d: &Diagnostic) -> &'static str {
    match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

pub fn render_human(map: &SourceMap, diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    for d in diagnostics {
        let (line, column) = map.position(d.span);
        let path = map.file(d.span.file).path.display();
        let text = map.line_text(d.span.file, line);
        let width = (map.snippet(d.span).lines().next().unwrap_or("").chars().count()).max(1);
        let _ = writeln!(out, "{}[{}]: {}", severity(d), d.code, d.message);
        let _ = writeln!(out, "  --> {path}:{line}:{column}");
        let _ = writeln!(out, "{line:>5} | {text}");
        let _ = writeln!(out, "      | {}{}", " ".repeat(column - 1), "^".repeat(width));
        if let Some(help) = &d.help {
            let _ = writeln!(out, "  help: {help}");
        }
    }
    out
}

pub fn render_json(map: &SourceMap, diagnostics: &[Diagnostic]) -> String {
    let items: Vec<_> = diagnostics
        .iter()
        .map(|d| {
            let (line, column) = map.position(d.span);
            let fix = d.fix.as_ref().map(|f| {
                serde_json::json!({
                    "file": map.file(f.span.file).path,
                    "start": f.span.start,
                    "end": f.span.end,
                    "replacement": f.replacement,
                })
            });
            serde_json::json!({
                "severity": severity(d),
                "code": d.code,
                "message": d.message,
                "file": map.file(d.span.file).path,
                "line": line,
                "column": column,
                "help": d.help,
                "fix": fix,
            })
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_default()
}
