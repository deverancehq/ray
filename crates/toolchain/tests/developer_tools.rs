//! `rayline bench`, `test --coverage` and `profile`.
mod common;

use common::{text, Sandbox};
use serde_json::Value;

const SOURCE: &str = "public function grade(n: Integer): Text {
  if n > 90 {
    return \"high\"
  }
  return \"low\"
}

function first<T>(items: List<T>): Integer {
  return items.length
}
";

fn project(name: &str) -> Sandbox {
    let sandbox = Sandbox::new(name);
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/index.ray", SOURCE);
    sandbox.write("source/index.test.ray", "test \"low\" {\n  expect grade(1) == \"low\"\n}\n");
    sandbox
}

fn json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {}", text(output)))
}

#[test]
fn benchmarks_run_only_under_bench() {
    let sandbox = project("tools-bench");
    let benches = "benchmark \"grading\" {\n  expect grade(95) == \"high\"\n}\n\nsuite \"broken\" {\n  benchmark \"wrong\" {\n    expect grade(1) == \"high\"\n  }\n}\n";
    sandbox.write("source/index.bench.ray", benches);

    let formatted = sandbox.rayline(".", &["format", "--check"]);
    assert!(formatted.status.success(), "{}", text(&formatted));

    let tests = json(&sandbox.rayline(".", &["test", "--json"]));
    assert_eq!(tests["tests"].as_array().map(Vec::len), Some(1), "{tests}");

    let output = sandbox.rayline(".", &["bench", "--json"]);
    assert!(!output.status.success());
    let report = json(&output);
    let found = &report["benchmarks"];
    assert_eq!(found[0]["name"], "grading", "{report}");
    assert_eq!(found[0]["status"], "passed");
    assert!(found[0]["median_ns"].as_f64().is_some_and(|ns| ns > 0.0), "{report}");
    assert_eq!(found[1]["name"], "broken: wrong");
    assert_eq!(found[1]["status"], "failed");

    // One file of the module names its benchmarks.
    let one = sandbox.rayline(".", &["bench", "source/index.ray", "--only", "grading"]);
    assert!(one.status.success(), "{}", text(&one));
    assert!(text(&one).contains("grading"), "{}", text(&one));
    let unknown = sandbox.rayline(".", &["bench", "--only", "nothing"]);
    assert!(text(&unknown).contains("there is no benchmark"), "{}", text(&unknown));
}

#[test]
fn coverage_lists_the_lines_no_test_runs() {
    let sandbox = project("tools-coverage");
    let output = sandbox.rayline(".", &["test", "--coverage", "--json"]);
    assert!(output.status.success(), "{}", text(&output));
    let coverage = json(&output)["coverage"].clone();
    let files = coverage["files"].as_array().expect("files");
    assert_eq!(files.len(), 1, "{coverage}");
    // Line 3 is in a branch not taken; line 8 is a generic nothing calls.
    assert_eq!(files[0]["uncovered"], serde_json::json!([3, 8]), "{coverage}");
    assert_eq!((coverage["covered"].as_u64(), coverage["lines"].as_u64()), (Some(2), Some(4)), "{coverage}");
}

#[test]
fn profile_says_why_it_cannot_sample() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = project("tools-profile");
    sandbox
        .write("source/main.ray", "import console\nimport source.index { grade }\n\nfunction main() uses console {\n  console.write(grade(1))\n}\n");
    sandbox.write("fake/perf", "#!/bin/sh\necho 'Access to performance monitoring is limited' >&2\nexit 255\n");
    let perf = sandbox.path.join("fake/perf");
    std::fs::set_permissions(&perf, std::fs::Permissions::from_mode(0o755)).expect("make executable");
    let path = format!("{}:{}", sandbox.path.join("fake").display(), std::env::var("PATH").unwrap_or_default());

    let output = sandbox.rayline_with(".", &["profile"], &[("PATH", &path)]);
    assert!(!output.status.success());
    let said = text(&output);
    assert!(said.contains("needs Linux `perf`") && said.contains("monitoring is limited"), "{said}");
}
