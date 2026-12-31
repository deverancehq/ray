//! Strict checks, audit, cost reports, fixtures and typed permission errors.
mod common;

use common::{text, Sandbox};
use serde_json::Value;

#[test]
fn strict_warnings_audit_json_and_differences() {
    let sandbox = Sandbox::new("workflow-audit");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n\n[dependencies]\nutil = { path = \"util\", allow = [\"files:data\", \"console\"] }\n");
    sandbox.write("util/rayline.toml", "[package]\nname = \"util\"\n");
    sandbox.write(
        "util/source/index.ray",
        "import files\n\npublic function read(path: Text): Text fails files.Error uses files(\"data\") {\n  return try files.read(path)\n}\n",
    );
    sandbox.write(
        "source/main.ray",
        "import console\nimport files\nimport util\n\nfunction helper(unused: Integer): Integer {\n  _kept = 1\n  return 2\n}\n\nfunction main() uses console, files(\"data\") {\n  console.write(helper(1))\n  match util.read(\"data/a.txt\") {\n    text: Text => console.write(text)\n    error: files.Error => console.write(error.message)\n  }\n}\n",
    );
    let normal = sandbox.rayline(".", &["check"]);
    assert!(normal.status.success(), "{}", text(&normal));
    assert!(!text(&normal).contains("warning[unused]"), "{}", text(&normal));

    let strict = sandbox.rayline(".", &["check", "--strict"]);
    assert!(strict.status.success(), "{}", text(&strict));
    assert!(text(&strict).contains("warning[unused]"), "{}", text(&strict));
    assert!(text(&strict).contains("unused"), "{}", text(&strict));

    let audit = sandbox.rayline(".", &["audit", "--json"]);
    assert!(audit.status.success(), "{}", text(&audit));
    let report: Value = serde_json::from_str(&String::from_utf8_lossy(&audit.stdout)).expect("audit JSON");
    let dynamic = report["dynamic"].as_array().expect("dynamic");
    assert!(dynamic.iter().any(|d| d["permission"] == "files"), "{report}");
    let packages = report["packages"].as_array().expect("packages");
    let util = packages.iter().find(|p| p["name"] == "util").expect("util package");
    assert_eq!(util["extraAllowed"], serde_json::json!(["console"]), "{report}");
    let functions = report["functions"].as_array().expect("functions");
    let read = functions.iter().find(|f| f["name"] == "read").expect("read");
    assert_eq!(read["declared"], serde_json::json!(["files(\"data\")"]), "{report}");

    let human = sandbox.rayline(".", &["audit"]);
    assert!(human.status.success(), "{}", text(&human));
    assert!(text(&human).contains("Dynamic destinations:"), "{}", text(&human));
}

