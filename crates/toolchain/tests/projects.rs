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
    let output = sandbox.rayline(directory, args);
    assert!(output.status.success(), "rayline {args:?}: {}", text(&output));
    text(&output)
}

#[test]
fn a_new_project_runs_tests_and_installs_hooks() {
    let sandbox = Sandbox::new("new");
    ok(&sandbox, ".", &["new", "demo"]);
    assert!(ok(&sandbox, "demo", &["run"]).contains("hello, Ray"));
    assert!(ok(&sandbox, "demo", &["test"]).contains("1 passed"));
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
    sandbox.write("mono/rayline.toml", "[workspace]\nmembers = [\"util\", \"billing\"]\n");
    sandbox.write("mono/util/rayline.toml", "[package]\nname = \"util\"\n");
    sandbox.write(
        "mono/util/source/index.ray",
        "public function shout(text: Text): Text {\n  return text.toUpperCase()\n}\n",
    );
    sandbox.write(
        "mono/billing/rayline.toml",
        "[package]\nname = \"billing\"\n\n[dependencies]\nutil = { path = \"../util\" }\n",
    );
    sandbox.write(
        "mono/billing/source/index.ray",
        "import util\nimport time\n\n/// ```\n/// line = invoice(3)\n/// ```\npublic function invoice(total: Integer): Text {\n  return util.shout(\"total {total}\")\n}\n\npublic function stamp(): Integer uses clock {\n  return Integer(time.now())\n}\n",
    );
    ok(&sandbox, "mono", &["check"]);
    git(&sandbox, "mono", &["init", "-q"]);
    git(&sandbox, "mono", &["add", "-A"]);
    git(&sandbox, "mono", &["commit", "-qm", "first"]);
    git(&sandbox, "mono", &["tag", "billing@1.0.0"]);

    ok(&sandbox, ".", &["new", "shop"]);
    // Each writes its own `main`, which the example test is not about.
    std::fs::remove_file(sandbox.path.join("shop/tests/main.test.ray")).expect("example test");
    let repository = sandbox.path.join("mono").display().to_string();
    let added = ok(&sandbox, "shop", &["add", &format!("{repository}#billing@1.0.0")]);
    assert!(added.contains("asks for: clock"), "{added}");
    sandbox.write(
        "shop/source/main.ray",
        "import billing\nimport console\n\nfunction main() uses console {\n  console.write(billing.invoice(5))\n}\n",
    );

    let refused = sandbox.rayline("shop", &["check"]);
    assert!(!refused.status.success() && text(&refused).contains("is not allowed"), "{}", text(&refused));

    let manifest = std::fs::read_to_string(sandbox.path.join("shop/rayline.toml")).expect("manifest");
    sandbox.write(
        "shop/rayline.toml",
        &manifest.replace("version = \"1.0.0\" }", "version = \"1.0.0\", allow = [\"clock\"] }"),
    );
    assert!(ok(&sandbox, "shop", &["run"]).contains("TOTAL 5"));
    assert!(ok(&sandbox, "shop", &["doc", "billing"]).contains("public function invoice(total: Integer): Text"));
    let lock = std::fs::read_to_string(sandbox.path.join("shop/rayline.lock")).expect("lock");
    assert!(lock.contains("#billing") && lock.contains("hash = "), "{lock}");
}

