//! `tests/` mirrors `source/`: where tests may be written and what a path runs.
mod common;

use common::{text, Sandbox};

fn project(name: &str) -> Sandbox {
    let sandbox = Sandbox::new(name);
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", "function main() {}\n");
    sandbox.write("source/shop/price.ray", "function twice(x: Integer): Integer {\n  return x * 2\n}\n");
    sandbox.write("tests/shop/price.test.ray", "test \"twice\" {\n  expect twice(2) == 4\n}\n");
    sandbox.write("tests/main.test.ray", "test \"elsewhere\" {\n  expect 1 == 1\n}\n");
    sandbox
}

fn fails(sandbox: &Sandbox, args: &[&str], message: &str) {
    let output = sandbox.rayline(".", args);
    let said = text(&output);
    assert!(!output.status.success() && said.contains(message), "{args:?}: {said}");
}

#[test]
fn a_path_runs_the_tests_that_mirror_it() {
    let sandbox = project("layout-paths");
    sandbox.write("source/bare.ray", "");
    for path in ["source/shop", "source/shop/price.ray", "tests/shop", "tests/shop/price.test.ray"] {
        let output = sandbox.rayline(".", &["test", path, "--no-cache"]);
        let said = text(&output);
        assert!(output.status.success() && said.contains("1 passed, 0 failed"), "{path}: {said}");
    }
    for path in ["source", "tests", "."] {
        let said = text(&sandbox.rayline(".", &["test", path, "--no-cache"]));
        assert!(said.contains("2 passed, 0 failed"), "{path}: {said}");
    }
    fails(&sandbox, &["test", "source/bare.ray"], "they go in `tests/bare.test.ray`");
    fails(&sandbox, &["test", "source/none"], "does not exist");
}

#[test]
fn a_file_or_test_out_of_place_is_an_error() {
    let sandbox = project("layout-errors");
    // Cached verdicts must not hide it.
    assert!(sandbox.rayline(".", &["test"]).status.success());
    for (file, body, message) in [
        ("source/shop/other.ray", "test \"x\" {\n  expect 1 == 1\n}\n", "`tests/shop/other.test.ray`"),
        ("source/main.test.ray", "", "move this file to `tests/main.test.ray`"),
        ("tests/gone.test.ray", "", "`source/gone.ray`, which does not exist"),
        ("tests/shop/helper.ray", "", "rename this one to `tests/shop/helper.test.ray`"),
    ] {
        sandbox.write(file, body);
        for command in ["test", "check", "build"] {
            fails(&sandbox, &[command], message);
        }
        std::fs::remove_file(sandbox.path.join(file)).expect("remove");
        assert!(sandbox.rayline(".", &["check"]).status.success());
    }
}