#[test]
fn cost_reports_explain_and_measure_copies() {
    let sandbox = Sandbox::new("workflow-cost");
    sandbox.write(
        "cost.ray",
        "import console\n\nfunction main() uses console {\n  items = [1, 2, 3]\n  console.write(items)\n  console.write(items)\n}\n",
    );
    let built = sandbox.rayline(".", &["build", "--explain-cost", "cost.ray", "-o", "cost"]);
    assert!(built.status.success(), "{}", text(&built));
    assert!(text(&built).contains("potential copy") && text(&built).contains("main"), "{}", text(&built));
    let ran = sandbox.rayline(".", &["run", "--cost", "cost.ray"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert!(text(&ran).contains("copies:"), "{}", text(&ran));
    assert!(String::from_utf8_lossy(&ran.stderr).contains("copies:"), "{}", text(&ran));
}

#[test]
fn fixtures_drive_clock_randomness_and_http() {
    let sandbox = Sandbox::new("workflow-fixtures");
    sandbox.write(
        "fixture.ray",
        "import console\nimport http\nimport random\nimport time\n\nfunction main() uses console, network(\"example.com\"), random, clock {\n  console.write(time.now())\n  console.write(random.integer(minimum: 1, maximum: 100))\n  match http.get(\"https://example.com/hello\") {\n    reply: http.Response => console.write(\"{reply.status} {reply.body}\")\n    error: http.Error => console.write(error.message)\n  }\n}\n",
    );
    sandbox.write("responses.txt", "GET\thttps://example.com/hello\t201\thello fixture\n");
    let fixtures = sandbox.path.join("responses.txt").display().to_string();
    let env = [("RAY_CLOCK", "1700000000000"), ("RAY_RANDOM_SEED", "7"), ("RAY_HTTP_FIXTURES", fixtures.as_str())];
    let first = sandbox.rayline_with(".", &["run", "fixture.ray"], &env);
    assert!(first.status.success(), "{}", text(&first));
    let output = String::from_utf8_lossy(&first.stdout).into_owned();
    assert!(output.contains("1700000000000"), "{output}");
    assert!(output.contains("201 hello fixture"), "{output}");
    let second = sandbox.rayline_with(".", &["run", "fixture.ray"], &env);
    assert_eq!(String::from_utf8_lossy(&second.stdout), output, "{}", text(&second));
}

#[test]
fn json_contract_covers_check_test_build_and_run() {
    let sandbox = Sandbox::new("workflow-json");
    sandbox.write(
        "main.ray",
        "import console\n\nfunction main() uses console {\n  console.write(\"hi\")\n}\n\ntest \"ok\" {\n  expect 1 == 1\n}\n",
    );
    let parse = |args: &[&str]| {
        let output = sandbox.rayline(".", args);
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        serde_json::from_str::<Value>(&String::from_utf8_lossy(&output.stdout)).expect("JSON")
    };
    let checked = parse(&["check", "--json", "main.ray"]);
    assert_eq!(checked["ok"], true);
    assert!(checked["diagnostics"].is_array(), "{checked}");
    let tested = parse(&["test", "--json", "main.ray"]);
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["tests"][0]["name"], "ok", "{tested}");
    assert_eq!(tested["tests"][0]["status"], "passed", "{tested}");
    let built = parse(&["build", "--json", "main.ray", "-o", "app"]);
    assert_eq!(built["ok"], true, "{built}");
    assert!(built["output"].as_str().is_some_and(|p| p.ends_with("app")), "{built}");
    let ran = parse(&["run", "--json", "main.ray"]);
    assert_eq!(ran["ok"], true, "{ran}");
    assert_eq!(ran["exitCode"], 0, "{ran}");
    assert_eq!(ran["stdout"], "hi\n", "{ran}");

    // Compile errors are JSON in every command and make the exit status fail.
    sandbox.write("bad.ray", "function main() {\n  x: Integer = \"no\"\n}\n");
    for args in [
        &["check", "--json", "bad.ray"][..],
        &["test", "--json", "bad.ray"][..],
        &["build", "--json", "bad.ray"][..],
        &["run", "--json", "bad.ray"][..],
    ] {
        let output = sandbox.rayline(".", args);
        assert!(!output.status.success(), "{args:?}");
        let value: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).expect("JSON");
        assert_eq!(value["ok"], false, "{value}");
        assert!(value["diagnostics"].as_array().is_some_and(|d| !d.is_empty()), "{value}");
    }
    let bad_audit = sandbox.rayline(".", &["audit", "--json", "bad.ray"]);
    assert!(!bad_audit.status.success());
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&bad_audit.stdout)).expect("JSON");
    assert_eq!(value["ok"], false, "{value}");
    assert!(value["diagnostics"].as_array().is_some_and(|d| !d.is_empty()), "{value}");

    sandbox.write("failing.ray", "test \"no\" {\n  expect 1 == 2\n}\n");
    let failing = sandbox.rayline(".", &["test", "--json", "failing.ray"]);
    assert!(!failing.status.success());
    let value: Value = serde_json::from_str(&String::from_utf8_lossy(&failing.stdout)).expect("JSON");
    assert_eq!(value["ok"], false);
    assert_eq!(value["tests"][0]["status"], "failed", "{value}");
    assert!(value["tests"][0]["message"].as_str().is_some_and(|m| m.contains("expect")), "{value}");
}

