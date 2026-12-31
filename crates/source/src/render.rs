//! Messages for people (in the style of `rustc`) and for programs (JSON).
use crate::{Diagnostic, Fix, Severity, SourceMap, Span};
use std::collections::BTreeMap;
use std::fmt::Write;

fn severity(d: &Diagnostic) -> &'static str {
    match d.severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
    }
}

/// ANSI styles, empty without colour.
struct Style {
    on: bool,
}

impl Style {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn red(&self, text: &str) -> String {
        self.paint("1;31", text)
    }

    fn blue(&self, text: &str) -> String {
        self.paint("1;34", text)
    }

    fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }
}

struct Underline<'a> {
    column: usize,
    width: usize,
    text: &'a str,
    primary: bool,
}

fn underline<'a>(map: &SourceMap, span: Span, text: &'a str, primary: bool) -> (usize, Underline<'a>) {
    let (line, column) = map.position(span);
    let first = map.snippet(span).lines().next().unwrap_or("");
    let width = first.chars().count().max(1);
    (line, Underline { column: column - 1, width, text, primary })
}

pub fn render_human(map: &SourceMap, diagnostics: &[Diagnostic], colour: bool) -> String {
    let style = Style { on: colour };
    let mut out = String::new();
    for d in diagnostics {
        render(&mut out, map, d, &style);
        out.push('\n');
    }
    out
}

fn render(out: &mut String, map: &SourceMap, d: &Diagnostic, style: &Style) {
    let title = format!("{}[{}]", severity(d), d.code);
    let painted = if d.severity == Severity::Warning { style.paint("1;33", &title) } else { style.red(&title) };
    let _ = writeln!(out, "{}{}", painted, style.bold(&format!(": {}", d.message)));

    let mut lines: BTreeMap<usize, Vec<Underline>> = BTreeMap::new();
    let (line, primary) = underline(map, d.span, d.label.as_deref().unwrap_or(""), true);
    let column = primary.column + 1;
    lines.entry(line).or_default().push(primary);
    let mut elsewhere = Vec::new();
    for label in &d.secondary {
        if label.span.file == d.span.file {
            let (at, mark) = underline(map, label.span, &label.text, false);
            lines.entry(at).or_default().push(mark);
        } else {
            elsewhere.push(label);
        }
    }

    let gutter = lines.keys().next_back().map_or(1, |l| l.to_string().len());
    let pad = " ".repeat(gutter);
    let bar = style.blue("|");
    let path = map.file(d.span.file).path.display();
    let _ = writeln!(out, "{pad}{} {path}:{line}:{column}", style.blue("-->"));
    let _ = writeln!(out, "{pad} {bar}");
    let mut previous = None;
    for (number, marks) in &mut lines {
        if previous.is_some_and(|p| p + 1 < *number) {
            let _ = writeln!(out, "{}", style.blue("..."));
        }
        previous = Some(*number);
        let text = map.line_text(d.span.file, *number);
        marks.sort_by_key(|m| m.column);
        let (text, skipped) = clip(text, marks.first().map_or(0, |m| m.column));
        for mark in marks.iter_mut() {
            mark.column = mark.column.saturating_sub(skipped);
            mark.width = mark.width.min(SHOWN);
        }
        let _ = writeln!(out, "{} {bar} {text}", style.blue(&format!("{number:>gutter$}")));
        for mark in marks {
            let symbol = if mark.primary { "^" } else { "-" };
            let line = format!("{} {}", symbol.repeat(mark.width), mark.text);
            let painted = if mark.primary { style.red(line.trim_end()) } else { style.blue(line.trim_end()) };
            let _ = writeln!(out, "{pad} {bar} {}{painted}", " ".repeat(mark.column));
        }
    }
    for label in elsewhere {
        let (at, column) = map.position(label.span);
        let path = map.file(label.span.file).path.display();
        let _ = writeln!(out, "{pad} {} {}: {path}:{at}:{column}", style.blue("="), label.text);
    }
    for note in &d.notes {
        let _ = writeln!(out, "{pad} {} {} {note}", style.blue("="), style.bold("note:"));
    }
    if let Some(help) = &d.help {
        let _ = writeln!(out, "{pad} {} {} {help}", style.blue("="), style.bold("help:"));
    }
    if let Some(fix) = &d.fix {
        preview(out, map, fix, gutter, style);
    }
}

/// The lines as they would read once the fix is applied.
fn preview(out: &mut String, map: &SourceMap, fix: &Fix, gutter: usize, style: &Style) {
    let source = &map.file(fix.span.file).text;
    let (start, end) = (fix.span.start as usize, fix.span.end as usize);
    let from = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let to = source[end..].find('\n').map_or(source.len(), |i| end + i);
    let changed = format!("{}{}{}", &source[from..start], fix.replacement, &source[end..to]);
    let (first, _) = map.position(fix.span);
    let pad = " ".repeat(gutter);
    let bar = style.blue("|");
    let _ = writeln!(out, "{pad} {bar}");
    if changed.trim().is_empty() {
        let removed = source[from..to].trim();
        let _ = writeln!(out, "{pad} {bar} {}", style.green(&format!("remove `{removed}`")));
        return;
    }
    let inserted = fix.replacement.trim_end_matches('\n');
    for (offset, line) in changed.lines().enumerate() {
        let number = format!("{:>gutter$}", first + offset);
        let _ = writeln!(out, "{} {bar} {line}", style.blue(&number));
        // Mark what is new on the line where the change begins.
        if offset == 0 && !inserted.is_empty() && !fix.replacement.contains('\n') {
            let column = source[from..start].chars().count();
            let mark = if start == end { "+" } else { "~" };
            let width = inserted.chars().count();
            let _ = writeln!(out, "{pad} {bar} {}{}", " ".repeat(column), style.green(&mark.repeat(width)));
        }
    }
}

pub fn render_json(map: &SourceMap, diagnostics: &[Diagnostic]) -> String {
    let place = |span: Span| {
        let (line, column) = map.position(span);
        serde_json::json!({ "file": map.file(span.file).path, "line": line, "column": column })
    };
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
                    "safe": f.safe,
                })
            });
            let related: Vec<_> = d
                .secondary
                .iter()
                .map(|l| {
                    let mut value = place(l.span);
                    value["message"] = l.text.clone().into();
                    value
                })
                .collect();
            serde_json::json!({
                "severity": severity(d),
                "code": d.code,
                "message": d.message,
                "file": map.file(d.span.file).path,
                "line": line,
                "column": column,
                "label": d.label,
                "related": related,
                "notes": d.notes,
                "help": d.help,
                "fix": fix,
            })
        })
        .collect();
    serde_json::to_string_pretty(&items).unwrap_or_default()
}

/// The most of a line that is shown.
const SHOWN: usize = 160;

/// The part of a long line around `column`, and how many columns it skips.
fn clip(text: &str, column: usize) -> (String, usize) {
    if text.chars().count() <= SHOWN {
        return (text.to_string(), 0);
    }
    let from = column.saturating_sub(SHOWN / 2);
    let shown: String = text.chars().skip(from).take(SHOWN).collect();
    let lead = if from > 0 { "..." } else { "" };
    (format!("{lead}{shown}..."), from.saturating_sub(lead.len()))
}