#[test]
fn a_package_is_found_and_added_by_its_catalog_name() {
    let sandbox = Sandbox::new("catalog");
    sandbox.write(
        "clips/rayline.toml",
        "[package]\nname = \"clips\"\nversion = \"1.2.0\"\ndescription = \"Plays short films.\"\nlicense = \"MIT\"\nauthors = [\"Someone\"]\nrepository = \"https://example.com/clips\"\n",
    );
    sandbox.write("clips/source/index.ray", "public function title(): Text {\n  return \"clip\"\n}\n");
    git(&sandbox, "clips", &["init", "-q"]);
    git(&sandbox, "clips", &["add", "-A"]);
    git(&sandbox, "clips", &["commit", "-qm", "first"]);
    git(&sandbox, "clips", &["tag", "v1.2.0"]);

    let package = sandbox.path.join("clips").display().to_string();
    sandbox.write("catalog/catalog.toml", &format!("[packages]\nmedia = \"{package}\"\n"));
    git(&sandbox, "catalog", &["init", "-q"]);
    git(&sandbox, "catalog", &["add", "-A"]);
    git(&sandbox, "catalog", &["commit", "-qm", "first"]);
    let catalog = sandbox.path.join("catalog").display().to_string();
    let run = |directory: &str, args: &[&str]| {
        let output = sandbox.rayline_with(directory, args, &[("RAYLINE_CATALOG", &catalog)]);
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        text(&output)
    };

    assert!(run(".", &["search", "FILMS"]).contains("media 1.2.0  Plays short films."));
    assert!(run(".", &["search", "nothing-like-it"]).contains("nothing in the catalog matches"));
    assert!(run(".", &["search", "--json"]).contains("\"description\": \"Plays short films.\""));

    ok(&sandbox, ".", &["new", "shop"]);
    assert!(run("shop", &["add", "media"]).contains("added media 1.2.0"));
    let manifest = std::fs::read_to_string(sandbox.path.join("shop/rayline.toml")).expect("manifest");
    assert!(manifest.contains(&package) && manifest.contains("version = \"1.2.0\""), "{manifest}");

    sandbox.write(
        "catalog/catalog.toml",
        &format!("[packages]\nmedia = \"{package}\"\n\n[deprecated]\nmedia = \"use another\"\n"),
    );
    git(&sandbox, "catalog", &["commit", "-qam", "mark"]);
    assert!(run(".", &["search"]).contains("[deprecated: use another]"));
    ok(&sandbox, ".", &["new", "other"]);
    assert!(run("other", &["add", "media@1.2.0"]).contains("warning: `media` is deprecated: use another"));
    let missing = sandbox.rayline_with("other", &["add", "absent"], &[("RAYLINE_CATALOG", &catalog)]);
    assert!(text(&missing).contains("the catalog has no package `absent`"), "{}", text(&missing));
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
        r#"import console
import http
import json

type Shape = Circle(r: Integer) | Square(side: Integer)
type Person {{ name: Text, age: Integer, shape: Shape, nick: Text? }}
type Short {{ name: Integer }}

function show(url: Text) uses network("127.0.0.1"), console {{
  match http.get(url) {{
    response: http.Response => {{
      match response.json<Person>() {{
        person: Person => console.write(person)
        error: json.Error => console.write(error.message)
      }}
      match response.json<Short>() {{
        short: Short => console.write(short)
        error: json.Error => console.write(error.message)
      }}
    }}
    error: http.Error => console.write(error.message)
  }}
}}

function main() uses network("127.0.0.1"), console {{
  show("http://127.0.0.1:{port}/")
  show("http://127.0.0.1@localhost:{port}/")
}}
"#
    );
    sandbox.write("h.ray", &source);
    let output = ok(&sandbox, ".", &["run", "h.ray"]);
    assert_eq!(
        output,
        "Person(name: \"Ana ñ\", age: 30, shape: Circle(r: 2), nick: none)\nfield `name`: expected a number\nhost not allowed by `uses network(...)`\n"
    );
}

/// Kills the server even when an assertion fails.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn send(port: u16, request: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream.write_all(request.as_bytes()).expect("send");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("receive");
    response
}