fn profile(output: &std::process::Output) -> Value {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let line = stderr.lines().rev().find(|line| line.starts_with('{')).unwrap_or_else(|| panic!("profile: {stderr}"));
    serde_json::from_str(line).expect("profile JSON")
}

#[test]
fn artifact_cache_skips_check_codegen_and_clang() {
    let sandbox = Sandbox::new("workflow-artifact");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let source =
        |text: &str| format!("import console\n\nfunction main() uses console {{\n  console.write(\"{text}\")\n}}\n");
    sandbox.write("source/main.ray", &source("one"));
    let built = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(built.status.success(), "{}", text(&built));
    let first = profile(&built);
    assert_eq!(first["metrics"]["artifact_hit"], 0, "{first}");
    assert!(first["phases"]["check"].as_u64().is_some(), "{first}");

    let run = |binary: &str| {
        let output = std::process::Command::new(sandbox.path.join(binary)).output().expect("run");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert_eq!(run("target/ray/release/demo"), "one\n");

    let again = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(again.status.success(), "{}", text(&again));
    let second = profile(&again);
    assert_eq!(second["metrics"]["artifact_hit"], 1, "{second}");
    assert!(second["phases"].get("check").is_none(), "{second}");

    sandbox.write("source/main.ray", &source("two"));
    let edited = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(edited.status.success(), "{}", text(&edited));
    assert_eq!(profile(&edited)["metrics"]["artifact_hit"], 0);
    assert_eq!(run("target/ray/release/demo"), "two\n");

    sandbox.write("source/main.ray", &source("one"));
    let reverted = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(reverted.status.success(), "{}", text(&reverted));
    assert_eq!(profile(&reverted)["metrics"]["artifact_hit"], 1);
    assert_eq!(run("target/ray/release/demo"), "one\n");

    let bypass = sandbox.rayline_with(".", &["build", "--self-profile-json"], &[("RAYLINE_NO_CACHE", "1")]);
    assert!(bypass.status.success(), "{}", text(&bypass));
    assert_eq!(profile(&bypass)["metrics"]["artifact_hit"], 0);
}

#[test]
fn shard_object_cache_reuses_unchanged_functions() {
    let sandbox = Sandbox::new("workflow-shards");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let source = |a: &str| {
        format!(
            "import console\n\nfunction a(): Text {{ return \"{a}\" }}\nfunction b(): Text {{ return \"b\" }}\n\nfunction main() uses console {{\n  console.write(a())\n  console.write(b())\n}}\n"
        )
    };
    sandbox.write("source/main.ray", &source("a"));
    let env = [("RAYLINE_SHARD_SIZE", "1")];
    let built = sandbox.rayline_with(".", &["build", "--self-profile-json"], &env);
    assert!(built.status.success(), "{}", text(&built));
    let first = profile(&built);
    assert!(first["metrics"]["shards"].as_i64().is_some_and(|n| n > 1), "{first}");
    assert!(first["metrics"]["object_misses"].as_i64().is_some_and(|n| n > 0), "{first}");
    let binary_output = |output: &std::process::Output| {
        let run = std::process::Command::new(sandbox.path.join("target/ray/release/demo")).output().expect("run");
        (output.status.success(), String::from_utf8_lossy(&run.stdout).into_owned())
    };
    assert_eq!(binary_output(&built), (true, "a\nb\n".into()));

    sandbox.write("source/main.ray", &source("A"));
    let edited = sandbox.rayline_with(".", &["build", "--self-profile-json"], &env);
    assert!(edited.status.success(), "{}", text(&edited));
    let metrics = &profile(&edited)["metrics"];
    assert!(metrics["object_hits"].as_i64().is_some_and(|n| n > 0), "{metrics}");
    assert!(metrics["object_misses"].as_i64().is_some_and(|n| n > 0), "{metrics}");
    assert_eq!(binary_output(&edited), (true, "A\nb\n".into()));
}

#[test]
fn manifest_incremental_build_and_structural_fallback() {
    let sandbox = Sandbox::new("workflow-manifest");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let math = |body: &str| format!("public function value(x: Integer): Integer {{\n  return {body}\n}}\n");
    let main =
        "import console\nimport source.math\n\nfunction main() uses console {\n  console.write(math.value(21))\n}\n";
    sandbox.write("source/math.ray", &math("x * 2"));
    sandbox.write("source/main.ray", main);
    let env = [("RAYLINE_SHARD_SIZE", "1")];
    let binary = sandbox.path.join("target/ray/release/demo");
    let build = |expected: &str, edit: &dyn Fn(&std::process::Output) -> Value| {
        let output = sandbox.rayline_with(".", &["build", "--self-profile-json"], &env);
        assert!(output.status.success(), "{}", text(&output));
        let run = std::process::Command::new(&binary).output().expect("run");
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected);
        edit(&output)
    };
    let first = build("42\n", &profile);
    assert!(first["metrics"]["incremental"].is_null(), "{first}");

    sandbox.write("source/math.ray", &math("x + x"));
    let edited = build("42\n", &profile);
    assert_eq!(edited["metrics"]["incremental"], 1, "{edited}");
    assert!(edited["metrics"]["shard_hits"].as_i64().is_some_and(|n| n > 0), "{edited}");

    // A signature change is structural and must take the full-build fallback.
    sandbox.write("source/math.ray", "public function value(x: Integer, y: Integer): Integer {\n  return x + y\n}\n");
    sandbox.write(
        "source/main.ray",
        "import console\nimport source.math\n\nfunction main() uses console {\n  console.write(math.value(x: 20, y: 2))\n}\n",
    );
    let fallback = build("22\n", &profile);
    assert!(fallback["metrics"]["incremental"].is_null(), "{fallback}");
}

