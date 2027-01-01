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
fn substitutes_replace_clock_randomness_and_http() {
    let sandbox = Sandbox::new("workflow-substitutes");
    sandbox.write(
        "with.ray",
        "import http\nimport random\nimport time\n\ntest \"substituted\" with http.fake([http.fakeReply(url: \"https://example.com/hello\", status: 201, body: \"hello\")]), time.fixed(time.Instant(1700000000000)), random.seeded(7) {\n  expect Integer(time.now()) == 1700000000000\n  first = random.integer(minimum: 1, maximum: 1000000)\n  expect first > 0\n  match http.get(\"https://example.com/hello\") {\n    reply: http.Response => expect reply.status == 201\n    error: http.Error => expect error.message == \"\"\n  }\n}\n",
    );
    let first = sandbox.rayline(".", &["test", "with.ray"]);
    assert!(first.status.success(), "{}", text(&first));
    // A binary built for release has no way in: the variables do nothing.
    sandbox.write(
        "main.ray",
        "import console\nimport time\n\nfunction main() uses console, clock {\n  console.write(Integer(time.now()) > 1700000000000)\n}\n",
    );
    let run = sandbox.rayline_with(".", &["run", "main.ray"], &[("RAY_CLOCK", "0")]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "true\n", "{}", text(&run));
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
    assert_eq!(run("build/release/demo"), "one\n");

    let again = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(again.status.success(), "{}", text(&again));
    let second = profile(&again);
    assert_eq!(second["metrics"]["artifact_hit"], 1, "{second}");
    assert!(second["phases"].get("check").is_none(), "{second}");

    sandbox.write("source/main.ray", &source("two"));
    let edited = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(edited.status.success(), "{}", text(&edited));
    assert_eq!(profile(&edited)["metrics"]["artifact_hit"], 0);
    assert_eq!(run("build/release/demo"), "two\n");

    sandbox.write("source/main.ray", &source("one"));
    let reverted = sandbox.rayline(".", &["build", "--self-profile-json"]);
    assert!(reverted.status.success(), "{}", text(&reverted));
    assert_eq!(profile(&reverted)["metrics"]["artifact_hit"], 1);
    assert_eq!(run("build/release/demo"), "one\n");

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
        let run = std::process::Command::new(sandbox.path.join("build/release/demo")).output().expect("run");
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
    let binary = sandbox.path.join("build/release/demo");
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

    sandbox.write("badtype.ray", "foreign function bad(value: Decimal): Integer from \"c\"\n\nfunction main() {\n}\n");
    let bad = sandbox.rayline(".", &["check", "badtype.ray"]);
    assert!(!bad.status.success());
    assert!(text(&bad).contains("cannot cross the foreign boundary"), "{}", text(&bad));
}