#[test]
fn an_http_server_answers_and_rejects_bad_framing() {
    let sandbox = Sandbox::new("server");
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("port").local_addr().expect("address").port();
    let source = format!(
        r#"import console
import http

function handle(request: http.Request): http.Reply {{
  if request.path == "/split" {{
    return http.Reply(status: 302, headers: {{"Location": "a\r\nb"}}, body: "")
  }}
  if request.path == "/boom" {{
    nothing: List<Integer> = []
    return http.reply(status: 200, body: "{{nothing[0]}}")
  }}
  return http.reply(status: 201, body: "{{request.method}} {{request.path}} {{request.query}} {{request.body}}")
}}

function main() uses console, listen {{
  match http.serve(address: "127.0.0.1", port: {port}, handler: handle, ready: () => console.write("ready")) {{
    _ => console.write("stopped")
    error: http.Error => console.write(error.message)
  }}
}}
"#
    );
    sandbox.write("s.ray", &source);
    ok(&sandbox, ".", &["build", "s.ray", "-o", "server"]);
    let _server = Running(Command::new(sandbox.path.join("server")).spawn().expect("server"));
    for attempt in 0.. {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(attempt < 100, "the server did not start");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let response = send(port, "PUT /a?b=1 HTTP/1.1\r\nConnection: close\r\nContent-Length: 4\r\n\r\ndata");
    assert!(response.starts_with("HTTP/1.1 201") && response.ends_with("PUT /a b=1 data"), "{response}");
    let smuggled = send(port, "GET / HTTP/1.1\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n");
    assert!(smuggled.starts_with("HTTP/1.1 400"), "{smuggled}");
    // One connection serves what follows on it, and a panic costs one request.
    let both = send(port, "GET /one HTTP/1.1\r\n\r\nGET /two HTTP/1.1\r\nConnection: close\r\n\r\n");
    assert!(both.contains("GET /one") && both.contains("GET /two"), "{both}");
    let broken = send(port, "GET /boom HTTP/1.1\r\n\r\n");
    assert!(broken.starts_with("HTTP/1.1 500"), "{broken}");
    // A header that cannot be sent is not dropped from an otherwise good reply.
    let split = send(port, "GET /split HTTP/1.1\r\n\r\n");
    assert!(split.starts_with("HTTP/1.1 500"), "{split}");
    let after = send(port, "GET /after HTTP/1.1\r\nConnection: close\r\n\r\n");
    assert!(after.contains("GET /after"), "{after}");
}

#[test]
fn fixing_a_call_names_every_argument_after_the_first_named_one() {
    let sandbox = Sandbox::new("naming");
    sandbox.write(
        "n.ray",
        "function run(command: Text, count: Integer, path: Text): Text {\n  return \"{command}{count}{path}\"\n}\n\nfunction main() {\n  _ = run(\"a\", 1, \"b\")\n}\n",
    );
    ok(&sandbox, ".", &["check", "n.ray", "--fix"]);
    assert_eq!(ok(&sandbox, ".", &["check", "n.ray"]), "no errors\n");
}

#[test]
fn check_only_rechecks_what_a_change_reaches() {
    let sandbox = Sandbox::new("incremental");
    ok(&sandbox, ".", &["new", "inc"]);
    // Each writes its own `main`, which the example test is not about.
    std::fs::remove_file(sandbox.path.join("inc/tests/main.test.ray")).expect("example test");
    let library = |body: &str, ret: &str| format!("public function answer(): {ret} {{\n  return {body}\n}}\n");
    sandbox.write("inc/source/values.ray", &library("1", "Integer"));
    sandbox.write("inc/source/other.ray", "public function two(): Integer {\n  return 2\n}\n");
    sandbox.write(
        "inc/source/main.ray",
        "import console\nimport source.values\n\nfunction main() uses console {\n  console.write(values.answer() + 1)\n}\n",
    );
    assert_eq!(ok(&sandbox, "inc", &["check"]), "no errors\n");
    assert_eq!(ok(&sandbox, "inc", &["check"]), "no errors (3 of 3 modules unchanged)\n");

    // A body change stays inside its module.
    sandbox.write("inc/source/values.ray", &library("41", "Integer"));
    assert_eq!(ok(&sandbox, "inc", &["check"]), "no errors (2 of 3 modules unchanged)\n");

    // A signature change reaches the importers, and errors are not cached.
    sandbox.write("inc/source/values.ray", &library("\"x\"", "Text"));
    for _ in 0..2 {
        let output = sandbox.rayline("inc", &["check"]);
        assert!(!output.status.success() && text(&output).contains("main.ray"), "{}", text(&output));
    }
}

#[test]
fn a_tcp_connection_closes_when_it_is_dropped() {
    let sandbox = Sandbox::new("tcp");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
    let port = listener.local_addr().expect("address").port();
    // Echoes once and then waits for the client to hang up on its own.
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("client");
        let mut buffer = [0; 64];
        let n = stream.read(&mut buffer).expect("data");
        stream.write_all(&buffer[..n]).expect("echo");
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).expect("timeout");
        stream.read(&mut buffer).expect("the connection is closed")
    });
    let source = format!(
        r#"import console
import bytes
import network

function exchange(): Text fails network.Error uses network {{
  connection = try network.connect(host: "127.0.0.1", port: {port}, timeout: 2000)
  try connection.send(bytes.of("ping"))
  reply = try connection.receive(64)
  return match reply.toText() {{
    text: Text => text
    none => "not text"
  }}
}}

function main() uses console, network, clock {{
  match exchange() {{
    reply: Text => console.write(reply)
    error: network.Error => console.write(error.message)
  }}
  // The server must see the hang up before the program ends.
  time.sleep(300)
}}
"#
    );
    sandbox.write("t.ray", &source.replace("import network\n", "import network\nimport time\n"));
    assert_eq!(ok(&sandbox, ".", &["run", "t.ray"]), "ping\n");
    assert_eq!(server.join().expect("server"), 0, "the client did not close");
}

#[test]
fn the_old_app_prefix_is_rewritten() {
    let sandbox = Sandbox::new("old-prefix");
    sandbox.write("rayline.toml", "[package]\nname = \"old\"\n");
    sandbox.write("source/values.ray", "public function answer(): Integer {\n  return 42\n}\n");
    sandbox.write(
        "source/main.ray",
        "import app.values\nimport console\n\nfunction main() uses console {\n  console.write(values.answer())\n}\n",
    );
    let fixed = sandbox.rayline(".", &["check", "--fix"]);
    let main = std::fs::read_to_string(sandbox.path.join("source/main.ray")).expect("main");
    assert!(main.starts_with("import source.values\n"), "{main}\n{fixed:?}");
}

const USERS: &str = "public type User { name: Text }\n\npublic type Role = Admin | Guest\n\npublic LIMIT = 3\n\n\
    public function greet(user: User): Text {\n  return \"hi {user.name}\"\n}\n\nfunction secret(): Integer {\n  return 1\n}\n";

