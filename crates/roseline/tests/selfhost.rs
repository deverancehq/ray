//! The lexer and the parser written in Rose give what those of Roseline give.
mod common;
mod tree;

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

/// Builds the Rose program once and compares what it prints for every file.
fn agree(name: &str, mode: &[&str], wanted: impl Fn(&str) -> String) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sandbox = Sandbox::new(name);
    for entry in std::fs::read_dir(root.join("selfhost/source")).expect("selfhost") {
        let path = entry.expect("entry").path();
        let file = format!("source/{}", path.file_name().expect("name").to_string_lossy());
        sandbox.write(&file, &std::fs::read_to_string(&path).expect("source"));
    }
    sandbox.write("roseline.toml", &std::fs::read_to_string(root.join("selfhost/roseline.toml")).expect("manifest"));
    let built = sandbox.roseline(".", &["build", "-o", "tool"]);
    assert!(built.status.success(), "{}", text(&built));

    let mut files = rose_files(&root.join("tests/programs"));
    files.extend(rose_files(&root.join("crates/library/rose")));
    files.extend(rose_files(&root.join("selfhost/source")));
    for file in files {
        let source = std::fs::read_to_string(&file).expect("source");
        let output = Command::new(sandbox.path.join("tool")).args(mode).arg(&file).output().expect("tool");
        assert!(output.status.success(), "{}: {}", file.display(), text(&output));
        let found = String::from_utf8_lossy(&output.stdout);
        let wanted = wanted(&source);
        for (line, (found, wanted)) in found.lines().zip(wanted.lines()).enumerate() {
            // A tree is one long line: show where the two part.
            let same = found.chars().zip(wanted.chars()).take_while(|(a, b)| a == b).count();
            let near = |text: &str| text.chars().skip(same.saturating_sub(60)).take(160).collect::<String>();
            assert!(found == wanted, "{} line {line}\n{}\n{}", file.display(), near(found), near(wanted));
        }
        assert_eq!(found.lines().count(), wanted.lines().count(), "{}", file.display());
    }
}

#[test]
fn the_lexer_in_rose_agrees_with_roseline() {
    agree("selfhost-lexer", &[], expected);
}

#[test]
fn the_parser_in_rose_agrees_with_roseline() {
    agree("selfhost-parser", &["tree"], tree::dump);
}
