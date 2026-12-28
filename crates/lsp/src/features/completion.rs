//! What fits at the cursor. The compiler answers: a marker is written there,
//! the line is closed so that it parses, and the checker lists what it sees.
use crate::analysis::Analysis;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use rose_check::index::{Item, SymbolKind, CURSOR};

/// The text with the marker in place of the word at `offset`, and where it is.
pub fn patched(source: &str, offset: usize) -> (String, usize) {
    let (start, end) = text::word_at(source, offset);
    let line_end = source[end..].find('\n').map_or(source.len(), |i| end + i);
    let rest = &source[end..line_end];
    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let mut open = unclosed(&source[line_start..start]);
    // What the rest of the line already closes is not repeated.
    for c in rest.chars() {
        if open.last() == Some(&c) {
            open.pop();
        }
    }
    let mut closers: String = open.iter().rev().collect();
    let alone = source[line_start..start].trim().is_empty() && rest.trim().is_empty();
    if alone && inside_match(&source[..line_start]) {
        closers.push_str(" => {}");
    }
    let out = format!("{}{CURSOR}{closers}{}", &source[..start], &source[end..]);
    (out, start)
}

/// The closers the brackets opened in `line` still need.
fn unclosed(line: &str) -> Vec<char> {
    let mut open = Vec::new();
    let mut quoted = false;
    let mut previous = ' ';
    for c in line.chars() {
        if c == '"' && previous != '\\' {
            quoted = !quoted;
        }
        if !quoted {
            match c {
                '(' => open.push(')'),
                '[' => open.push(']'),
                ')' | ']' => {
                    open.pop();
                }
                _ => {}
            }
        }
        previous = c;
    }
    open
}

/// Whether the innermost open block is the body of a `match`.
fn inside_match(before: &str) -> bool {
    let mut blocks = Vec::new();
    for line in before.lines() {
        let code = line.split("//").next().unwrap_or_default();
        let mut quoted = false;
        for c in code.chars() {
            match c {
                '"' => quoted = !quoted,
                '{' if !quoted => blocks.push(code.trim_start().starts_with("match ") || code.contains(" match ")),
                '}' if !quoted => {
                    blocks.pop();
                }
                _ => {}
            }
        }
    }
    blocks.last() == Some(&true)
}

fn plain(label: &str, kind: CompletionItemKind, insert: Option<&str>) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        kind: Some(kind),
        insert_text: insert.map(str::to_string),
        insert_text_format: insert.map(|_| InsertTextFormat::SNIPPET),
        ..Default::default()
    }
}

const DECLARATIONS: &[(&str, &str)] = &[
    ("function", "function ${1:name}($2): ${3:Text} {\n  $0\n}"),
    ("type", "type ${1:Name} { $0 }"),
    ("union", "type ${1:Name} = ${2:First} | ${3:Second}"),
    ("test", "test \"${1:what it does}\" {\n  expect $0\n}"),
    ("import", "import $0"),
    ("public", "public "),
    ("main", "function main() uses console {\n  $0\n}"),
];

const STATEMENTS: &[(&str, &str)] = &[
    ("if", "if ${1:condition} {\n  $0\n}"),
    ("for", "for ${1:item} in ${2:items} {\n  $0\n}"),
    ("while", "while ${1:condition} {\n  $0\n}"),
    ("match", "match ${1:value} {\n  $0\n}"),
    ("mutable", "mutable ${1:name} = $0"),
    ("return", "return $0"),
    ("fail", "fail $0"),
    ("try", "try $0"),
    ("parallel", "parallel {\n  $0\n}"),
    ("break", "break"),
    ("continue", "continue"),
    ("true", "true"),
    ("false", "false"),
    ("none", "none"),
];

const PERMISSIONS: &[&str] = &["console", "files", "network", "listen", "environment", "process", "clock", "random"];

fn convert(item: &Item, source: &str) -> CompletionItem {
    let kind = match item.kind {
        SymbolKind::Function => CompletionItemKind::FUNCTION,
        SymbolKind::Method => CompletionItemKind::METHOD,
        SymbolKind::Type => CompletionItemKind::STRUCT,
        SymbolKind::Variant => CompletionItemKind::ENUM_MEMBER,
        SymbolKind::Field => CompletionItemKind::FIELD,
        SymbolKind::Constant => CompletionItemKind::CONSTANT,
        SymbolKind::Local | SymbolKind::Parameter => CompletionItemKind::VARIABLE,
        SymbolKind::Module => CompletionItemKind::MODULE,
        SymbolKind::TypeParameter => CompletionItemKind::TYPE_PARAMETER,
    };
    let mut out = plain(&item.label, kind, item.insert.as_deref());
    out.detail = (!item.detail.is_empty()).then(|| item.detail.clone());
    out.documentation = item.documentation.clone().map(Documentation::String);
    // Names close by come first; what needs an import last.
    let rank = match item.kind {
        _ if item.import.is_some() => 3,
        SymbolKind::Local | SymbolKind::Parameter | SymbolKind::Field => 0,
        SymbolKind::Module => 2,
        _ => 1,
    };
    out.sort_text = Some(format!("{rank}{}", item.label));
    if let Some(library) = &item.import {
        out.additional_text_edits = Some(vec![add_import(source, library)]);
        out.label_details = Some(CompletionItemLabelDetails { detail: None, description: Some(format!("import {library}")) });
    }
    out
}