#[test]
fn names_can_be_imported_one_by_one() {
    let sandbox = Sandbox::new("named-imports");
    sandbox.write("rayline.toml", "[package]\nname = \"named\"\n");
    sandbox.write("source/users.ray", USERS);
    sandbox.write(
        "source/main.ray",
        "import source.users { User, Role, Admin, LIMIT, greet }\nimport console\n\nfunction main() uses console {\n  \
         role: Role = Admin\n  console.write(\"{greet(User(name: \"Ana\"))} {LIMIT} {role == Admin}\")\n}\n",
    );
    let run = sandbox.rayline(".", &["run"]);
    assert!(text(&run).contains("hi Ana 3 true"), "{}", text(&run));

    sandbox.write("source/main.ray", "import source.users { User, secret, nope, LIMIT }\n\nfunction main() {\n}\n");
    let found = text(&sandbox.rayline(".", &["check"]));
    for expected in ["`User` is imported and never used", "`secret` is not public", "has no `nope`"] {
        assert!(found.contains(expected), "{expected}: {found}");
    }

    sandbox.write("source/main.ray", "import source.users { LIMIT, greet, User }\nimport console\n\nfunction main() uses console {\n  console.write(greet(User(name: \"x\")))\n}\n");
    sandbox.rayline(".", &["check", "--fix"]);
    let main = std::fs::read_to_string(sandbox.path.join("source/main.ray")).expect("main");
    assert!(main.starts_with("import source.users { greet, User }\n"), "{main}");
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").expect("port").local_addr().expect("address").port()
}

