//! Every program in `tests/` compiles to the expected behaviour.
mod common;

use common::{corpus, ray_files, text, Sandbox};

#[test]
fn programs_print_their_expected_output() {
    let sandbox = Sandbox::new("programs");
    for file in ray_files(&corpus().join("programs")) {
        let name = file.file_name().expect("name").to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&file).expect("source");
        sandbox.write(&name, &source);
        // A program that drives C brings the library it drives.
        if file.with_extension("c").exists() {
            let stem = file.file_stem().expect("stem").to_string_lossy().into_owned();
            let built = std::process::Command::new("clang")
                .args(["-shared", "-fPIC", "-pthread", "-o"])
                .arg(sandbox.path.join(format!("lib{stem}.so")))
                .arg(file.with_extension("c"))
                .status()
                .expect("run clang");
            assert!(built.success(), "{name}: the C library");
        }

        let expected = std::fs::read_to_string(file.with_extension("out")).expect("expected output");
        let output = sandbox.rayline(".", &["run", &name, "--", "a", "b c"]);
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{name}: {}", text(&output));
        let leaked_or_crashed = matches!(output.status.code(), Some(99) | None);
        assert!(!leaked_or_crashed && !text(&output).contains("AddressSanitizer"), "{name}: {}", text(&output));

        // Optimised builds take another path through the compiler.
        let built = sandbox.rayline(".", &["build", &name, "-o", "release"]);
        assert!(built.status.success(), "{name}: {}", text(&built));
        let release = std::process::Command::new(sandbox.path.join("release"))
            .args(["a", "b c"])
            .current_dir(&sandbox.path)
            .env("RAY_LEAKCHECK", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run the release build");
        assert_eq!(String::from_utf8_lossy(&release.stdout), expected, "{name} release: {}", text(&release));
        assert!(!matches!(release.status.code(), Some(99) | None), "{name} release: {}", text(&release));

        if let Ok(expected) = std::fs::read_to_string(file.with_extension("test-out")) {
            let output = sandbox.rayline(".", &["test", &name]);
            assert_eq!(String::from_utf8_lossy(&output.stdout), expected, "{name} test: {}", text(&output));
        }
    }
}

#[test]
fn rejected_programs_report_their_code() {
    let sandbox = Sandbox::new("rejected");
    for file in ray_files(&corpus().join("rejected")) {
        let name = file.file_name().expect("name").to_string_lossy().into_owned();
        let source = std::fs::read_to_string(&file).expect("source");
        let code = source.lines().next().and_then(|l| l.strip_prefix("// expect: ")).expect("expectation");
        sandbox.write(&name, &source);
        let output = sandbox.rayline(".", &["check", "--json", &name]);
        assert!(!output.status.success(), "{name} was accepted");
        assert!(text(&output).contains(&format!("\"code\": \"{code}\"")), "{name}: {}", text(&output));
    }
}

#[test]
fn formatted_programs_stay_formatted() {
    let sandbox = Sandbox::new("format");
    let examples = corpus().join("../examples");
    for file in ray_files(&corpus().join("programs")).into_iter().chain(ray_files(&examples)) {
        let output = sandbox.rayline(".", &["format", "--check", file.to_str().expect("utf-8")]);
        assert!(output.status.success(), "{}: {}", file.display(), text(&output));
    }
}

#[test]
fn arithmetic_and_bounds_abort() {
    let sandbox = Sandbox::new("panics");
    for (body, message) in [
        ("x = 9223372036854775807\n  console.write(x + 1)", "overflow at p.ray:4"),
        ("x = 0\n  console.write(1 / x)", "division by zero"),
        ("x = [1]\n  console.write(x[3])", "index out of range"),
    ] {
        sandbox.write("p.ray", &format!("import console\nfunction main() uses console {{\n  {body}\n}}\n"));
        let output = sandbox.rayline(".", &["run", "p.ray"]);
        assert_eq!(output.status.code(), Some(101), "{}", text(&output));
        assert!(text(&output).contains(message), "{}", text(&output));
    }
}

/// The wording of the messages is part of the language.
#[test]
fn diagnostics_read_as_recorded() {
    let sandbox = Sandbox::new("diagnostics");
    for file in ray_files(&corpus().join("diagnostics")) {
        let name = file.file_name().expect("name").to_string_lossy().into_owned();
        sandbox.write(&name, &std::fs::read_to_string(&file).expect("source"));
        let output = sandbox.rayline(".", &["check", &name]);
        let expected = std::fs::read_to_string(file.with_extension("err")).expect("expected messages");
        assert_eq!(String::from_utf8_lossy(&output.stderr), expected, "{name}");
    }
}