/// What cannot cross, and a callback C must not make, stop the program.
#[test]
fn the_c_boundary_stops_the_program_instead_of_corrupting_it() {
    let sandbox = Sandbox::new("workflow-ffi-stops");
    sandbox.write(
        "stops.c",
        r#"
#include <pthread.h>
#include <stdint.h>
typedef void (*listener)(uint32_t, void *);
static listener stored;
static void *stored_data;
void listen_for(listener f, void *data) { stored = f; stored_data = data; }
void emit(uint32_t value) { stored(value, stored_data); }
static void *run(void *value) { emit(*(uint32_t *)value); return 0; }
void emit_elsewhere(uint32_t value) {
    pthread_t thread;
    pthread_create(&thread, 0, run, &value);
    pthread_join(thread, 0);
}
int8_t same(int8_t v) { return v; }
uint64_t huge(void) { return UINT64_MAX; }
const char *nothing(void) { return 0; }
"#,
    );
    let library = sandbox.path.join("libstops.so");
    let built = std::process::Command::new("clang")
        .args(["-shared", "-fPIC", "-pthread", "-o"])
        .arg(&library)
        .arg(sandbox.path.join("stops.c"))
        .status()
        .expect("run clang");
    assert!(built.success());
    sandbox.write(
        "stops.ray",
        r#"import console
import ffi
import process

foreign function same(value: Signed8): Signed8 from "./libstops.so"

foreign function huge(): Unsigned64 from "./libstops.so"

foreign function nothing(): Text from "./libstops.so"

foreign function listen(listener: Retained<(Unsigned32, UserData) => Unit>, data: UserData)
  from "./libstops.so" as "listen_for"

foreign function emit(value: Unsigned32) from "./libstops.so"

foreign function emitElsewhere(value: Unsigned32) from "./libstops.so" as "emit_elsewhere"

function main() uses console, ffi, process {
  case = process.arguments().get(0) or ""
  registration = ffi.retain((value: Integer) => {
    items = [1]
    console.write(items[value])
  })
  listen(registration)
  console.write("ready")
  if case == "range" {
    console.write(same(128))
  }
  if case == "unsigned" {
    console.write(huge())
  }
  if case == "null" {
    console.write(nothing())
  }
  if case == "panic" {
    emit(7)
  }
  if case == "thread" {
    emitElsewhere(0)
  }
  registration.release()
  if case == "released" {
    emit(0)
  }
  if case == "twice" {
    registration.release()
  }
}
"#,
    );
    for (case, message) in [
        ("range", "does not fit the C integer"),
        ("unsigned", "does not fit Integer"),
        ("null", "null Text"),
        ("panic", "index out of range"),
        ("thread", "a thread other than the one that registered it"),
        ("released", "after its release"),
        ("twice", "after its release"),
    ] {
        let ran = sandbox.rayline(".", &["run", "stops.ray", "--", case]);
        assert_eq!(ran.status.code(), Some(101), "{case}: {}", text(&ran));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "ready\n", "{case}");
        assert!(text(&ran).contains(message), "{case}: {}", text(&ran));
    }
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

/// Lambdas and generic instances are numbered as if checked one by one, and a
/// body that makes a type is checked in order.
#[test]
fn checking_on_threads_gives_the_serial_result() {
    let sandbox = Sandbox::new("workflow-threads");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    let mut source = String::from(
        "import console\n\ntype Box<T> { value: T }\n\nfunction same<T>(value: T): T {\n  return value\n}\n\nfunction main() uses console {\n  console.write(total0() + total1() + total2())\n}\n",
    );
    for i in 0..3 {
        source.push_str(&format!(
            "\nfunction total{i}(): Integer {{\n  boxed = Box(value: same(value: {i}))\n  mutable sum = boxed.value\n  for value in [1, 2].map(v => v * same(value: 10)) {{\n    sum = sum + value\n  }}\n  return sum\n}}\n"
        ));
    }
    sandbox.write("source/main.ray", &source);
    let threads = [("RAYLINE_PARALLEL_CHECK", "1")];
    let built = sandbox.rayline_with(".", &["build"], &threads);
    assert!(built.status.success(), "{}", text(&built));
    let run = std::process::Command::new(sandbox.path.join("build/release/demo")).output().expect("run");
    assert_eq!(String::from_utf8_lossy(&run.stdout), "93\n");

    sandbox.write("source/main.ray", &source.replace("return sum", "return missing"));
    let serial = sandbox.rayline_with(".", &["check"], &[("RAYLINE_JOBS", "1")]);
    let parallel = sandbox.rayline_with(".", &["check"], &threads);
    assert!(!parallel.status.success(), "{}", text(&parallel));
    assert_eq!(text(&serial), text(&parallel));
}

#[test]
fn testing_a_file_of_a_project_builds_with_the_project() {
    let sandbox = Sandbox::new("workflow-test-file");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/words.ray", "public function word(): Text {\n  return \"hi\"\n}\n");
    sandbox.write(
        "source/functions/greeting.ray",
        "import source.words\n\npublic function greet(): Text {\n  return words.word()\n}\n",
    );
    sandbox.write("source/functions/greeting.test.ray", "test \"greets\" {\n  expect greet() == \"hi\"\n}\n");
    sandbox.write("source/other.test.ray", "test \"elsewhere\" {\n  expect 1 == 2\n}\n");
    sandbox.write("source/other.ray", "");
    for file in ["source/functions/greeting.ray", "source/functions/greeting.test.ray"] {
        let tested = sandbox.rayline(".", &["test", file, "--no-cache"]);
        assert!(tested.status.success(), "{}", text(&tested));
        assert!(text(&tested).contains("1 passed, 0 failed"), "{}", text(&tested));
    }
    assert!(!sandbox.path.join("source/functions/build").exists());
}

