//! Colour by meaning: what the index knows over what the lexer sees.
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use rose_check::index::SymbolKind;
use std::collections::BTreeMap;

/// Only names: keywords, texts, numbers, comments and punctuation are left to
/// the grammar, which tells them apart more finely.
const TYPES: [SemanticTokenType; 9] = [
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::TYPE,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::METHOD,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::TYPE_PARAMETER,
];
const NAMESPACE: u32 = 0;
const FUNCTION: u32 = 3;
const METHOD: u32 = 4;

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TYPES.to_vec(),
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::DEFAULT_LIBRARY,
            SemanticTokenModifier::MODIFICATION,
        ],
    }
}

/// Start offset to (end, type, modifiers), without overlaps.
type Tokens = BTreeMap<usize, (usize, u32, u32)>;

fn collect(workspace: &mut Workspace, uri: &Url) -> Result<(String, Tokens), String> {
    let (analysis, file, source) = workspace.at(uri)?;
    let mut found = BTreeMap::new();
    for o in analysis.index.occurrences.iter().filter(|o| o.span.file == file) {
        let symbol = &analysis.index.symbols[o.symbol];
        // Permissions are words of the language, coloured by the grammar.
        if symbol.detail.starts_with("permission ") {
            continue;
        }
        let kind = match symbol.kind {
            SymbolKind::Module => 0,
            SymbolKind::Type => 1,
            SymbolKind::Variant => 2,
            SymbolKind::Function => 3,
            SymbolKind::Method => 4,
            SymbolKind::Field => 5,
            SymbolKind::Constant | SymbolKind::Local => 6,
            SymbolKind::Parameter => 7,
            SymbolKind::TypeParameter => 8,
        };
        // Only types are marked: themes give library functions another colour,
        // and TypeScript does not tell them apart.
        let library = symbol.kind == SymbolKind::Type && symbol.definition.is_none_or(|d| !analysis.editable(d.file));
        let mutable = symbol.detail.starts_with("mutable ");
        let modifiers = u32::from(o.is_definition) | (u32::from(library) << 1) | (u32::from(mutable) << 2);
        let (start, end) = (o.span.start as usize, o.span.end as usize);
        if start < end && !source[start..end].contains(['\n', ' ', '"']) {
            found.insert(start, (end, kind, modifiers));
        }
    }
    // `value.function()` reads as a method; `module.function()` does not.
    let methods: Vec<usize> = found
        .iter()
        .filter(|(&start, v)| v.1 == FUNCTION && source[..start].ends_with('.'))
        .filter(|(&start, _)| !found.values().any(|v| v.0 == start - 1 && v.1 == NAMESPACE))
        .map(|(&start, _)| start)
        .collect();
    for start in methods {
        if let Some(token) = found.get_mut(&start) {
            token.1 = METHOD;
        }
    }
    Ok((source, found))
}

fn encode(source: &str, found: &BTreeMap<usize, (usize, u32, u32)>, range: Option<Range>) -> SemanticTokens {
    let mut data = Vec::new();
    let mut last = Position::new(0, 0);
    for (&start, &(end, token_type, modifiers)) in found {
        let at = text::position(source, start);
        if range.is_some_and(|r| at.line < r.start.line || at.line > r.end.line) {
            continue;
        }
        let delta_line = at.line - last.line;
        data.push(SemanticToken {
            delta_line,
            delta_start: if delta_line == 0 { at.character.saturating_sub(last.character) } else { at.character },
            length: source[start..end].encode_utf16().count() as u32,
            token_type,
            token_modifiers_bitset: modifiers,
        });
        last = at;
    }
    SemanticTokens { result_id: None, data }
}

pub fn full(workspace: &mut Workspace, params: SemanticTokensParams) -> Result<SemanticTokens, String> {
    let (source, found) = collect(workspace, &params.text_document.uri)?;
    Ok(encode(&source, &found, None))
}

pub fn range(workspace: &mut Workspace, params: SemanticTokensRangeParams) -> Result<SemanticTokens, String> {
    let (source, found) = collect(workspace, &params.text_document.uri)?;
    Ok(encode(&source, &found, Some(params.range)))
}
