//! Colour by meaning: what the index knows over what the lexer sees.
use crate::text;
use crate::workspace::Workspace;
use lsp_types::*;
use rose_check::index::SymbolKind;
use std::collections::BTreeMap;

const TYPES: [SemanticTokenType; 12] = [
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::TYPE,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::METHOD,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::KEYWORD,
    SemanticTokenType::STRING,
    SemanticTokenType::NUMBER,
    SemanticTokenType::COMMENT,
];
const KEYWORD: u32 = 8;
const STRING: u32 = 9;
const NUMBER: u32 = 10;
const COMMENT: u32 = 11;

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: TYPES.to_vec(),
        token_modifiers: vec![SemanticTokenModifier::DECLARATION, SemanticTokenModifier::DEFAULT_LIBRARY],
    }
}

/// Start offset to (end, type, modifiers), without overlaps.
fn collect(workspace: &mut Workspace, uri: &Url) -> Result<(String, BTreeMap<usize, (usize, u32, u32)>), String> {
    let (analysis, file, source) = workspace.at(uri)?;
    let mut found = BTreeMap::new();
    for o in analysis.index.occurrences.iter().filter(|o| o.span.file == file) {
        let symbol = &analysis.index.symbols[o.symbol];
        let kind = match symbol.kind {
            SymbolKind::Module => 0,
            SymbolKind::Type => 1,
            SymbolKind::Variant => 2,
            SymbolKind::Function => 3,
            SymbolKind::Method => 4,
            SymbolKind::Field => 5,
            SymbolKind::Constant | SymbolKind::Local => 6,
            SymbolKind::Parameter => 7,
        };
        let library = symbol.definition.map_or(true, |d| !analysis.editable(d.file));
        let modifiers = u32::from(o.is_definition) | (u32::from(library) << 1);
        let (start, end) = (o.span.start as usize, o.span.end as usize);
        if start < end && !source[start..end].contains(['\n', ' ', '"']) {
            found.insert(start, (end, kind, modifiers));
        }
    }
    if let Ok((tokens, comments)) = rose_syntax::lex(file, &source, 0, source.len()) {
        for token in &tokens {
            let kind = match token.kind {
                rose_syntax::TokenKind::Keyword(_) => KEYWORD,
                rose_syntax::TokenKind::Integer(_) | rose_syntax::TokenKind::Number(_) => NUMBER,
                rose_syntax::TokenKind::Text(_) => STRING,
                _ => continue,
            };
            let (start, end) = (token.span.start as usize, token.span.end as usize);
            // Names inside `{}` keep their own colour; the text goes around.
            let mut at = start;
            if kind == STRING {
                let inner: Vec<(usize, usize)> = found.range(start..end).map(|(&s, v)| (s, v.0)).collect();
                for (s, e) in inner {
                    if at < s {
                        found.insert(at, (s, STRING, 0));
                    }
                    at = e;
                }
            }
            if at < end {
                found.entry(at).or_insert((end, kind, 0));
            }
        }
        for comment in &comments {
            found.insert(comment.span.start as usize, (comment.span.end as usize, COMMENT, 0));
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