#[test]
fn clean_removes_build_output_and_nothing_else() {
    let sandbox = Sandbox::new("workflow-clean");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", "function main() {}\n");
    sandbox.write("source/build/kept.ray", "");
    sandbox.write("build/other/kept", "");
    sandbox.write("web/build/release/bundle.js", "");
    sandbox.write("scripts/build/artifacts/old.bin", "");
    assert!(sandbox.rayline(".", &["build"]).status.success());
    assert!(sandbox.path.join("build/release/demo").exists());

    let cleaned = sandbox.rayline(".", &["clean"]);
    assert!(cleaned.status.success(), "{}", text(&cleaned));
    assert!(!sandbox.path.join("build/release").exists());
    assert!(!sandbox.path.join("scripts/build").exists());
    assert!(sandbox.path.join("build/other/kept").exists());
    assert!(sandbox.path.join("web/build/release/bundle.js").exists());
    assert!(sandbox.path.join("source/build/kept.ray").exists());
    assert!(text(&sandbox.rayline(".", &["clean"])).contains("nothing to clean"));
}

#[test]
fn a_new_project_and_a_new_package_pass_their_tests() {
    let sandbox = Sandbox::new("workflow-new");
    for (kind, name, module) in [("project", "demo", "main"), ("package", "kit", "index")] {
        let made = sandbox.rayline(".", &["new", kind, name]);
        assert!(made.status.success(), "{}", text(&made));
        assert!(sandbox.path.join(format!("{name}/source/{module}.test.ray")).exists());
        for command in [&["check"][..], &["format", "--check"], &["test"]] {
            let done = sandbox.rayline(name, command);
            assert!(done.status.success(), "{}", text(&done));
        }
    }
    assert!(!sandbox.rayline(".", &["new", "package"]).status.success());
}

