//! Projects, workspaces, packages, hooks and HTTP.
mod common;

use common::{text, Sandbox};
use std::io::{Read, Write};
use std::process::Command;

fn git(sandbox: &Sandbox, directory: &str, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(sandbox.path.join(directory))
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

fn ok(sandbox: &Sandbox, directory: &str, args: &[&str]) -> String {
    let output = sandbox.roseline(directory, args);
    assert!(output.status.success(), "roseline {args:?}: {}", text(&output));
    text(&output)
}

#[test]
fn a_new_project_runs_tests_and_installs_hooks() {
    let sandbox = Sandbox::new("new");
    ok(&sandbox, ".", &["new", "demo"]);
    assert!(ok(&sandbox, "demo", &["run"]).contains("hola, Rose"));
    assert!(ok(&sandbox, "demo", &["test"]).contains("1 correctos"));
    ok(&sandbox, "demo", &["format", "--check"]);
    ok(&sandbox, "demo", &["build"]);
    git(&sandbox, "demo", &["init", "-q"]);
    ok(&sandbox, "demo", &["hooks", "install"]);
    git(&sandbox, "demo", &["add", "-A"]);
    git(&sandbox, "demo", &["commit", "-qm", "first"]);
}

#[test]
fn a_package_from_a_monorepo_is_locked_and_limited() {
    let sandbox = Sandbox::new("monorepo");
    sandbox.write("mono/roseline.toml", "[workspace]\nmembers = [\"util\", \"billing\"]\n");
    sandbox.write("mono/util/roseline.toml", "[package]\nname = \"util\"\n");
    sandbox.write("mono/util/src/lib.rose", "public function shout(text: Text): Text {\n  return text.toUpperCase()\n}\n");
    sandbox.write("mono/billing/roseline.toml", "[package]\nname = \"billing\"\n\n[dependencies]\nutil = { path = \"../util\" }\n");
    sandbox.write(
        "mono/billing/src/lib.rose",
        "import util\nimport std.clock\n\n/// ```\n/// line = invoice(3)\n/// ```\npublic function invoice(total: Integer): Text {\n  return util.shout(\"total {total}\")\n}\n\npublic function stamp(): Integer uses clock {\n  return clock.now()\n}\n",
    );
    ok(&sandbox, "mono", &["check"]);
    git(&sandbox, "mono", &["init", "-q"]);
    git(&sandbox, "mono", &["add", "-A"]);
    git(&sandbox, "mono", &["commit", "-qm", "first"]);
    git(&sandbox, "mono", &["tag", "billing@1.0.0"]);

    ok(&sandbox, ".", &["new", "shop"]);
    let repository = sandbox.path.join("mono").display().to_string();
    let added = ok(&sandbox, "shop", &["add", &format!("{repository}#billing@1.0.0")]);
    assert!(added.contains("pide: clock"), "{added}");
    sandbox.write("shop/src/main.rose", "import billing\n\nfunction main() uses console {\n  print(billing.invoice(5))\n}\n");

    let refused = sandbox.roseline("shop", &["check"]);
    assert!(!refused.status.success() && text(&refused).contains("no está permitido"), "{}", text(&refused));

    let manifest = std::fs::read_to_string(sandbox.path.join("shop/roseline.toml")).expect("manifest");
    sandbox.write("shop/roseline.toml", &manifest.replace("version = \"1.0.0\" }", "version = \"1.0.0\", allow = [\"clock\"] }"));
    assert!(ok(&sandbox, "shop", &["run"]).contains("TOTAL 5"));
    assert!(ok(&sandbox, "shop", &["doc", "billing"]).contains("public function invoice(total: Integer): Text"));
    let lock = std::fs::read_to_string(sandbox.path.join("shop/roseline.lock")).expect("lock");
    assert!(lock.contains("#billing") && lock.contains("hash = "), "{lock}");
}

/// Answers every request with the same JSON body.
fn serve(body: &'static str) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = listener.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut request = [0; 4096];
            let _ = stream.read(&mut request);
            let response =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    port
}

#[test]
fn http_decodes_typed_json_and_respects_the_host() {
    let sandbox = Sandbox::new("http");
    let port = serve(r#"{"name":"Ana \u00f1","age":30,"extra":[1],"shape":{"r":2,"kind":"Circle"}}"#);
    let source = format!(
        r#"import std.http

type Shape = Circle(r: Integer) | Square(side: Integer)
type Person {{ name: Text, age: Integer, shape: Shape, nick: Text? }}
type Short {{ name: Integer }}

function show(url: Text) uses network("127.0.0.1"), console {{
  match try http.get(url) {{
    response: HttpResponse => {{
      match try response.json<Person>() {{
        person: Person => print(person)
        error: JsonError => print(error.message)
      }}
      match try response.json<Short>() {{
        short: Short => print(short)
        error: JsonError => print(error.message)
      }}
    }}
    error: HttpError => print(error.message)
  }}
}}

function main() uses network("127.0.0.1"), console {{
  show("http://127.0.0.1:{port}/")
  show("http://127.0.0.1@localhost:{port}/")
}}
"#
    );
    sandbox.write("h.rose", &source);
    let output = ok(&sandbox, ".", &["run", "h.rose"]);
    assert_eq!(
        output,
        "Person(name: \"Ana ñ\", age: 30, shape: Circle(r: 2), nick: none)\nse esperaba un número\nhost no permitido por `uses network(...)`\n"
    );
}
