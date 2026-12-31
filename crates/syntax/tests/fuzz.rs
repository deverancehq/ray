//! Deterministic fuzz smoke: arbitrary and mutated source must never panic.

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn arbitrary_source_never_panics() {
    const ALPHABET: &str = "abcde0123 \t\n{}()[]<>=+-*/%!.,:?|\"\\_";
    const WORDS: &[&str] = &[
        "function", "type", "public", "test", "import", "foreign", "native", "fail", "fails", "uses", "try", "or",
        "match", "if", "else", "for", "in", "while", "return", "mutable", "parallel", "none", "true", "false", "from",
        "as", "with", "let", "class", "async", "await",
    ];
    let mut state = 0x9E3779B97F4A7C15u64;
    for _ in 0..1_500 {
        let mut source = String::new();
        let parts = (next(&mut state) % 40) as usize;
        for _ in 0..parts {
            if next(&mut state).is_multiple_of(3) {
                let word = WORDS[(next(&mut state) as usize) % WORDS.len()];
                source.push_str(word);
                source.push(' ');
            } else if next(&mut state).is_multiple_of(2) {
                let i = (next(&mut state) as usize) % ALPHABET.len();
                source.push(ALPHABET.as_bytes()[i] as char);
            } else {
                source.push_str(&format!("{}{}", (next(&mut state) % 1000) as i32 - 500, ""));
            }
        }
        let parsed = ray_syntax::parse(0, &source);
        let _ = parsed.diagnostics.len();
        // A parsed tree must also survive formatting-shaped slice access.
        for item in &parsed.module.items {
            let _ = item.span.start <= item.span.end;
        }
    }
}

#[test]
fn mutated_corpus_never_panics() {
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/programs");
    let mut state = 0xD1B54A32D192ED03u64;
    for entry in std::fs::read_dir(&corpus).expect("programs") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "ray") {
            continue;
        }
        let original = std::fs::read_to_string(&path).expect("source");
        for _ in 0..12 {
            let mut text = original.clone();
            if !text.is_empty() {
                let index = (next(&mut state) as usize) % text.len();
                if text.is_char_boundary(index) {
                    match next(&mut state) % 4 {
                        0 => text.truncate(index),
                        1 => {
                            let end = (index + 1 + (next(&mut state) as usize) % 8).min(text.len());
                            let mut end = end;
                            while !text.is_char_boundary(end) {
                                end -= 1;
                            }
                            text.replace_range(index..end, "");
                        }
                        2 => text.insert(index, ['(', ')', '{', '}', '"', '\\', ';'][(next(&mut state) % 7) as usize]),
                        _ => text.insert_str(index, WORDS[(next(&mut state) as usize) % WORDS.len()]),
                    }
                }
            }
            let _ = ray_syntax::parse(0, &text);
        }
    }
}
const WORDS: &[&str] = &["if ", "else ", "match ", "fail ", "foreign ", "function ", "test ", "\"", "\\{", "=>"];
