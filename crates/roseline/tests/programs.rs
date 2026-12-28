//! Every program in `tests/` compiles to the expected behaviour.
mod common;

use common::{corpus, rose_files, text, Sandbox};

#[test]
fn programs_print_their_expected_output() {
    let sandbox = Sandbox::new("programs");
    for file in rose_files(&corpus().join("programs")) {
        let name = file.file_name().expect("name").to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&file).expect("source");
        sandbox.write(&name, &source);

        let expected = std::fs::read_to_string(file.with_extension("out")).expect("expected output");
        let output = sandbox.roseline(".", &["run", &name, "--", "a", "b c"]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{name}: {}", text(&output));
        let leaked_or_crashed = matches!(output.status.code(), Some(99) | None);
        assert!(!leaked_or_crashed && !text(&output).contains("AddressSanitizer"), "{name}: {}", text(&output));

        if let Ok(expected) = std::fs::read_to_string(file.with_extension("test-out")) {
            let output = sandbox.roseline(".", &["test", &name]);
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{name} test: {}", text(&output));
        }
    }
}

#[test]
fn rejected_programs_report_their_code() {
    let sandbox = Sandbox::new("rejected");
    for file in rose_files(&corpus().join("rejected")) {
        let name = file.file_name().expect("name").to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&file).expect("source");
        let code = source.lines().next().and_then(|l| l.strip_prefix("// expect: ")).expect("expectation");
        sandbox.write(&name, &source);
        let output = sandbox.roseline(".", &["check", "--json", &name]);
        assert!(!output.status.success(), "{name} was accepted");
        assert!(text(&output).contains(&format!("\"code\": \"{code}\"")), "{name}: {}", text(&output));
    }
}

#[test]
fn formatted_programs_stay_formatted() {
    let sandbox = Sandbox::new("format");
    let examples = corpus().join("../examples");
    for file in rose_files(&corpus().join("programs")).into_iter().chain(rose_files(&examples)) {
        let output = sandbox.roseline(".", &["format", "--check", file.to_str().expect("utf-8")]);
        assert!(output.status.success(), "{}: {}", file.display(), text(&output));
    }
}

#[test]
fn arithmetic_and_bounds_abort() {
    let sandbox = Sandbox::new("panics");
    for (body, message) in [
        ("x = 9223372036854775807\n  print(x + 1)", "desbordamiento en p.rose:3"),
        ("x = 0\n  print(1 / x)", "división por cero"),
        ("x = [1]\n  print(x[3])", "índice fuera de la lista"),
    ] {
        sandbox.write("p.rose", &format!("function main() uses console {{\n  {body}\n}}\n"));
        let output = sandbox.roseline(".", &["run", "p.rose"]);
        assert_eq!(output.status.code(), Some(101), "{}", text(&output));
        assert!(text(&output).contains(message), "{}", text(&output));
    }
}
