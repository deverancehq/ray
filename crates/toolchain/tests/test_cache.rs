//! Automatic test selection and the persistent verdict cache.
mod common;

use common::{text, Sandbox};
use serde_json::Value;
use std::collections::BTreeMap;

fn run_json(sandbox: &Sandbox, args: &[&str]) -> (bool, Value, String) {
    let output = sandbox.rayline(".", args);
    let full = text(&output);
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|e| panic!("expected JSON for {args:?}: {e}\n{full}"));
    (output.status.success(), value, full)
}

fn statuses(value: &Value) -> BTreeMap<String, String> {
    value["tests"]
        .as_array()
        .expect("tests array")
        .iter()
        .map(|test| {
            (test["name"].as_str().expect("name").to_string(), test["status"].as_str().expect("status").to_string())
        })
        .collect()
}

fn status_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(name, status)| ((*name).to_string(), (*status).to_string())).collect()
}

#[test]
fn pure_tests_cache_by_transitive_content_cone() {
    let sandbox = Sandbox::new("test-cache-cones");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let a = |value: i64| {
        format!("public function value(): Integer {{\n  return {value}\n}}\n\ntest \"a\" {{\n  expect value() == {value}\n}}\n")
    };
    sandbox.write("source/a.ray", &a(1));
    sandbox.write(
        "source/b.ray",
        "public function value(): Integer {\n  return 2\n}\n\ntest \"b\" {\n  expect value() == 2\n}\n",
    );
    sandbox.write("source/c.ray", "import source.a\n\ntest \"c\" {\n  expect a.value() > 0\n}\n");

    let (ok, first, full) = run_json(&sandbox, &["test", "--json"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&first), status_map(&[("a", "passed"), ("b", "passed"), ("c", "passed")]), "{first}");

    // All cached: no compile and no process run.
    let binary = sandbox.path.join("target/ray/test/demo");
    std::fs::remove_file(&binary).expect("remove test binary");
    let (ok, second, full) = run_json(&sandbox, &["test", "--json"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&second), status_map(&[("a", "cached"), ("b", "cached"), ("c", "cached")]), "{second}");
    assert_eq!(second["output"], "", "{second}");
    assert!(!binary.exists(), "cached run must not compile or restore the binary");
    let cache = sandbox.path.join("target/ray/test-cache");
    let content = std::fs::read_to_string(&cache).expect("verdict cache");
    assert!(content.starts_with("rayline-test-cache-v1\n"), "{content}");

    // Editing A reruns A and its transitive dependent C, while B stays cached.
    sandbox.write("source/a.ray", &a(10));
    let (ok, edited, full) = run_json(&sandbox, &["test", "--json"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&edited), status_map(&[("a", "passed"), ("b", "cached"), ("c", "passed")]), "{edited}");

    // Reverting A reuses the verdict from the earlier state.
    sandbox.write("source/a.ray", &a(1));
    let (ok, reverted, full) = run_json(&sandbox, &["test", "--json"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&reverted), status_map(&[("a", "cached"), ("b", "cached"), ("c", "cached")]), "{reverted}");
}

