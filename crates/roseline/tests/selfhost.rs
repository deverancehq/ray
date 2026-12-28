//! The lexer written in Rose gives what the one of Roseline gives.
mod common;

use common::{rose_files, text, Sandbox};
use rose_syntax::{lex, TextPart, TokenKind};
use std::path::PathBuf;
use std::process::Command;

fn visible(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

/// The lines `selfhost/source/main.rose` prints for `source`.
fn expected(source: &str) -> String {
    // It counts characters; Roseline counts bytes.
    let at = |byte: u32| source[..byte as usize].chars().count();
    let (tokens, comments) = lex(0, source, 0, source.len()).expect("a file that lexes");
    let mut out = String::new();
    for token in tokens {
        let kind = match &token.kind {
            TokenKind::Ident(word) => format!("name {word}"),
            TokenKind::Keyword(word) => format!("keyword {word}"),
            TokenKind::Integer(digits) => format!("integer {digits}"),
            TokenKind::Number(digits) => format!("number {digits}"),
            TokenKind::Punct(mark) => format!("punct {mark}"),
            TokenKind::Eof => "end".into(),
            TokenKind::Text(parts) => {
                let parts: Vec<String> = parts
                    .iter()
                    .map(|part| match part {
                        TextPart::Literal(value) => format!("[{}]", visible(value)),
                        TextPart::Code(from, to) => format!("<{} {}>", at(*from as u32), at(*to as u32)),
                    })
                    .collect();
                format!("text {}", parts.join(" "))
            }
        };
        let newline = if token.newline_before { '^' } else { '-' };
        out += &format!("{} {} {newline} {kind}\n", at(token.span.start), at(token.span.end));
    }
    for comment in comments {
        let alone = if comment.own_line { '^' } else { '-' };
        let (start, end) = (at(comment.span.start), at(comment.span.end));
        out += &format!("comment {start} {end} {alone} {}\n", visible(&comment.text));
    }
    out
}

#[test]
fn the_lexer_in_rose_agrees_with_roseline() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sandbox = Sandbox::new("selfhost");
    for file in ["roseline.toml", "source/main.rose", "source/lexer.rose"] {
        sandbox.write(file, &std::fs::read_to_string(root.join("selfhost").join(file)).expect("selfhost"));
    }
    let built = sandbox.roseline(".", &["build", "-o", "lexer"]);
    assert!(built.status.success(), "{}", text(&built));

    let mut files = rose_files(&root.join("tests/programs"));
    files.extend(rose_files(&root.join("crates/library/rose")));
    files.extend(rose_files(&root.join("selfhost/source")));
    for file in files {
        let source = std::fs::read_to_string(&file).expect("source");
        let output = Command::new(sandbox.path.join("lexer")).arg(&file).output().expect("lexer");
        assert!(output.status.success(), "{}: {}", file.display(), text(&output));
        let found = String::from_utf8_lossy(&output.stdout);
        for (line, (found, wanted)) in found.lines().zip(expected(&source).lines()).enumerate() {
            assert_eq!(found, wanted, "{} token {line}", file.display());
        }
        assert_eq!(found.lines().count(), expected(&source).lines().count(), "{}", file.display());
    }
}