fn wait_for(port: u16) {
    for attempt in 0.. {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        assert!(attempt < 100, "nothing listens on {port}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn tls_is_served_and_checked_on_both_sides() {
    let sandbox = Sandbox::new("tls");
    let port = free_port();
    let made = Command::new("openssl")
        .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=localhost"])
        .args(["-addext", "subjectAltName=DNS:localhost", "-keyout", "key.pem", "-out", "cert.pem"])
        .current_dir(&sandbox.path)
        .output()
        .expect("openssl");
    assert!(made.status.success(), "{}", text(&made));
    sandbox.write(
        "server.ray",
        &format!(
            "import http {{ Error, Reply, Request, reply, serveSecure }}\n\n\
             function handle(request: Request): Reply {{\n  return reply(status: 200, body: \"over {{request.path}}\")\n}}\n\n\
             function main() fails Error uses listen, files {{\n  \
             try serveSecure(address: \"127.0.0.1\", port: {port}, certificate: \"cert.pem\", key: \"key.pem\", handler: handle)\n}}\n"
        ),
    );
    sandbox.write(
        "client.ray",
        &format!(
            "import console\nimport network {{ Connection, Error, secure }}\nimport bytes\n\n\
             function ask(connection: Connection) fails Error uses console {{\n  \
             try connection.send(bytes.of(\"GET /tls HTTP/1.1\\r\\nConnection: close\\r\\n\\r\\n\"))\n  \
             answer = try connection.receive(4096)\n  console.write(bytes.toText(answer))\n}}\n\n\
             function main() uses console, network(\"localhost\") {{\n  \
             match secure(host: \"localhost\", port: {port}, timeout: 5000) {{\n    \
             connection: Connection => match ask(connection) {{\n      value: Unit => {{}}\n      error: Error => console.write(error.message)\n    }}\n    \
             error: Error => console.write(error.message)\n  }}\n}}\n"
        ),
    );
    ok(&sandbox, ".", &["build", "server.ray", "-o", "server"]);
    ok(&sandbox, ".", &["build", "client.ray", "-o", "client"]);
    let _server =
        Running(Command::new(sandbox.path.join("server")).current_dir(&sandbox.path).spawn().expect("server"));
    wait_for(port);
    let run = |trusted: bool| {
        let mut client = Command::new(sandbox.path.join("client"));
        if trusted {
            client.env("SSL_CERT_FILE", sandbox.path.join("cert.pem"));
        }
        text(&client.output().expect("client"))
    };
    let answer = run(true);
    assert!(answer.contains("200 OK") && answer.contains("over /tls"), "{answer}");
    // A certificate nobody vouches for is refused.
    let refused = run(false);
    assert!(refused.contains("TLS handshake failed"), "{refused}");
}

/// Runs only with a server to talk to: `RAYLINE_TEST_POSTGRES=<port>`, user,
/// password and database all `ray`.
#[test]
fn postgres_round_trips_values() {
    let Ok(port) = std::env::var("RAYLINE_TEST_POSTGRES") else { return };
    let sandbox = Sandbox::new("postgres");
    sandbox.write(
        "p.ray",
        &format!(
            r#"import console
import postgres {{ Error, connect }}

type Row {{ id: Integer, name: Text, amount: Decimal, note: Text? }}

function run(password: Text) fails Error uses console, network("127.0.0.1") {{
  db = try connect(host: "127.0.0.1", port: {port}, database: "ray", user: "ray", password: password, secure: false)
  _ = try db.execute("create temporary table t (id int, name text, amount numeric(20,6), note text)")
  _ = try db.executeWith("insert into t values (:id, :name, :amount, :note)", Row(id: 1, name: "a'b", amount: 9.5, note: none))
  rows: List<Row> = try db.query("select * from t")
  total: List<Float> = try db.query("select sum(amount) from t")
  console.write("{{rows}} {{total}}")
}}

function attempt(password: Text) uses console, network("127.0.0.1") {{
  match run(password) {{
    value: Unit => console.write("done")
    error: Error => console.write(error.message)
  }}
}}

function main() uses console, network("127.0.0.1") {{
  attempt("ray")
  attempt("wrong")
}}
"#
        ),
    );
    let output = ok(&sandbox, ".", &["run", "p.ray"]);
    assert!(output.contains("Row(id: 1, name: \"a'b\", amount: 9.5, note: none)] [9.5]"), "{output}");
    assert!(output.contains("password authentication failed"), "{output}");
}

#[test]
fn a_limited_permission_reaches_only_what_it_names() {
    let sandbox = Sandbox::new("scoped");
    sandbox.write("app/secret.txt", "secret");
    sandbox.write("app/data/kept.txt", "kept");
    sandbox.write(
        "app/main.ray",
        "import files\nimport console\nimport process\n\nfunction main() uses console, process, files(\"data\") {\n  path = process.arguments().get(0) or \"data/kept.txt\"\n  read(path)\n}\n\nfunction read(path: Text) uses console, files(\"data\") {\n  match files.read(path) {\n    content: Text => console.write(content)\n    error: files.Error => console.write(error.message)\n  }\n}\n",
    );
    assert!(ok(&sandbox, "app", &["run", "main.ray"]).contains("kept"));
    for outside in ["secret.txt", "data/../secret.txt"] {
        let refused = sandbox.rayline("app", &["run", "main.ray", "--", outside]);
        assert!(!refused.status.success() && text(&refused).contains("no permission"), "{}", text(&refused));
    }
}

/// Opens a WebSocket by hand, with the key and answer of RFC 6455.
fn upgrade(port: u16) -> std::net::TcpStream {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).expect("timeout");
    let request = "GET /chat HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    stream.write_all(request.as_bytes()).expect("send");
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).expect("head");
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    assert!(head.starts_with("HTTP/1.1 101") && head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{head}");
    stream
}

/// A masked frame with a mask of zeros, which leaves the payload as it is.
fn frame(first: u8, payload: &str) -> Vec<u8> {
    let mut out = vec![first, 0x80 | payload.len() as u8, 0, 0, 0, 0];
    out.extend_from_slice(payload.as_bytes());
    out
}

fn answer(stream: &mut std::net::TcpStream) -> (u8, Vec<u8>) {
    let mut head = [0; 2];
    stream.read_exact(&mut head).expect("frame");
    let mut payload = vec![0; head[1] as usize];
    stream.read_exact(&mut payload).expect("payload");
    (head[0], payload)
}

#[test]
fn a_web_socket_talks_both_ways_and_rejects_bad_frames() {
    let sandbox = Sandbox::new("websocket");
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("port").local_addr().expect("address").port();
    let source = format!(
        r#"import console
import http
import process
import bytes
import websockets

function echoed(socket: websockets.Socket, message: websockets.Message) fails websockets.Error {{
  match message {{
    TextMessage(text) => try socket.send("echo {{text}}")
    BinaryMessage(data) => try socket.sendBytes(data)
  }}
}}

function echo(socket: websockets.Socket) {{
  while true {{
    match socket.receive() {{
      message: websockets.Message? => {{
        match echoed(socket, message: message or break) {{
          _ => {{}}
          error: websockets.Error => break
        }}
      }}
      error: websockets.Error => break
    }}
  }}
}}

function handle(request: http.Request): http.Reply {{
  return websockets.accept(request, echo)
}}

function talk(address: Text): Text fails websockets.Error uses network {{
  socket = try websockets.connect(address)
  try socket.send("x".repeat(70000))
  long = match (try socket.receive()) or return "closed" {{
    TextMessage(text) => text.length
    BinaryMessage(_) => 0
  }}
  try socket.sendBytes(bytes.of("raw"))
  echoed = match (try socket.receive()) or return "closed" {{
    TextMessage(_) => "text"
    BinaryMessage(data) => data.toHex()
  }}
  socket.close()
  return "{{long}} {{echoed}}"
}}

function main() uses console, listen, network, process {{
  if process.arguments().length > 0 {{
    match talk("ws://127.0.0.1:{port}/") {{
      length: Text => console.write(length)
      error: websockets.Error => console.write(error.message)
    }}
    return
  }}
  match http.serve(address: "127.0.0.1", port: {port}, handler: handle) {{
    _ => console.write("stopped")
    error: http.Error => console.write(error.message)
  }}
}}
"#
    );
    sandbox.write("w.ray", &source);
    ok(&sandbox, ".", &["build", "w.ray", "-o", "socket"]);
    let _server = Running(Command::new(sandbox.path.join("socket")).spawn().expect("server"));
    for attempt in 0.. {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(attempt < 100, "the server did not start");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let client = Command::new(sandbox.path.join("socket")).arg("client").output().expect("client");
    assert!(client.status.success() && text(&client).contains("70005 726177"), "{}", text(&client));

    // A message in two parts, with a ping between them.
    let mut stream = upgrade(port);
    let mut sent = frame(0x01, "Hel");
    sent.extend(frame(0x89, "are you there"));
    sent.extend(frame(0x80, "lo"));
    stream.write_all(&sent).expect("send");
    assert_eq!(answer(&mut stream), (0x8A, b"are you there".to_vec()));
    assert_eq!(answer(&mut stream), (0x81, b"echo Hello".to_vec()));
    stream.write_all(&frame(0x82, "bin")).expect("send");
    assert_eq!(answer(&mut stream), (0x82, b"bin".to_vec()));
    stream.write_all(&frame(0x88, "")).expect("close");
    assert_eq!(answer(&mut stream).0, 0x88);

    // A client that does not mask breaks the protocol.
    let mut stream = upgrade(port);
    stream.write_all(&[0x81, 0x02, b'h', b'i']).expect("send");
    let (first, reason) = answer(&mut stream);
    assert_eq!((first, reason), (0x88, vec![0x03, 0xEA]));
}

/// A library of one function in its own tagged repository.
fn publish(sandbox: &Sandbox, repository: &str, version: &str, body: &str) {
    sandbox.write(&format!("{repository}/rayline.toml"), &format!("[package]\nname = \"{repository}\"\n"));
    sandbox.write(&format!("{repository}/source/index.ray"), body);
    if !sandbox.path.join(repository).join(".git").exists() {
        git(sandbox, repository, &["init", "-q"]);
    }
    git(sandbox, repository, &["add", "-A"]);
    git(sandbox, repository, &["commit", "-qm", version]);
    git(sandbox, repository, &["tag", &format!("v{version}")]);
}

fn name_of(name: &str, version: &str) -> String {
    format!("public function {name}(): Text {{\n  return \"{name} {version}\"\n}}\n")
}

#[test]
fn a_workspace_shares_filters_and_looks_after_its_dependencies() {
    let sandbox = Sandbox::new("workspace");
    publish(&sandbox, "colour", "1.0.0", &name_of("colour", "1.0.0"));
    publish(&sandbox, "colour", "1.1.0", &name_of("colour", "1.1.0"));
    publish(&sandbox, "colour", "2.0.0", &name_of("colour", "2.0.0"));
    let colour = sandbox.path.join("colour").display().to_string();

    let root = format!(
        "# kept\n[workspace]\nmembers = [\"apps/*\", \"packages/*\", \"!packages/old\"]\n\n\
         [workspace.dependencies]\ncolour = {{ git = \"{colour}\", version = \"1.0.0\" }}\n"
    );
    sandbox.write("mono/rayline.toml", &root);
    sandbox.write("mono/packages/old/rayline.toml", "not a manifest");
    sandbox.write(
        "mono/packages/util/rayline.toml",
        "[package]\nname = \"util\"\n\n[dependencies]\ncolour = { workspace = true }\n",
    );
    sandbox.write(
        "mono/packages/util/source/index.ray",
        "import colour\n\npublic function label(): Text {\n  return colour.colour()\n}\n",
    );
    sandbox.write("mono/packages/util/tests/index.test.ray", "test \"labels\" {\n  expect label() != \"\"\n}\n");
    sandbox.write("mono/apps/shop/rayline.toml", "[package]\nname = \"shop\"\n");
    sandbox.write(
        "mono/apps/shop/source/main.ray",
        "import console\nimport util\n\nfunction main() uses console {\n  console.write(util.label())\n}\n",
    );

    // A member taken by name.
    ok(&sandbox, "mono/apps/shop", &["add", "util"]);
    ok(&sandbox, "mono", &["check"]);
    assert!(ok(&sandbox, "mono/apps/shop", &["run"]).contains("colour 1.0.0"));

    // Filters: what a member uses comes before it.
    let all = ok(&sandbox, "mono", &["-r", "check"]);
    assert!(all.find("== util").unwrap() < all.find("== shop").unwrap(), "{all}");
    let only = ok(&sandbox, "mono", &["--filter", "sh*", "check"]);
    assert!(only.contains("== shop") && !only.contains("== util"), "{only}");
    assert!(ok(&sandbox, "mono", &["--filter", "...util", "check"]).contains("== shop"));
    assert!(ok(&sandbox, "mono", &["--filter", "shop...", "test"]).contains("== util"));
    assert!(!sandbox.rayline("mono", &["--filter", "nobody", "check"]).status.success());

    assert!(ok(&sandbox, "mono", &["why", "colour"]).contains("shop -> util -> colour 1.0.0"));
    assert!(ok(&sandbox, "mono/packages/util", &["list"]).contains("colour 1.0.0"));

    // Only the compatible version, unless asked; the comment stays.
    let outdated = ok(&sandbox, "mono", &["outdated"]);
    assert!(outdated.contains("compatible 1.1.0, latest 2.0.0"), "{outdated}");
    assert!(ok(&sandbox, "mono", &["update"]).contains("colour: 1.0.0 -> 1.1.0"));
    let written = std::fs::read_to_string(sandbox.path.join("mono/rayline.toml")).expect("manifest");
    assert!(written.starts_with("# kept") && written.contains("1.1.0"), "{written}");
    assert!(ok(&sandbox, "mono/apps/shop", &["run"]).contains("colour 1.1.0"));

    // Two versions of one package: the error says who asks, and how to settle it.
    sandbox.write(
        "mono/apps/shop/rayline.toml",
        &format!("[package]\nname = \"shop\"\n\n[dependencies]\nutil = {{ workspace = true }}\ncolour = {{ git = \"{colour}\", version = \"2.0.0\" }}\n"),
    );
    let clash = sandbox.rayline("mono", &["check"]);
    let said = text(&clash);
    assert!(!clash.status.success() && said.contains("shop -> util") && said.contains("[overrides]"), "{said}");
    let settled = std::fs::read_to_string(sandbox.path.join("mono/rayline.toml")).expect("manifest")
        + &format!("\n[overrides]\n\"{colour}\" = \"2.0.0\"\n");
    sandbox.write("mono/rayline.toml", &settled);
    assert!(ok(&sandbox, "mono/apps/shop", &["run"]).contains("colour 2.0.0"));

    // Vendored, it builds without the repository or the machine's cache.
    assert!(ok(&sandbox, "mono", &["vendor"]).contains("holds 1"));
    std::fs::remove_dir_all(sandbox.path.join("colour")).expect("repository");
    std::fs::remove_dir_all(sandbox.path.join("cache")).expect("cache");
    assert!(ok(&sandbox, "mono/apps/shop", &["run"]).contains("colour 2.0.0"));

    ok(&sandbox, "mono/apps/shop", &["remove", "colour"]);
    let manifest = std::fs::read_to_string(sandbox.path.join("mono/apps/shop/rayline.toml")).expect("manifest");
    assert!(!manifest.contains("colour"), "{manifest}");
    assert!(!sandbox.rayline("mono/apps/shop", &["remove", "colour"]).status.success());
}

#[test]
fn a_published_member_keeps_what_the_workspace_gave_it() {
    let sandbox = Sandbox::new("published");
    publish(&sandbox, "colour", "1.0.0", &name_of("colour", "1.0.0"));
    let colour = sandbox.path.join("colour").display().to_string();
    sandbox.write(
        "mono/rayline.toml",
        &format!("[workspace]\nmembers = [\"packages/*\"]\n\n[workspace.dependencies]\ncolour = {{ git = \"{colour}\", version = \"1.0.0\" }}\n"),
    );
    sandbox.write(
        "mono/packages/paint/rayline.toml",
        "[package]\nname = \"paint\"\n\n[dependencies]\ncolour = { workspace = true }\ncore = { workspace = true }\n",
    );
    sandbox.write(
        "mono/packages/paint/source/index.ray",
        "import colour\nimport core\n\npublic function paint(): Text {\n  return \"{colour.colour()} {core.core()}\"\n}\n",
    );
    sandbox.write("mono/packages/core/rayline.toml", "[package]\nname = \"core\"\n");
    sandbox.write("mono/packages/core/source/index.ray", &name_of("core", "1"));
    git(&sandbox, "mono", &["init", "-q"]);
    git(&sandbox, "mono", &["add", "-A"]);
    git(&sandbox, "mono", &["commit", "-qm", "first"]);
    git(&sandbox, "mono", &["tag", "paint@1.0.0"]);

    ok(&sandbox, ".", &["new", "gallery"]);
    // Each writes its own `main`, which the example test is not about.
    std::fs::remove_file(sandbox.path.join("gallery/tests/main.test.ray")).expect("example test");
    let mono = sandbox.path.join("mono").display().to_string();
    ok(&sandbox, "gallery", &["add", &format!("{mono}#paint@1.0.0")]);
    sandbox.write(
        "gallery/source/main.ray",
        "import console\nimport paint\n\nfunction main() uses console {\n  console.write(paint.paint())\n}\n",
    );
    assert!(ok(&sandbox, "gallery", &["run"]).contains("colour 1.0.0 core 1"));
}

/// `tests/cart.test.ray` is part of `cart`: private names and imports, no binary.
#[test]
fn a_test_file_is_part_of_its_module() {
    let sandbox = Sandbox::new("test-files");
    sandbox.write("rayline.toml", "[package]\nname = \"shop\"\n");
    let cart = "import math\n\ntype Cart { prices: List<Integer> }\n\nfunction total(cart: Cart): Integer {\n  return math.sum(values: cart.prices, start: 0)\n}\n";
    sandbox.write("source/cart.ray", cart);
    sandbox.write(
        "tests/cart.test.ray",
        "suite \"cart\" {\n  test \"adds\" {\n    expect total(sample()) == 3\n  }\n\n  test \"by dot\" {\n    expect sample().total() == 3\n  }\n}\n\nfunction sample(): Cart {\n  return Cart(prices: [1, 2])\n}\n",
    );
    sandbox.write("source/main.ray", "import console\n\nfunction main() uses console {\n  console.write(\"hi\")\n}\n");
    assert!(ok(&sandbox, ".", &["test"]).contains("2 passed"));
    for file in ["tests/cart.test.ray", "source/cart.ray"] {
        assert!(ok(&sandbox, ".", &["test", file, "--no-cache"]).contains("2 passed"), "{file}");
    }
    ok(&sandbox, ".", &["check"]);
    ok(&sandbox, ".", &["build"]);

    // Changing what is private there runs its tests again.
    sandbox.write("source/cart.ray", &cart.replace("start: 0", "start: 1"));
    let changed = sandbox.rayline(".", &["test"]);
    assert!(!changed.status.success() && text(&changed).contains("is 4"), "{}", text(&changed));
}

fn signal(server: &Running, name: &str) {
    let sent = Command::new("kill").args([name, &server.0.id().to_string()]).status().expect("kill");
    assert!(sent.success());
}

#[test]
fn a_signal_stops_the_server_after_the_requests_in_flight() {
    use std::os::unix::process::ExitStatusExt;

    let sandbox = Sandbox::new("shutdown");
    let port = std::net::TcpListener::bind("127.0.0.1:0").expect("port").local_addr().expect("address").port();
    let source = format!(
        r#"import console
import http
import time

function handle(request: http.Request): http.Reply
  uses clock
{{
  if request.path == "/slow" {{
    time.sleep(time.seconds(1))
  }}
  if request.path == "/stuck" {{
    time.sleep(time.seconds(60))
  }}
  return http.reply(status: 200, body: "done")
}}

function main() uses console, listen, clock {{
  match http.serve(address: "127.0.0.1", port: {port}, handler: request => handle(request)) {{
    _ => console.write("stopped")
    error: http.Error => console.write(error.message)
  }}
}}
"#
    );
    sandbox.write("s.ray", &source);
    ok(&sandbox, ".", &["build", "s.ray", "-o", "server"]);
    let start = || {
        let mut command = Command::new(sandbox.path.join("server"));
        let server = Running(command.stdout(std::process::Stdio::piped()).spawn().expect("server"));
        for attempt in 0.. {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            assert!(attempt < 100, "the server did not start");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        server
    };
    let pause = || std::thread::sleep(std::time::Duration::from_millis(300));

    for name in ["-TERM", "-INT"] {
        let mut server = start();
        // A connection kept open with nothing to ask does not hold it back.
        let mut idle = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        idle.write_all(b"GET / HTTP/1.1\r\n\r\n").expect("send");
        let slow = std::thread::spawn(move || send(port, "GET /slow HTTP/1.1\r\n\r\n"));
        pause();
        let asked = std::time::Instant::now();
        signal(&server, name);
        let response = slow.join().expect("request");
        assert!(response.starts_with("HTTP/1.1 200") && response.ends_with("done"), "{response}");
        let status = server.0.wait().expect("exit");
        assert!(status.success() && asked.elapsed().as_secs() < 8, "{status} after {:?}", asked.elapsed());
        let mut written = String::new();
        server.0.stdout.take().expect("output").read_to_string(&mut written).expect("read");
        assert_eq!(written, "stopped\n");
    }

    // `rayline run` becomes the program, so a signal to it alone is enough.
    let mut command = Command::new(env!("CARGO_BIN_EXE_rayline"));
    command.args(["run", "s.ray"]).current_dir(&sandbox.path).env("RAYLINE_CACHE", sandbox.path.join("cache"));
    let mut server = Running(command.stdout(std::process::Stdio::piped()).spawn().expect("rayline"));
    for attempt in 0.. {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        assert!(attempt < 1200, "the server did not start");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    signal(&server, "-INT");
    assert!(server.0.wait().expect("exit").success());
    let mut written = String::new();
    server.0.stdout.take().expect("output").read_to_string(&mut written).expect("read");
    assert_eq!(written, "stopped\n");

    // A second signal does not wait.
    let mut server = start();
    let mut stuck = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stuck.write_all(b"GET /stuck HTTP/1.1\r\n\r\n").expect("send");
    pause();
    let asked = std::time::Instant::now();
    signal(&server, "-TERM");
    pause();
    signal(&server, "-TERM");
    let status = server.0.wait().expect("exit");
    assert!(status.signal() == Some(15) && asked.elapsed().as_secs() < 8, "{status}");
}

#[test]
fn a_program_without_a_server_keeps_the_default_signals() {
    use std::os::unix::process::ExitStatusExt;

    let sandbox = Sandbox::new("signals");
    sandbox.write("w.ray", "import time\n\nfunction main() uses clock {\n  time.sleep(time.seconds(60))\n}\n");
    ok(&sandbox, ".", &["build", "w.ray", "-o", "waiting"]);
    let mut program = Running(Command::new(sandbox.path.join("waiting")).spawn().expect("program"));
    std::thread::sleep(std::time::Duration::from_millis(200));
    signal(&program, "-TERM");
    assert_eq!(program.0.wait().expect("exit").signal(), Some(15));
}
