//! Whatever is half written, the parser finishes. A loop that does not move
//! forward would hang an editor, so this fails by never ending.

const BREAKS: &[&str] = &[
    "\n)",
    "\n]",
    "\n}",
    "\n,",
    " +\n)",
    " =\n)",
    " <\n)}",
    " &&\n,",
    ".\n)",
    "(\n}",
    " =\n]",
    " +\n}\n)",
    " in\n)",
    " return\n)",
];

#[test]
fn every_way_of_leaving_a_line_unfinished_ends() {
    let corpus = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/programs");
    let mut tried = 0;
    for entry in std::fs::read_dir(corpus).expect("programs") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "rose") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("source");
        let boundaries = source.char_indices().filter(|(_, c)| !c.is_alphanumeric()).map(|(i, _)| i);
        for at in boundaries {
            let broken = BREAKS[tried % BREAKS.len()];
            // Cut there, and also in the middle of the file.
            for text in [format!("{}{broken}", &source[..at]), format!("{}{broken}{}", &source[..at], &source[at..])] {
                rose_syntax::parse(0, &text);
            }
            tried += 1;
        }
    }
    assert!(tried > 1000, "{tried}");
}

#[test]
fn a_generic_may_be_closed_against_the_assignment() {
    let glued = "function f() {\n  a: List<Integer>=[]\n  mutable b: Map<Text, List<Integer>>={}\n  c = 1 >= 2\n}\n";
    let parsed = rose_syntax::parse(0, glued);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}