/// What `rayline guide` teaches compiles, and its tests pass.
#[test]
fn the_guide_compiles() {
    let sandbox = Sandbox::new("guide");
    let guide = std::fs::read_to_string(corpus().join("../docs/guide.md")).expect("guide");
    for (index, block) in guide.split("```ray\n").skip(1).enumerate() {
        let source = block.split("\n```").next().expect("block");
        let name = format!("guide{index}.ray");
        sandbox.write(&name, &format!("{source}\n"));
        let command = if source.contains("function main") { "check" } else { "test" };
        let output = sandbox.rayline(".", &[command, &name]);
        assert!(output.status.success(), "{source}\n{}", text(&output));
    }
}

/// So does every `ray` block of the agent skills. Blocks meant to fail are `text`.
#[test]
fn the_skills_compile() {
    let sandbox = Sandbox::new("skills");
    for skill in std::fs::read_dir(corpus().join("../skills")).expect("skills") {
        let skill = skill.expect("skill").path();
        let name = skill.file_name().expect("name").to_string_lossy().into_owned();
        let text_of = std::fs::read_to_string(skill.join("SKILL.md")).expect("SKILL.md");
        assert!(text_of.starts_with(&format!("---\nname: {name}\ndescription: ")), "{name}: frontmatter");
        for (index, block) in text_of.split("```ray\n").skip(1).enumerate() {
            let source = block.split("\n```").next().expect("block");
            let file = format!("{name}{index}.ray");
            sandbox.write(&file, &format!("{source}\n"));
            let command = if source.contains("function main") { "check" } else { "test" };
            let output = sandbox.rayline(".", &[command, &file]);
            assert!(output.status.success(), "{name}: {source}\n{}", text(&output));
        }
    }
}

/// A server goes on after a panic, so what was live has to be given back: the
/// sandbox counts allocations.
#[test]
fn a_panic_releases_what_was_live() {
    let sandbox = Sandbox::new("panic-release");
    sandbox.write(
        "p.ray",
        r#"
type Item { name: Text, tags: List<Text> }
type Shape = Dot | Line(name: Text)

function items(): List<Item> {
  return [Item(name: "a {1}", tags: ["x {2}"])]
}

function boom(): Text {
  list: List<Text> = []
  return list[3]
}

test "in a for over a temporary" {
  for item in items() {
    expect item.name == boom()
  }
}

test "in a closure" {
  prefix = "p {1}"
  names = items().map(item => "{prefix}{item.name}{boom()}")
  expect names.length == 1
}

test "in a match on a temporary" {
  match Line(name: "n {1}") {
    Line(name) => expect name == boom()
    Dot => {}
  }
}

test "in a map and a record" {
  value = {"k {1}": Item(name: "n {2}", tags: [boom()])}
  expect value.length == 1
}

test "nested calls" {
  expect items().map(i => i.name).join("{1}") == ["z {2}", boom()].join(",")
}

test "decimal division" {
  zero: Decimal = 0
  total = [1.5, 2.5].map(v => v * 2 + v / zero)
  expect total.length == 2
}

test "assigning through an index" {
  mutable rows = [["a {1}"]]
  rows[5] = ["b {2}"]
  expect rows.length == 1
}
"#,
    );
    let output = sandbox.rayline(".", &["test", "p.ray"]);
    assert!(text(&output).contains("0 passed, 7 failed"), "{}", text(&output));
    assert!(!text(&output).contains("leak:"), "{}", text(&output));
}

/// A mistake is reported where it is made, and nowhere after it.
#[test]
fn an_unknown_type_of_a_module_is_reported_without_echoes() {
    let sandbox = Sandbox::new("echoes");
    sandbox.write(
        "e.ray",
        "import console\nimport json\n\nfunction main() uses console {\n  for c in 5 {\n    console.write(c)\n  }\n  match \"1\".json<json.Parsed>() {\n    value: json.Parsed => console.write(value)\n    error: json.Error => console.write(error.message)\n  }\n}\n",
    );
    let output = text(&sandbox.rayline(".", &["check", "e.ray"]));
    assert!(output.contains("`json` has no public type `Parsed`"), "{output}");
    assert!(!output.contains("add `import json`") && !output.contains("cannot infer"), "{output}");
}