#[test]
fn foreign_functions_call_c_and_need_the_ffi_permission() {
    let sandbox = Sandbox::new("workflow-ffi");
    sandbox.write(
        "ffi.ray",
        "import console\n\nforeign function strlen(text: Text): Integer from \"c\"\n\nforeign function abs(value: Integer): Integer from \"c\"\n\nforeign function strerror(code: Integer): Text from \"c\" as \"strerror\"\n\nforeign function sqrt(value: Float): Float from \"m\"\n\nfunction main() uses console, ffi {\n  console.write(strlen(\"hello ffi\"))\n  console.write(abs(-42))\n  console.write(strerror(0))\n  console.write(sqrt(9.0))\n}\n",
    );
    let ran = sandbox.rayline(".", &["run", "ffi.ray"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "9\n42\nSuccess\n3\n");
    assert!(sandbox.rayline(".", &["format", "--check", "ffi.ray"]).status.success());

    sandbox.write(
        "denied.ray",
        "import console\n\nforeign function abs(value: Integer): Integer from \"c\"\n\nfunction main() uses console {\n  console.write(abs(-1))\n}\n",
    );
    let denied = sandbox.rayline(".", &["check", "denied.ray"]);
    assert!(!denied.status.success());
    assert!(text(&denied).contains("missing permission `ffi`"), "{}", text(&denied));

    sandbox.write(
        "badtype.ray",
        "foreign function bad(value: List<Integer>): Integer from \"c\"\n\nfunction main() {\n}\n",
    );
    let bad = sandbox.rayline(".", &["check", "badtype.ray"]);
    assert!(!bad.status.success());
    assert!(text(&bad).contains("cannot cross the foreign boundary"), "{}", text(&bad));
}

#[test]
fn dynamic_permission_denials_are_typed() {
    let sandbox = Sandbox::new("workflow-permission");
    sandbox.write(
        "main.ray",
        "import console\nimport files\nimport process\n\nfunction main() uses console, files(\"data\"), process {\n  path = process.arguments().get(0) or \"data/kept.txt\"\n  match files.read(path) {\n    text: Text => console.write(text)\n    error: files.Error => console.write(error.message)\n  }\n}\n",
    );
    let denied = sandbox.rayline(".", &["run", "main.ray", "--", "secret.txt"]);
    assert!(!denied.status.success(), "{}", text(&denied));
    assert!(text(&denied).contains("error[permission]"), "{}", text(&denied));
    assert!(text(&denied).contains("no permission to use the file `secret.txt`"), "{}", text(&denied));
}
