//! What fits at the cursor. The compiler answers: a marker is written there,
//! the line is closed so that it parses, and the checker lists what it sees.
use crate::analysis::Analysis;
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use ray_check::index::{Item, SymbolKind, CURSOR};
use ray_check::PERMISSIONS;
use ray_syntax::ast::{ItemKind, TypeDef};

/// The text with the marker in place of the word at `offset`, and where it is.
pub fn patched(source: &str, offset: usize) -> (String, usize) {
    let (start, end) = text::word_at(source, offset);
    let line_end = source[end..].find('\n').map_or(source.len(), |i| end + i);
    let rest = &source[end..line_end];
    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let mut open = unclosed(&source[line_start..start]);
    // What the rest of the line already closes is not repeated.
    for c in rest.chars() {
        if let Some(at) = open.iter().rposition(|&o| o == c) {
            open.remove(at);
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

/// The closers that what `line` opened still needs: brackets, texts and the
/// braces of an interpolation. Braces of blocks are not counted.
fn unclosed(line: &str) -> Vec<char> {
    let mut open = Vec::new();
    let mut escaped = false;
    for (at, c) in line.char_indices() {
        if open.last() == Some(&'"') {
            match c {
                '"' if !escaped => {
                    open.pop();
                }
                '{' if !escaped => open.push('}'),
                _ => {}
            }
            escaped = c == '\\' && !escaped;
            continue;
        }
        match c {
            '"' => open.push('"'),
            '(' => open.push(')'),
            '[' => open.push(']'),
            // `List<`, not `a < b`: a type name right before it.
            '<' if line[..at]
                .rsplit(|c: char| !text::is_word(c))
                .next()
                .is_some_and(|w| w.starts_with(char::is_uppercase)) =>
            {
                open.push('>')
            }
            ')' | ']' | '}' | '>' if open.last() == Some(&c) => {
                open.pop();
            }
            _ => {}
        }
    }
    open
}

/// The text with what the lines above `end` left open closed on each of them.
fn closed_above(source: &str, end: usize) -> String {
    let start = source[..end].rfind('\n').map_or(0, |i| i + 1);
    let above: String = source[..start]
        .split_inclusive('\n')
        .map(|line| {
            let code = line.trim_end_matches('\n');
            let closers: String = unclosed(code.split("//").next().unwrap_or_default()).into_iter().rev().collect();
            format!("{code}{closers}{}", &line[code.len()..])
        })
        .collect();
    above + &source[start..]
}

/// Words that start something whose block may not be written yet.
const HEADERS: &[&str] = &["if ", "for ", "while ", "match ", "function ", "public function ", "test ", "} else"];

/// Ways of completing half written code, likeliest first: as it is, as the
/// header of a block or an arm, and with earlier lines closed. Each costs an
/// analysis, so only those that can help are tried.
fn repairs(source: &str, offset: usize) -> Vec<String> {
    let (changed, cursor) = patched(source, offset);
    let line_start = changed[..cursor].rfind('\n').map_or(0, |i| i + 1);
    let end = changed[cursor..].find('\n').map_or(changed.len(), |i| cursor + i);
    let line = changed[line_start..end].trim();

    let mut suffixes = Vec::new();
    let header = HEADERS.iter().any(|h| line.starts_with(h)) || line.contains(" match ");
    if header && !line.ends_with(['{', '}']) {
        suffixes.extend([" {}", " {"]);
    }
    if !line.contains("=>") && inside_match(&changed[..line_start]) {
        suffixes.push(" => {}");
    }
    let mut out = vec![changed.clone()];
    for suffix in suffixes {
        let mut repaired = changed.clone();
        repaired.insert_str(end, suffix);
        out.push(repaired);
    }
    let above = closed_above(source, offset);
    if above != source {
        out.push(patched(&above, offset + above.len() - source.len()).0);
    }
    out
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
    ("interface", "interface ${1:Name} {\n  ${2:method}(self): ${3:Text}\n}"),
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
    out.documentation = item.documentation.as_deref().map(crate::features::documented);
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
        out.label_details =
            Some(CompletionItemLabelDetails { detail: None, description: Some(format!("import {library}")) });
    }
    out
}

/// `import name`, after the imports already there; `path { Name }` goes into
/// the braces of that module if it has them.
pub fn add_import(source: &str, name: &str) -> TextEdit {
    if let Some((path, listed)) = name.split_once(" { ") {
        let opening = format!("import {path} {{");
        let close = source.find(&opening).and_then(|at| source[at..].find('}').map(|i| at + i));
        if let Some(close) = close {
            let end = source[..close].trim_end().len();
            let comma = if source[..end].ends_with([',', '{']) { "" } else { "," };
            let new_text = format!("{comma} {}", listed.trim_end_matches(" }"));
            return TextEdit { range: text::range(source, end, end), new_text };
        }
    }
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

/// The public names of the module of `import path { |`, without those listed.
fn exports(analysis: &Analysis, file: u32, before: &str) -> Vec<CompletionItem> {
    let Some((path, listed)) = before.trim_start().trim_start_matches("import ").split_once('{') else {
        return Vec::new();
    };
    let path: Vec<String> = path.trim().split('.').map(String::from).collect();
    let listed: Vec<&str> = listed.split(',').map(str::trim).collect();
    let input = &analysis.loaded.input;
    let Some(package) = analysis.module_of(file).map(|m| m.package) else { return Vec::new() };
    let Some(target) = ray_check::resolve(input, package, &path) else { return Vec::new() };
    let mut out = Vec::new();
    for item in input.modules[target].ast.items.iter().filter(|i| i.public) {
        let mut offer = |name: &str, kind| {
            if !listed.contains(&name) {
                let mut found = plain(name, kind, None);
                found.documentation = item.doc.as_deref().map(crate::features::documented);
                out.push(found);
            }
        };
        match &item.kind {
            ItemKind::Function(f) => offer(&f.name, CompletionItemKind::FUNCTION),
            ItemKind::Constant { name, .. } => offer(name, CompletionItemKind::CONSTANT),
            ItemKind::Type(t) => {
                offer(&t.name, CompletionItemKind::STRUCT);
                if let TypeDef::Union(variants) = &t.def {
                    variants.iter().for_each(|v| offer(&v.name, CompletionItemKind::ENUM_MEMBER));
                }
            }
            ItemKind::Test(_) => {}
        }
    }
    out
}

fn modules(analysis: &Analysis, file: u32) -> Vec<CompletionItem> {
    let own = analysis.module_of(file).map(|m| m.package);
    let libraries = ray_library::LIBRARIES.iter().skip(1).map(|l| l.0.to_string());
    let local = analysis.loaded.input.modules.iter().filter(|m| {
        // A test or benchmark file cannot be imported.
        Some(m.package) == own && m.file != file && !m.path.last().is_some_and(|n| n.contains('.'))
    });
    let dependencies = own
        .and_then(|p| analysis.loaded.input.packages.get(p))
        .into_iter()
        .flat_map(|p| p.dependencies.iter().map(|d| d.0.clone()));
    libraries
        .chain(local.map(|m| format!("{}.{}", ray_check::OWN_PREFIX, m.path.join("."))))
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

    let in_text = unclosed(before).last() == Some(&'"');
    if in_text || before.trim_start().starts_with("//") {
        return Ok(Vec::new());
    }
    if before.trim_start().starts_with("import ") && before.contains('{') {
        return Ok(exports(&current, file, before));
    }
    if before.trim_start().starts_with("import ") {
        // After `import source.` only what follows is to be written.
        let typed = before.trim_start().trim_start_matches("import ").trim_start();
        let written = typed.rfind('.').map_or("", |i| &typed[..=i]);
        let mut found = modules(&current, file);
        found.retain_mut(|item| {
            let rest = item.label.strip_prefix(written).map(str::to_string);
            rest.map(|rest| item.label = rest).is_some()
        });
        return Ok(found);
    }
    let signature = !before.contains('{') && (before.contains(" uses ") || before.trim_start().starts_with("uses "));
    if signature {
        return Ok(PERMISSIONS.iter().map(|p| plain(p, CompletionItemKind::KEYWORD, None)).collect());
    }
    let depth = source[..word].matches('{').count() as i64 - source[..word].matches('}').count() as i64;
    if depth <= 0 && before.trim().is_empty() {
        return Ok(DECLARATIONS.iter().map(|(l, s)| plain(l, CompletionItemKind::SNIPPET, Some(s))).collect());
    }

    let mut analysis = None;
    for changed in repairs(&source, offset) {
        let tried = workspace.probe(&path, changed)?;
        let found = !tried.index.completions.is_empty();
        analysis = Some(tried);
        if found {
            break;
        }
    }
    let analysis = analysis.ok_or("nothing to complete")?;
    let mut items: Vec<CompletionItem> = analysis.index.completions.iter().map(|item| convert(item, &source)).collect();
    // The parentheses are already there.
    if source[word_end..].starts_with('(') {
        for item in items.iter_mut().filter(|i| i.insert_text.as_deref().is_some_and(|t| t.contains('('))) {
            item.insert_text = None;
            item.insert_text_format = None;
        }
    }
    // `name|: value` renames the argument: the colon is there.
    if source[word_end..].starts_with(':') {
        for item in items.iter_mut().filter(|i| i.label.ends_with(':')) {
            item.insert_text = Some(item.label.trim_end_matches(':').to_string());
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

const POSTFIX: &[(&str, &str)] =
    &[("match", "match $E {\n  $0\n}"), ("if", "if $E {\n  $0\n}"), ("for", "for ${1:item} in $E {\n  $0\n}")];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_what_a_line_opened() {
        let closers = |line: &str| unclosed(line).into_iter().rev().collect::<String>();
        assert_eq!(closers("find(users: List<Us"), ">)");
        assert_eq!(closers("console.write(\"a {b.c("), ")}\")");
        assert_eq!(closers("if a < b {"), "");
        assert_eq!(closers("x = \"\\{ (\" + [1"), "]");
    }
}