/// `import name`, after the imports already there.
pub fn add_import(source: &str, name: &str) -> TextEdit {
    let last = source
        .match_indices('\n')
        .map(|(i, _)| i + 1)
        .chain([0])
        .filter(|&start| source[start..].starts_with("import "))
        .max();
    let (at, new_text) = match last {
        Some(start) => {
            let end = source[start..].find('\n').map_or(source.len(), |i| start + i + 1);
            (end, format!("import {name}\n"))
        }
        None => (0, format!("import {name}\n\n")),
    };
    TextEdit { range: text::range(source, at, at), new_text }
}

fn modules(analysis: &Analysis, file: u32) -> Vec<CompletionItem> {
    let own = analysis.module_of(file).map(|m| m.package);
    let libraries = rose_library::LIBRARIES.iter().skip(1).map(|l| l.0.to_string());
    let local = analysis.loaded.input.modules.iter().filter(|m| Some(m.package) == own && m.file != file);
    let dependencies = own
        .and_then(|p| analysis.loaded.input.packages.get(p))
        .into_iter()
        .flat_map(|p| p.dependencies.iter().map(|d| d.0.clone()));
    libraries
        .chain(local.map(|m| format!("app.{}", m.path.join("."))))
        .chain(dependencies)
        .map(|name| plain(&name, CompletionItemKind::MODULE, None))
        .collect()
}

pub fn complete(workspace: &mut Workspace, params: CompletionParams) -> Result<Vec<CompletionItem>, String> {
    let position = params.text_document_position;
    let path = position.text_document.uri.to_file_path().map_err(|()| "not a file")?;
    let (current, file, source) = workspace.at(&position.text_document.uri)?;
    let offset = text::offset(&source, position.position);
    let (word, word_end) = text::word_at(&source, offset);
    let line_start = source[..word].rfind('\n').map_or(0, |i| i + 1);
    let before = &source[line_start..word];

    if before.trim_start().starts_with("//") {
        return Ok(Vec::new());
    }
    if before.trim_start().starts_with("import ") {
        return Ok(modules(&current, file));
    }
    let signature = !before.contains('{') && (before.contains(" uses ") || before.trim_start().starts_with("uses "));
    if signature {
        return Ok(PERMISSIONS.iter().map(|p| plain(p, CompletionItemKind::KEYWORD, None)).collect());
    }
    let depth = source[..word].matches('{').count() as i64 - source[..word].matches('}').count() as i64;
    if depth <= 0 && before.trim().is_empty() {
        return Ok(DECLARATIONS.iter().map(|(l, s)| plain(l, CompletionItemKind::SNIPPET, Some(s))).collect());
    }

    let (changed, _) = patched(&source, offset);
    let analysis = workspace.what_if(&[(path, changed)])?;
    let mut items: Vec<CompletionItem> =
        analysis.index.completions.iter().map(|item| convert(item, &source)).collect();
    // The parentheses are already there.
    if source[word_end..].starts_with('(') {
        for item in items.iter_mut().filter(|i| i.insert_text.as_deref().is_some_and(|t| t.contains('('))) {
            item.insert_text = None;
            item.insert_text_format = None;
        }
    }
    // Keywords only where a statement or a value can start.
    let starts = !before.trim_end().ends_with('.') && !before.trim_end().ends_with(':');
    if starts && analysis.index.completions.iter().any(|i| i.kind != SymbolKind::Type) {
        items.extend(STATEMENTS.iter().map(|(label, snippet)| {
            let mut item = plain(label, CompletionItemKind::KEYWORD, Some(snippet));
            item.sort_text = Some(format!("2{label}"));
            item
        }));
    }
    if before.ends_with('.') {
        items.extend(postfix(&source, line_start, word - 1));
    }
    Ok(items)
}

const POSTFIX: &[(&str, &str)] = &[
    ("match", "match $E {\n  $0\n}"),
    ("if", "if $E {\n  $0\n}"),
    ("for", "for ${1:item} in $E {\n  $0\n}"),
    ("print", "print($E)"),
];

/// `value.match` becomes `match value {}`; `dot` is where the `.` is.
fn postfix(source: &str, line_start: usize, dot: usize) -> Vec<CompletionItem> {
    // The expression reaches back over names, fields and whole brackets.
    let mut depth = 0;
    let mut from = dot;
    for (i, c) in source[line_start..dot].char_indices().rev() {
        match c {
            ')' | ']' => depth += 1,
            '(' | '[' if depth > 0 => depth -= 1,
            '(' | '[' => break,
            _ if depth == 0 && !(text::is_word(c) || c == '.') => break,
            _ => {}
        }
        from = line_start + i;
    }
    // Only a whole statement can be turned into another.
    let alone = source[line_start..from].trim().is_empty();
    if from == dot || !alone {
        return Vec::new();
    }
    let expression = source[from..dot].replace('\\', "\\\\").replace('$', "\\$");
    POSTFIX
        .iter()
        .map(|(label, snippet)| {
            let body = snippet.replace("$E", &expression);
            let mut item = plain(label, CompletionItemKind::SNIPPET, Some(&body));
            item.sort_text = Some(format!("4{label}"));
            item.additional_text_edits =
                Some(vec![TextEdit { range: text::range(source, from, dot + 1), new_text: String::new() }]);
            item
        })
        .collect()
}