#[test]
fn impure_console_and_parallel_tests_always_run() {
    let sandbox = Sandbox::new("test-cache-purity");
    sandbox.write(
        "main.ray",
        "import console\n\nfunction one(): Integer {\n  return 1\n}\n\ntest \"pure\" {\n  expect one() == 1\n}\n\ntest \"console\" uses console {\n  console.write(\"side\\n\")\n  expect one() == 1\n}\n\ntest \"parallel\" {\n  parallel {\n    x = one()\n  }\n  expect x == 1\n}\n",
    );

    let (ok, first, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(
        statuses(&first),
        status_map(&[("pure", "passed"), ("console", "passed"), ("parallel", "passed")]),
        "{first}"
    );

    let (ok, second, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(
        statuses(&second),
        status_map(&[("pure", "cached"), ("console", "passed"), ("parallel", "passed")]),
        "{second}"
    );
    assert!(second["output"].as_str().is_some_and(|out| out.contains("side")), "{second}");
}

#[test]
fn failing_tests_are_never_cached_and_fixes_are() {
    let sandbox = Sandbox::new("test-cache-failure");
    sandbox.write("main.ray", "test \"fails\" {\n  expect 1 == 2\n}\n");
    let cache = sandbox.path.join("target/ray/test-cache");

    let (ok, first, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(!ok, "{full}");
    assert_eq!(statuses(&first), status_map(&[("fails", "failed")]), "{first}");
    assert_eq!(std::fs::read_to_string(&cache).expect("cache header").lines().count(), 1);

    let (ok, second, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(!ok, "{full}");
    assert_eq!(statuses(&second), status_map(&[("fails", "failed")]), "{second}");

    sandbox.write("main.ray", "test \"fails\" {\n  expect 1 == 1\n}\n");
    let (ok, fixed, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&fixed), status_map(&[("fails", "passed")]), "{fixed}");
    let cached = std::fs::read_to_string(&cache).expect("cache");
    assert_eq!(cached.lines().count(), 2, "{cached}");
    let key = cached.lines().nth(1).expect("key");
    assert_eq!(key.len(), 64, "{cached}");

    let (ok, again, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&again), status_map(&[("fails", "cached")]), "{again}");
    assert_eq!(std::fs::read_to_string(&cache).expect("cache"), cached);

    // A compilation/check failure must not touch the cache.
    sandbox.write("main.ray", "test \"fails\" {\n  expect 1 ==\n}\n");
    let (ok, broken, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(!ok, "{full}");
    assert_eq!(broken["ok"], false, "{broken}");
    assert_eq!(std::fs::read_to_string(&cache).expect("cache"), cached);
}

#[test]
fn all_no_cache_and_only_flags() {
    let sandbox = Sandbox::new("test-cache-flags");
    sandbox.write(
        "main.ray",
        "test \"one\" {\n  expect 1 == 1\n}\n\ntest \"two\" {\n  expect 2 == 2\n}\n\ntest \"three\" {\n  expect 3 == 3\n}\n",
    );
    let cache = sandbox.path.join("target/ray/test-cache");

    let (ok, no_cache, full) = run_json(&sandbox, &["test", "--json", "--no-cache", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(
        statuses(&no_cache),
        status_map(&[("one", "passed"), ("two", "passed"), ("three", "passed")]),
        "{no_cache}"
    );
    assert!(!cache.exists(), "--no-cache must not write the verdict cache");

    let (ok, first, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&first), status_map(&[("one", "passed"), ("two", "passed"), ("three", "passed")]), "{first}");
    let (ok, cached, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&cached), status_map(&[("one", "cached"), ("two", "cached"), ("three", "cached")]), "{cached}");

    let (ok, all, full) = run_json(&sandbox, &["test", "--json", "--all", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&all), status_map(&[("one", "passed"), ("two", "passed"), ("three", "passed")]), "{all}");
    let (ok, reaching, full) = run_json(&sandbox, &["test", "--json", "--all-reaching", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(
        statuses(&reaching),
        status_map(&[("one", "passed"), ("two", "passed"), ("three", "passed")]),
        "{reaching}"
    );

    let before = std::fs::read(&cache).expect("cache bytes");
    let bypass = sandbox.rayline_with(".", &["test", "--json", "main.ray"], &[("RAYLINE_NO_CACHE", "1")]);
    assert!(bypass.status.success(), "{}", text(&bypass));
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&bypass.stdout)).expect("JSON");
    assert_eq!(statuses(&value), status_map(&[("one", "passed"), ("two", "passed"), ("three", "passed")]), "{value}");
    assert_eq!(std::fs::read(&cache).expect("cache bytes"), before);

    let (ok, only, full) = run_json(&sandbox, &["test", "--json", "--only", "one", "--only", "three", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&only), status_map(&[("one", "passed"), ("three", "passed")]), "{only}");

    let (ok, missing, full) = run_json(&sandbox, &["test", "--json", "--only", "nope", "main.ray"]);
    assert!(!ok, "{full}");
    assert_eq!(missing["ok"], false, "{missing}");
    assert!(missing["error"].as_str().is_some_and(|e| e.contains("there is no test")), "{missing}");
    assert!(missing["tests"].as_array().is_some_and(Vec::is_empty), "{missing}");

    let missing_value = sandbox.rayline(".", &["test", "main.ray", "--only"]);
    assert!(!missing_value.status.success());
    let output = text(&missing_value);
    assert!(output.contains("usage") || output.contains("needs the name"), "{output}");
}

#[test]
fn runtime_filter_runs_only_selected_tests_and_cleans_up() {
    let sandbox = Sandbox::new("test-cache-filter");
    sandbox.write("main.ray", "test \"chosen\" {\n  expect 1 == 1\n}\n\ntest \"other\" {\n  expect 1 == 2\n}\n");

    let (ok, value, full) = run_json(&sandbox, &["test", "--json", "--only", "chosen", "main.ray"]);
    assert!(ok, "{full}");
    assert_eq!(statuses(&value), status_map(&[("chosen", "passed")]), "{value}");
    assert_eq!(value["tests"].as_array().expect("tests").len(), 1, "{value}");
    let directory = sandbox.path.join("target/ray/test");
    if let Ok(entries) = std::fs::read_dir(&directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains(".filter."), "leftover filter file: {name}");
            assert!(!name.contains(".results."), "leftover results file: {name}");
        }
    }

    // Without --only the cached passing test is skipped and the unselected failing test runs.
    let (ok, both, full) = run_json(&sandbox, &["test", "--json", "main.ray"]);
    assert!(!ok, "{full}");
    assert_eq!(statuses(&both), status_map(&[("chosen", "cached"), ("other", "failed")]), "{both}");
}

#[test]
fn human_output_keeps_executed_lines_and_inserts_cached_lines() {
    let sandbox = Sandbox::new("test-cache-human");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let a = |value: i64| {
        format!("public function value(): Integer {{\n  return {value}\n}}\n\ntest \"a\" {{\n  expect value() == {value}\n}}\n")
    };
    sandbox.write("source/a.ray", &a(1));
    sandbox.write(
        "source/b.ray",
        "public function value(): Integer {\n  return 2\n}\n\ntest \"b\" {\n  expect value() == 2\n}\n",
    );

    let first = sandbox.rayline(".", &["test"]);
    assert!(first.status.success(), "{}", text(&first));
    assert_eq!(String::from_utf8_lossy(&first.stdout), "ok     a\nok     b\n\n2 passed, 0 failed\n");

    let second = sandbox.rayline(".", &["test"]);
    assert!(second.status.success(), "{}", text(&second));
    assert_eq!(
        String::from_utf8_lossy(&second.stdout),
        "ok     a (cached)\nok     b (cached)\n\n0 passed, 0 failed, 2 cached\n"
    );

    sandbox.write("source/a.ray", &a(5));
    let mixed = sandbox.rayline(".", &["test"]);
    assert!(mixed.status.success(), "{}", text(&mixed));
    assert_eq!(String::from_utf8_lossy(&mixed.stdout), "ok     a\nok     b (cached)\n\n1 passed, 0 failed, 1 cached\n");

    let only = sandbox.rayline(".", &["test", "--only", "a"]);
    assert!(only.status.success(), "{}", text(&only));
    assert_eq!(String::from_utf8_lossy(&only.stdout), "ok     a\n\n1 passed, 0 failed\n");
}