#[test]
fn runs_a_task_with_the_modules_of_the_project() {
    let sandbox = Sandbox::new("workflow-task");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", "function main() {}\n");
    sandbox.write("source/words.ray", "public function word(): Text {\n  return \"seeded\"\n}\n");
    sandbox.write(
        "tasks/seed.ray",
        "import console\nimport process\nimport source.words\n\nfunction main() uses console, process {\n  console.write(words.word())\n  console.write(process.arguments().join(\",\"))\n}\n",
    );
    let documented = "/// Prints the seed.\n/// And its arguments.\nfunction main() {}\n";
    sandbox.write("tasks/documented.ray", documented);
    let listed = text(&sandbox.rayline(".", &["task"]));
    assert!(listed.contains("  documented: Prints the seed.\n              And its arguments.\n  seed\n"), "{listed}");
    let listed = text(&sandbox.rayline(".", &["task", "--json"]));
    assert!(listed.contains("Prints the seed.\\nAnd its arguments."), "{listed}");
    let ran = sandbox.rayline("source", &["task", "seed", "--", "a", "b"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert!(text(&ran).contains("seeded\na,b"), "{}", text(&ran));
    // The project's own `main` is still the one that builds.
    let built = sandbox.rayline(".", &["run"]);
    assert!(built.status.success() && !text(&built).contains("seeded"), "{}", text(&built));

    sandbox.write("tasks/seed.ray", "function main() {\n  console.write(1)\n}\n");
    let broken = sandbox.rayline(".", &["task", "seed"]);
    assert!(!broken.status.success());
    assert!(text(&broken).contains("tasks/seed.ray"), "{}", text(&broken));
    assert!(!sandbox.rayline(".", &["task", "nothing"]).status.success());
}

#[test]
fn runs_a_program_without_arguments() {
    let sandbox = Sandbox::new("workflow-no-arguments");
    sandbox.write(
        "main.ray",
        "import console\nimport process\n\nfunction main() uses console, process(\"echo\") {\n  match process.run(\"echo\") {\n    result: process.Result => console.write(result.status)\n    error: process.Error => console.write(error.message)\n  }\n}\n",
    );
    let ran = sandbox.rayline(".", &["run", "main.ray"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert!(text(&ran).contains('0'), "{}", text(&ran));
}

#[test]
fn check_covers_the_tasks_of_a_project() {
    let sandbox = Sandbox::new("workflow-check-tasks");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", "function main() {}\n");
    sandbox.write("tasks/seed.ray", "function main() {}\n");
    let passed = sandbox.rayline(".", &["check"]);
    assert!(passed.status.success() && text(&passed).contains("no errors"), "{}", text(&passed));
    // Breaking only the task must not be answered from the saved state.
    sandbox.write("tasks/seed.ray", "function main() {\n  missing()\n}\n");
    for _ in 0..2 {
        let broken = sandbox.rayline(".", &["check"]);
        assert!(!broken.status.success());
        assert!(text(&broken).contains("tasks/seed.ray"), "{}", text(&broken));
    }
}

#[test]
fn builds_a_file_of_a_project_into_its_build_directory() {
    let sandbox = Sandbox::new("workflow-build-file");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/words.ray", "public function word(): Text {\n  return \"seeded\"\n}\n");
    sandbox.write(
        "source/main.ray",
        "import console\nimport source.words\n\nfunction main() uses console {\n  console.write(words.word())\n}\n",
    );
    let ran = sandbox.rayline(".", &["run", "source/main.ray"]);
    assert!(ran.status.success() && text(&ran).contains("seeded"), "{}", text(&ran));
    let alone = sandbox.rayline("source", &["build", "words.ray"]);
    assert!(!text(&alone).contains("source/build"), "{}", text(&alone));
    assert!(!sandbox.rayline(".", &["run", "source/main.ray"]).stdout.is_empty());
    let listed = sandbox.rayline(".", &["list", "--json"]);
    assert!(text(&listed).contains("\"packages\""), "{}", text(&listed));
    let documented = sandbox.rayline(".", &["doc", "--json", "word"]);
    assert!(text(&documented).contains("\"declarations\""), "{}", text(&documented));
    let shown = sandbox.rayline(".", &["show", "word", "--callers", "--json"]);
    assert!(text(&shown).contains("\"uses\""), "{}", text(&shown));
    let failed = sandbox.rayline(".", &["why", "--json", "nothing"]);
    assert!(!failed.status.success() && text(&failed).contains("\"error\""), "{}", text(&failed));
    let formatted = sandbox.rayline(".", &["format", "--check", "--json"]);
    assert!(text(&formatted).contains("\"unformatted\""), "{}", text(&formatted));
}

#[test]
fn gives_the_first_item_of_a_list() {
    let sandbox = Sandbox::new("workflow-first");
    sandbox.write(
        "main.ray",
        "import console\n\nfunction main() uses console {\n  empty: List<Integer> = []\n  console.write(empty.first() or 7)\n  console.write([3, 4].first() or 7)\n}\n",
    );
    let ran = sandbox.rayline(".", &["run", "main.ray"]);
    assert!(ran.status.success() && text(&ran).contains("7\n3"), "{}", text(&ran));
}

#[test]
fn has_the_collection_methods() {
    let sandbox = Sandbox::new("workflow-collections");
    let program = r#"import console

function show(items: List<Integer>): Text {
  return items.map(item => "{item}").join(",")
}

function main() uses console {
  mutable items = [3, 1, 2]
  items.insert(3, 4)
  items.insert(0, 9)
  items.removeAt(0)
  console.write(show(items))
  console.write(show(items + [2]))
  console.write("{items.last() or 0} {items.sum()} {items.min() or 0} {items.max() or 0}")
  console.write("{items.empty} {items.findIndex(item => item == 2) or 0}")
  console.write(show(items.sortDescending()))
  console.write(show([[1], [2]].flatten().flatMap(item => [item, item]).unique()))
  groups = items.groupBy(item => item % 2)
  console.write(show(groups[1]))
  split = items.partition(item => item > 2)
  console.write(show(split.matching))
  console.write(show(split.rest))
  console.write("{items.zip(["a"]).length} {items.chunk(3).length}")
  for i, item in ["x", "y"] {
    console.write("{i}={item}")
  }
  mutable ages = { "a": 1 }
  console.write("{ages.merge({ "b": 2 }).length} {ages.empty}")
  ages.clear()
  console.write("{ages.empty}")
  mutable left: Set<Integer> = {}
  left.add(1)
  left.add(2)
  mutable right: Set<Integer> = {}
  right.add(2)
  console.write("{left.union(right).length} {left.intersection(right).length} {left.difference(right).length}")
  console.write("{right.subset(left)} {left.subset(right)}")
  items.clear()
  console.write("{items.empty}")
}
"#;
    sandbox.write("main.ray", program);
    let ran = sandbox.rayline(".", &["run", "main.ray"]);
    assert!(ran.status.success(), "{}", text(&ran));
    let expected = "3,1,2,4\n3,1,2,4,2\n4 10 1 4\nfalse 2\n4,3,2,1\n1,2\n3,1\n3,4\n1,2\n1 2\n0=x\n1=y\n2 false\ntrue\n2 1 1\ntrue false\ntrue\n";
    assert!(text(&ran).contains(expected), "{}", text(&ran));
}

#[test]
fn check_does_not_pass_modules_the_checker_never_reached() {
    let sandbox = Sandbox::new("workflow-check-unreached");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/a.ray", "import text\n\npublic function one(): Integer {\n  return 1\n}\n");
    let main = "import source.a { one }\n\nfunction main() {\n  _ = one()\n}\n";
    sandbox.write("source/main.ray", "function main( {}\n");
    assert!(!sandbox.rayline(".", &["check"]).status.success());
    sandbox.write("source/main.ray", main);
    let fixed = sandbox.rayline(".", &["check"]);
    assert!(text(&fixed).contains("never used"), "{}", text(&fixed));
}

#[test]
fn a_workspace_root_covers_the_tasks_and_declarations_of_its_members() {
    let sandbox = Sandbox::new("workflow-members");
    sandbox.write("rayline.toml", "[workspace]\nmembers = [\"apps/*\", \"packages/*\"]\n");
    sandbox.write("apps/server/rayline.toml", "[package]\nname = \"server\"\n");
    sandbox.write("apps/server/source/main.ray", "function main() {}\n");
    sandbox.write("apps/server/tasks/seed.ray", "function main() {\n  missing()\n}\n");
    sandbox.write("packages/stock/rayline.toml", "[package]\nname = \"stock\"\n");
    sandbox.write("packages/stock/source/index.ray", "public function move() {}\n");

    let checked = sandbox.rayline(".", &["check"]);
    assert!(text(&checked).contains("tasks/seed.ray"), "{}", text(&checked));
    for name in ["move", "stock.move"] {
        let shown = sandbox.rayline(".", &["show", name]);
        assert!(shown.status.success() && text(&shown).contains("function move"), "{}", text(&shown));
    }
}

#[test]
fn format_settles_a_long_union_in_one_run() {
    let sandbox = Sandbox::new("workflow-format-union");
    sandbox.write(
        "a.ray",
        "public type Movement = Received(sku: Sku, count: Integer) | Shipped(sku: Sku, count: Integer)\n",
    );
    assert!(sandbox.rayline(".", &["format", "a.ray"]).status.success());
    let again = sandbox.rayline(".", &["format", "--check", "a.ray"]);
    assert!(again.status.success(), "{}", text(&again));
}

#[test]
fn audit_includes_the_tasks_of_the_workspace() {
    let sandbox = Sandbox::new("audit-tasks");
    sandbox.write("rayline.toml", "[workspace]\nmembers = [\"a\"]\n");
    sandbox.write("a/rayline.toml", "[package]\nname = \"a\"\n");
    sandbox.write("a/source/index.ray", "function one(): Integer {\n  return 1\n}\n");
    sandbox.write(
        "a/tasks/seed.ray",
        "import console\n\nfunction main() uses console, files(\"data\") {\n  console.write(\"x\")\n}\n",
    );

    let audit = sandbox.rayline(".", &["audit", "--json"]);
    assert!(audit.status.success(), "{}", text(&audit));
    let report: Value = serde_json::from_str(&String::from_utf8_lossy(&audit.stdout)).expect("audit JSON");
    let functions = report["functions"].as_array().expect("functions");
    let task = functions.iter().find(|f| f["name"] == "main").expect("the task's main");
    assert!(task["file"].as_str().is_some_and(|f| f.ends_with("a/tasks/seed.ray")), "{report}");
    assert_eq!(task["unusedDeclared"], serde_json::json!(["files(\"data\")"]));
    assert_eq!(functions.iter().filter(|f| f["name"] == "one").count(), 1, "{report}");
    let declared = report["packages"][0]["declared"].to_string();
    assert!(declared.contains("console"), "{report}");
}

#[test]
fn gdb_shows_values_as_the_program_writes_them() {
    if std::process::Command::new("gdb").arg("--version").output().is_err() {
        eprintln!("skipped: gdb is not installed");
        return;
    }
    let sandbox = Sandbox::new("debugger");
    sandbox.write("rayline.toml", "[package]\nname = \"shown\"\n");
    sandbox.write(
        "source/main.ray",
        r#"type Item { name: Text, price: Decimal = 0 }

type Shape = Circle(radius: Integer) | Point

type Percent = Integer where self <= 100

function stop(items: List<Item>, circle: Shape, point: Shape, prices: Map<Text, Decimal>, seen: Set<Integer>, deep: List<Integer?>, share: Percent?): Integer {
  return items.length
}

function main() {
  circle: Shape = Circle(radius: 2)
  point: Shape = Point
  prices: Map<Text, Decimal> = {"one": 1.5}
  seen: Set<Integer> = {1, 2}
  deep: List<Integer?> = [1, none]
  _ = stop(items: [Item(name: "a \"b\"", price: -0.25)], circle: circle, point: point, prices: prices, seen: seen, deep: deep, share: Percent(7))
}
"#,
    );
    // No sanitizer: its leak check cannot run under a debugger. One function a
    // shard, so descriptors are defined once per object.
    let run = std::process::Command::new(env!("CARGO_BIN_EXE_rayline"))
        .arg("run")
        .current_dir(&sandbox.path)
        .env("RAYLINE_CACHE", sandbox.path.join("cache"))
        .env("RAYLINE_SHARD_SIZE", "1")
        .output()
        .expect("run rayline");
    assert!(run.status.success(), "{}", text(&run));

    let gdb = std::process::Command::new("gdb")
        .args(["-nx", "-batch", "-iex", "set auto-load safe-path /", "-iex", "set debuginfod enabled off"])
        .args(["-ex", "break main.ray:8", "-ex", "run", "-ex", "info locals", "build/debug/shown"])
        .current_dir(&sandbox.path)
        .output()
        .expect("run gdb");
    let shown = text(&gdb);
    if shown.contains("Python scripting is not supported") || shown.contains("ptrace: Operation not permitted") {
        eprintln!("skipped: {shown}");
        return;
    }
    for value in [
        r#"items = [Item(name: "a \"b\"", price: -0.25)]"#,
        "circle = Circle(radius: 2)",
        "point = Point",
        r#"prices = {"one": 1.5}"#,
        "seen = {1, 2}",
        "deep = [1, none]",
        "share = 7",
    ] {
        assert!(shown.contains(value), "no `{value}` in:\n{shown}");
    }
}
