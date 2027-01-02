//! The language server, spoken to as an editor would.
mod common;

use common::Sandbox;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const SHAPES: &str = r#"/// A plane figure.
public type Shape = Circle(radius: Integer) | Square(side: Integer)

public type Point { x: Integer, y: Integer }

/// The surface it covers.
public function area(shape: Shape): Integer {
  return match shape {
    Circle(radius) => 3 * radius * radius
    Square(side) => side * side
  }
}
"#;

const MAIN: &str = r#"import console

import source.shapes

function total(items: List<shapes.Shape>): Integer {
  mutable sum = 0
  for item in items {
    sum = sum + item.area()
  }
  return sum
}

function main() uses console {
  origin = shapes.Point(x: 0, y: 0)
  figure = shapes.Circle(radius: 2)
  console.write(total([figure]) + origin.x)
}
"#;

const TEST_FILE: &str = r#"test "a circle" {
  expect total([shapes.Circle(radius: 1)]) == 3
}
"#;

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next: i64,
    diagnostics: std::collections::HashMap<String, Vec<Value>>,
    root: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(sandbox: &Sandbox) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rayline"))
            .arg("lsp")
            .env("RAYLINE_CACHE", sandbox.path.join("cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("server");
        let input = child.stdin.take().expect("input");
        let output = BufReader::new(child.stdout.take().expect("output"));
        let root = format!("file://{}", sandbox.path.canonicalize().expect("path").display());
        let mut server = Server { child, input, output, next: 0, diagnostics: Default::default(), root };
        server.request("initialize", json!({ "capabilities": {} }));
        server.notify("initialized", json!({}));
        server
    }

    fn send(&mut self, message: Value) {
        let body = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("send");
        self.input.flush().expect("flush");
    }

    fn receive(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            assert!(self.output.read_line(&mut line).expect("header") > 0, "the server stopped");
            if let Some(value) = line.strip_prefix("Content-Length: ") {
                length = value.trim().parse().expect("length");
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).expect("body");
        let message: Value = serde_json::from_slice(&body).expect("json");
        if message["method"] == "textDocument/publishDiagnostics" {
            let uri = message["params"]["uri"].as_str().expect("uri").to_string();
            self.diagnostics.insert(uri, message["params"]["diagnostics"].as_array().expect("list").clone());
        }
        message
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message = self.receive();
            if message["id"] == id {
                assert!(message["error"].is_null(), "{method}: {}", message["error"]);
                return message["result"].clone();
            }
        }
    }

    fn uri(&self, file: &str) -> String {
        format!("{}/{file}", self.root)
    }

    fn open(&mut self, file: &str, text: &str) {
        let uri = self.uri(file);
        let document = json!({ "uri": uri, "languageId": "ray", "version": 1, "text": text });
        self.notify("textDocument/didOpen", json!({ "textDocument": document }));
    }

    fn change(&mut self, file: &str, text: &str) {
        let uri = self.uri(file);
        self.notify(
            "textDocument/didChange",
            json!({ "textDocument": { "uri": uri, "version": 2 }, "contentChanges": [{ "text": text }] }),
        );
    }

    /// Asks about the position just after `before` in `text`.
    fn at(&mut self, method: &str, file: &str, text: &str, before: &str, extra: Value) -> Value {
        let uri = self.uri(file);
        let mut params = json!({ "textDocument": { "uri": uri }, "position": position(text, before) });
        for (key, value) in extra.as_object().into_iter().flatten() {
            params[key] = value.clone();
        }
        self.request(method, params)
    }

    /// Waits until the diagnostics of `file` satisfy `done`.
    fn problems(&mut self, file: &str, done: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let uri = self.uri(file);
        loop {
            if let Some(found) = self.diagnostics.get(&uri) {
                if done(found) {
                    return found.clone();
                }
            }
            self.receive();
        }
    }
}

fn position(text: &str, before: &str) -> Value {
    let at = text.find(before).unwrap_or_else(|| panic!("`{before}` not found")) + before.len();
    let line = text[..at].matches('\n').count();
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    json!({ "line": line, "character": at - start })
}

fn labels(result: &Value) -> Vec<String> {
    result.as_array().expect("items").iter().map(|i| i["label"].as_str().expect("label").to_string()).collect()
}

fn project(name: &str) -> (Sandbox, Server) {
    let sandbox = Sandbox::new(name);
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/shapes.ray", SHAPES);
    sandbox.write("source/main.ray", MAIN);
    sandbox.write("tests/main.test.ray", TEST_FILE);
    let mut server = Server::start(&sandbox);
    server.open("source/main.ray", MAIN);
    server.problems("source/main.ray", |d| d.is_empty());
    (sandbox, server)
}

const M: &str = "source/main.ray";

#[test]
fn reports_problems_and_solves_them() {
    let (_sandbox, mut server) = project("lsp-problems");
    let broken = MAIN.replace("mutable sum = 0", "sum = 0");
    server.change(M, &broken);
    let found = server.problems(M, |d| !d.is_empty());
    assert_eq!(found[0]["code"], "mutability", "{found:?}");

    let uri = server.uri(M);
    let whole = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 30, "character": 0 } });
    let actions = server.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": uri }, "range": whole, "context": { "diagnostics": [] } }),
    );
    let titles: Vec<&str> = actions.as_array().expect("actions").iter().filter_map(|a| a["title"].as_str()).collect();
    assert!(titles.iter().any(|t| t.contains("mutable sum")), "{titles:?}");

    // A missing case and a missing import are offered as fixes.
    let incomplete = MAIN.replace("  console.write(", "  match figure {\n    Circle(_) => {}\n  }\n  console.write(");
    server.change(M, &incomplete);
    server.problems(M, |d| d.iter().any(|d| d["code"] == "match"));
    let actions = server.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": uri }, "range": whole, "context": { "diagnostics": [] } }),
    );
    let arms = actions.as_array().expect("actions").iter().find(|a| a["title"] == "Add the missing cases");
    let edit = arms.expect("the arms").to_string();
    assert!(edit.contains("Square(side) => {}"), "{edit}");

    let unsorted = format!("import time\n{MAIN}");
    server.change(M, &unsorted);
    server.problems(M, |d| d.iter().any(|d| d["code"] == "unused"));
    let actions = server.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": uri }, "range": whole, "context": { "diagnostics": [], "only": ["source"] } }),
    );
    let titles: Vec<&str> = actions.as_array().expect("actions").iter().filter_map(|a| a["title"].as_str()).collect();
    assert!(titles.contains(&"Organise imports"), "{titles:?}");
}

#[test]
fn explains_and_navigates() {
    let (_sandbox, mut server) = project("lsp-navigate");
    let hover = server.at("textDocument/hover", M, MAIN, "item.ar", json!({}));
    let shown = hover["contents"]["value"].as_str().expect("hover");
    assert!(shown.contains("function area(shape: shapes") || shown.contains("function area(shape: Shape"), "{shown}");
    assert!(shown.contains("The surface it covers."), "{shown}");

    let definition = server.at("textDocument/definition", M, MAIN, "item.ar", json!({}));
    assert!(definition["uri"].as_str().expect("uri").ends_with("shapes.ray"), "{definition}");
    assert_eq!(definition["range"]["start"]["line"], 6);

    let of_type = server.at("textDocument/typeDefinition", M, MAIN, "console.write(total([fig", json!({}));
    assert!(of_type["uri"].as_str().expect("uri").ends_with("shapes.ray"), "{of_type}");

    let context = json!({ "context": { "includeDeclaration": true } });
    let references = server.at("textDocument/references", M, MAIN, "function tot", context);
    assert_eq!(references.as_array().expect("references").len(), 3, "{references}");

    let highlights = server.at("textDocument/documentHighlight", M, MAIN, "mutable su", json!({}));
    assert_eq!(highlights.as_array().expect("highlights").len(), 4, "{highlights}");

    let uri = server.uri(M);
    let document = json!({ "textDocument": { "uri": uri } });
    let symbols = server.request("textDocument/documentSymbol", document.clone());
    let names: Vec<&str> = symbols.as_array().expect("symbols").iter().filter_map(|s| s["name"].as_str()).collect();
    assert_eq!(names, ["total", "main"]);
    let found = server.request("workspace/symbol", json!({ "query": "are" }));
    assert_eq!(found[0]["name"], "area", "{found}");

    let prepared = server.at("textDocument/prepareCallHierarchy", M, MAIN, "function tot", json!({}));
    let incoming = server.request("callHierarchy/incomingCalls", json!({ "item": prepared[0] }));
    assert_eq!(incoming[0]["from"]["name"], "main", "{incoming}");
    let outgoing = server.request("callHierarchy/outgoingCalls", json!({ "item": prepared[0] }));
    assert_eq!(outgoing[0]["to"]["name"], "area", "{outgoing}");

    let lenses = server.request("textDocument/codeLens", document.clone());
    let titles: Vec<&str> =
        lenses.as_array().expect("lenses").iter().filter_map(|l| l["command"]["title"].as_str()).collect();
    assert_eq!(titles, ["2 references", "$(play) Run"]);

    // A test file sees the private functions of its module.
    const T: &str = "tests/main.test.ray";
    server.open(T, TEST_FILE);
    server.problems(T, |d| d.is_empty());
    let lenses = server.request("textDocument/codeLens", json!({ "textDocument": { "uri": server.uri(T) } }));
    assert_eq!(lenses[0]["command"]["title"], "$(beaker) Run test", "{lenses}");
    let hover = server.at("textDocument/hover", T, TEST_FILE, "expect tot", json!({}));
    assert!(hover.to_string().contains("function total"), "{hover}");
    let definition = server.at("textDocument/definition", T, TEST_FILE, "expect tot", json!({}));
    assert!(definition.to_string().contains("source/main.ray"), "{definition}");
}

#[test]
fn explains_the_c_types_and_what_a_pointer_does() {
    let (_sandbox, mut server) = project("lsp-pointers");
    let text = "import ffi\n\nforeign function fill(values: List<Signed32>, length: Unsigned64 = values.length) from \"c\"\n\nfunction main() uses ffi {\n  one = ffi.allocate<Signed32>()\n  one.write(1)\n  _ = one.cast<Unsigned32>().read()\n  fill([one.read()])\n  one.free()\n}\n";
    server.change(M, text);
    // Where the cursor is, what hover says and what the definition lists.
    let cases = [
        ("values: Li", "type List", "type List<T>"),
        ("List<Sig", "type Signed32", "type Signed32"),
        ("length: Unsig", "type Unsigned64", "type Unsigned64"),
        ("one.fr", "method Pointer<Signed32>.free()", "Pointer.free()"),
        ("one.wri", "method Pointer<Signed32>.write(", "Pointer.write(value: T)"),
        ("one.ca", "method Pointer<Signed32>.cast<T>()", "Pointer.cast<T>(): Pointer<T>"),
    ];
    for (before, shown, listed) in cases {
        let hover = server.at("textDocument/hover", M, text, before, json!({}));
        let value = hover["contents"]["value"].as_str().unwrap_or_default();
        assert!(value.contains(shown), "{before}: {hover}");
        let definition = server.at("textDocument/definition", M, text, before, json!({}));
        let line = definition["range"]["start"]["line"].as_u64().unwrap_or_else(|| panic!("{before}: {definition}"));
        let path = definition["uri"].as_str().expect("uri").trim_start_matches("file://");
        let source = std::fs::read_to_string(path).expect("builtins");
        assert_eq!(source.lines().nth(line as usize), Some(listed), "{before}");
    }
}

#[test]
fn a_module_is_explained_where_it_is_named() {
    let (sandbox, mut server) = project("lsp-module-doc");
    sandbox.write("source/notes.ray", "/// Keeps notes.\n\n/// One of them.\npublic type Note = Text\n");
    let text = "import files\nimport source.notes\n\nfunction main() uses files {\n  note: notes.Note = \"a\"\n  _ = files.exists(note)\n}\n";
    server.change(M, text);
    for (before, shown) in
        [("import fi", "Files and directories."), ("_ = fi", "Files and directories."), ("note: no", "Keeps notes.")]
    {
        let hover = server.at("textDocument/hover", M, text, before, json!({}));
        assert!(hover["contents"]["value"].as_str().unwrap_or_default().contains(shown), "{before}: {hover}");
    }
}

#[test]
fn finds_the_implementations_of_an_interface() {
    let (sandbox, mut server) = project("lsp-implementations");
    let main = r#"import source.shapes { Shape, Square }

type Circle { radius: Integer } is Shape

function area(circle: Circle): Integer {
  return circle.radius
}

function total(shape: Shape): Integer {
  return shape.area()
}

function main() {
  _ = total(Circle(radius: 1))
  _ = total(Square(side: 1))
}
"#;
    let shapes = r#"public interface Shape {
  area(self): Integer
}

public type Square { side: Integer } is Shape

public function area(square: Square): Integer {
  return square.side
}

public type Holder<T> { item: T } is Box<T>

public interface Box<T> {
  held(self): T
}

public function held<T>(holder: Holder<T>): T {
  return holder.item
}

public function boxed(): Box<Integer> {
  return Holder(item: 1)
}
"#;
    sandbox.write("source/shapes.ray", shapes);
    server.open("source/shapes.ray", shapes);
    server.open("source/main.ray", main);
    let at = |file: &str, text: &str, before: &str| json!({ "textDocument": { "uri": server_uri(&sandbox, file) }, "position": position(text, before) });
    let lines = |found: &Value| -> Vec<(String, u64)> {
        found
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| {
                let uri = l["uri"].as_str().unwrap_or_default();
                (uri.rsplit('/').next().unwrap_or_default().to_string(), l["range"]["start"]["line"].as_u64().unwrap())
            })
            .collect()
    };
    let here = |file: &str, line| (file.to_string(), line);

    // From the declaration and from a mention of the interface.
    for place in [at("source/shapes.ray", shapes, "public interface "), at("source/main.ray", main, "(shape: ")] {
        let types = server.request("textDocument/implementation", place);
        assert_eq!(lines(&types), [here("main.ray", 2), here("shapes.ray", 4)], "{types}");
    }
    // From the method and from a call through it.
    for place in [at("source/shapes.ray", shapes, "interface Shape {\n  "), at("source/main.ray", main, "shape.")] {
        let functions = server.request("textDocument/implementation", place);
        assert_eq!(lines(&functions), [here("main.ray", 4), here("shapes.ray", 6)], "{functions}");
    }
    // Generic interfaces and types.
    let types = server.request("textDocument/implementation", at("source/shapes.ray", shapes, "interface Box"));
    assert_eq!(lines(&types), [here("shapes.ray", 10)], "{types}");
    let functions = server.request("textDocument/implementation", at("source/shapes.ray", shapes, "Box<T> {\n  "));
    assert_eq!(lines(&functions), [here("shapes.ray", 16)], "{functions}");

    // Renaming a method takes its implementations along.
    let mut rename = at("source/shapes.ray", shapes, "interface Shape {\n  ");
    rename["newName"] = json!("size");
    let edit = server.request("textDocument/rename", rename);
    let edits: usize =
        edit["changes"].as_object().expect("changes").values().map(|e| e.as_array().map_or(0, Vec::len)).sum();
    assert_eq!(edits, 4, "{edit}");

    let item =
        server.request("textDocument/prepareTypeHierarchy", at("source/shapes.ray", shapes, "public interface "));
    assert_eq!(item[0]["name"], "Shape", "{item}");
    let below = server.request("typeHierarchy/subtypes", json!({ "item": item[0] }));
    assert_eq!(labels_of(&below), ["Circle", "Square"], "{below}");
    let above = server.request("typeHierarchy/supertypes", json!({ "item": below[0] }));
    assert_eq!(labels_of(&above), ["Shape"], "{above}");
}

fn labels_of(items: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = items.as_array().into_iter().flatten().filter_map(|i| i["name"].as_str()).collect();
    names.sort_unstable();
    names
}

#[test]
fn completes_what_fits() {
    let (_sandbox, mut server) = project("lsp-complete");
    let ask = |server: &mut Server, text: &str, before: &str| {
        server.change(M, text);
        labels(&server.at("textDocument/completion", M, text, before, json!({})))
    };
    // A name, while the line is still half written.
    let text = MAIN.replace("  console.write(total([figure]) + origin.x)", "  console.write(fig");
    let found = ask(&mut server, &text, "  console.write(fig");
    assert!(found.contains(&"figure".to_string()) && found.contains(&"total".to_string()), "{found:?}");
    // Fields after a dot.
    let text = MAIN.replace("+ origin.x)", "+ origin.)");
    let found = ask(&mut server, &text, "+ origin.");
    assert!(found.contains(&"x".to_string()) && found.contains(&"y".to_string()), "{found:?}");
    // Public names of a module.
    let text = MAIN.replace("figure = shapes.Circle(radius: 2)", "figure = shapes.");
    let found = ask(&mut server, &text, "figure = shapes.");
    assert!(found.contains(&"Circle".to_string()) && found.contains(&"area".to_string()), "{found:?}");
    // Types.
    let text = MAIN.replace("mutable sum = 0", "mutable sum: In = 0");
    let found = ask(&mut server, &text, "mutable sum: In");
    assert!(found.contains(&"Integer".to_string()), "{found:?}");
    // The cases of a match.
    let text = MAIN.replace("  console.write(", "  match figure {\n    \n  }\n  console.write(");
    let found = ask(&mut server, &text, "match figure {\n    ");
    assert!(found.contains(&"Circle".to_string()) && found.contains(&"Square".to_string()), "{found:?}");
    // A library not imported yet, with its import.
    let text = MAIN.replace("  console.write(total", "  files.\n  console.write(total");
    server.change(M, &text);
    let items = server.at("textDocument/completion", M, &text, "  files.", json!({}));
    let exists = items.as_array().expect("items").iter().find(|i| i["label"] == "exists").expect("files.exists");
    assert_eq!(exists["additionalTextEdits"][0]["newText"], "import files\n");
    // Imports, permissions and declarations.
    let found = ask(&mut server, &format!("import \n{MAIN}"), "import ");
    assert!(found.contains(&"time".to_string()) && found.contains(&"source.shapes".to_string()), "{found:?}");
    let found = ask(&mut server, &MAIN.replace("uses console", "uses con"), "uses con");
    assert!(found.contains(&"console".to_string()), "{found:?}");
    let found = ask(&mut server, &format!("{MAIN}\nfu"), "}\n\nfu");
    assert!(found.contains(&"function".to_string()), "{found:?}");

    server.change(M, MAIN);
    let text = MAIN.replace("console.write(total([figure]) + origin.x)", "console.write(total(");
    server.change(M, &text);
    let help = server.at("textDocument/signatureHelp", M, &text, "console.write(total(", json!({}));
    assert!(help["signatures"][0]["label"].as_str().expect("label").starts_with("total(items:"), "{help}");
}

#[test]
fn renames_refactors_and_formats() {
    let (sandbox, mut server) = project("lsp-change");
    let renamed = server.at("textDocument/rename", M, MAIN, "item.ar", json!({ "newName": "surface" }));
    let changes = renamed["changes"].as_object().expect("changes");
    assert_eq!(changes.len(), 2, "{renamed}");
    assert!(renamed.to_string().matches("surface").count() == 2, "{renamed}");
    let field = server.at("textDocument/rename", M, MAIN, "Point(x", json!({ "newName": "horizontal" }));
    assert_eq!(field.to_string().matches("horizontal").count(), 3, "{field}");

    // A name that is taken would break the program: it is refused.
    let uri = server.uri(M);
    server.send(json!({ "jsonrpc": "2.0", "id": 999, "method": "textDocument/rename",
        "params": { "textDocument": { "uri": uri }, "position": position(MAIN, "mutable su"), "newName": "items" } }));
    let refused = loop {
        let message = server.receive();
        if message["id"] == 999 {
            break message;
        }
    };
    assert!(refused["error"]["message"].as_str().expect("error").contains("cannot rename"), "{refused}");

    let select = |from: &str, to: &str| json!({ "start": position(MAIN, from), "end": position(MAIN, to) });
    let refactor = |server: &mut Server, range: Value| -> Vec<Value> {
        let params = json!({ "textDocument": { "uri": uri }, "range": range,
            "context": { "diagnostics": [], "only": ["refactor"] } });
        server.request("textDocument/codeAction", params).as_array().expect("actions").clone()
    };
    let titles =
        |actions: &[Value]| actions.iter().map(|a| a["title"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
    let found = refactor(&mut server, select("console.write(total([figure]) + ", "+ origin.x"));
    assert!(titles(&found).contains(&"Extract into variable".to_string()), "{found:?}");
    let found = refactor(&mut server, select("figure = shapes.Circle(radius: ", "figure = shapes.Circle(radius: 2"));
    assert!(titles(&found).contains(&"Extract into constant".to_string()), "{found:?}");
    let found = refactor(
        &mut server,
        select("  return sum\n}\n\nfunction main() uses console {\n  ", "  console.write(total([figure]) + origin.x)"),
    );
    assert!(titles(&found).contains(&"Extract into function".to_string()), "{:?}", titles(&found));
    let found = refactor(&mut server, select("  fig", "  fig"));
    assert!(titles(&found).contains(&"Inline `figure`".to_string()), "{:?}", titles(&found));
    let found = refactor(&mut server, select("function tot", "function tot"));
    assert!(titles(&found).contains(&"Move `total` to source/total.ray".to_string()), "{:?}", titles(&found));

    let moved = sandbox.path.join("source/forms.ray");
    let renamed = server.request(
        "workspace/willRenameFiles",
        json!({ "files": [{ "oldUri": server_uri(&sandbox, "source/shapes.ray"), "newUri": format!("file://{}", moved.display()) }] }),
    );
    let edit = renamed.to_string();
    assert!(edit.contains("\"source.forms\"") && edit.contains("\"forms\""), "{edit}");

    let messy = MAIN.replace("  mutable sum = 0", "  mutable   sum=0");
    server.change(M, &messy);
    let edits = server.request(
        "textDocument/formatting",
        json!({ "textDocument": { "uri": uri }, "options": { "tabSize": 2, "insertSpaces": true } }),
    );
    assert_eq!(edits[0]["newText"], "  mutable sum = 0\n", "{edits}");
}

fn server_uri(sandbox: &Sandbox, file: &str) -> String {
    format!("file://{}/{file}", sandbox.path.canonicalize().expect("path").display())
}

#[test]
fn colours_folds_and_hints() {
    let (_sandbox, mut server) = project("lsp-view");
    let uri = server.uri(M);
    let document = json!({ "textDocument": { "uri": uri } });
    let tokens = server.request("textDocument/semanticTokens/full", document.clone());
    assert!(tokens["data"].as_array().expect("tokens").len() > 100, "{tokens}");
    let folds = server.request("textDocument/foldingRange", document.clone());
    assert!(folds.as_array().expect("folds").len() >= 3, "{folds}");
    let selection = server.request(
        "textDocument/selectionRange",
        json!({ "textDocument": { "uri": uri }, "positions": [position(MAIN, "item.ar")] }),
    );
    assert!(selection[0]["parent"]["parent"].is_object(), "{selection}");
    let whole = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 30, "character": 0 } });
    let hints = server.request("textDocument/inlayHint", json!({ "textDocument": { "uri": uri }, "range": whole }));
    let shown: Vec<&str> = hints.as_array().expect("hints").iter().filter_map(|h| h["label"].as_str()).collect();
    assert!(
        shown.contains(&": Integer") && shown.contains(&": shapes.Shape") || shown.contains(&": Shape"),
        "{shown:?}"
    );
}

#[test]
fn every_mention_leads_to_its_declaration() {
    let (_sandbox, mut server) = project("lsp-mentions");
    let line = |result: &Value| result["range"]["start"]["line"].as_u64();
    // A type in a signature, its module prefix, a variant field and an import.
    for (before, expected) in
        [("items: List<shapes.Sha", 1), ("items: List<sha", 0), ("shapes.Circle(rad", 1), ("import source.sha", 0)]
    {
        let found = server.at("textDocument/definition", M, MAIN, before, json!({}));
        assert_eq!(line(&found), Some(expected), "{before}: {found}");
    }
    for before in ["function main() uses cons", "console.write", "items: Li"] {
        let found = server.at("textDocument/hover", M, MAIN, before, json!({}));
        assert!(found["contents"].is_object(), "{before}: {found}");
    }
    let edit = server.at("textDocument/rename", M, MAIN, "items: List<shapes.Sha", json!({ "newName": "Figure" }));
    assert_eq!(edit["changes"].as_object().expect("changes").len(), 2, "{edit}");
}

#[test]
fn a_bundled_library_opens_without_problems() {
    let (_sandbox, mut server) = project("lsp-library");
    let text = format!(
        "import time\n{}",
        MAIN.replace("  console.write(", "  console.write(\"{time.now()}\")\n  console.write(")
    );
    server.change(M, &text);
    let found = server.at("textDocument/definition", M, &text, "time.no", json!({}));
    let uri = found["uri"].as_str().expect("library file").to_string();
    let source = std::fs::read_to_string(uri.trim_start_matches("file://")).expect("source");
    let document = json!({ "uri": uri, "languageId": "ray", "version": 1, "text": source });
    server.notify("textDocument/didOpen", json!({ "textDocument": document }));
    // Two requests, so that whatever opening it published has arrived.
    for _ in 0..2 {
        server.request("textDocument/foldingRange", json!({ "textDocument": { "uri": uri } }));
    }
    assert!(server.diagnostics.get(&uri).is_none_or(Vec::is_empty), "{:?}", server.diagnostics.get(&uri));
    let at = position(&source, "function now(): Inst");
    let found = server.request("textDocument/definition", json!({ "textDocument": { "uri": uri }, "position": at }));
    assert_eq!(found["uri"].as_str(), Some(uri.as_str()), "{found}");
}

#[test]
fn applies_the_edits_the_editor_sends() {
    let (_sandbox, mut server) = project("lsp-edits");
    let uri = server.uri(M);
    // Two edits in one message, the second counted after the first.
    let at = |line: u32, from: u32, to: u32| json!({ "start": { "line": line, "character": from }, "end": { "line": line, "character": to } });
    server.notify(
        "textDocument/didChange",
        json!({ "textDocument": { "uri": uri, "version": 2 }, "contentChanges": [
            { "range": at(5, 2, 10), "text": "" },
            { "range": at(5, 2, 5), "text": "summed" },
        ] }),
    );
    let found = server.problems(M, |d| !d.is_empty());
    assert!(found.iter().any(|d| d["message"].as_str().is_some_and(|m| m.contains("sum"))), "{found:?}");
}

#[test]
fn writes_what_is_already_known() {
    let (sandbox, mut server) = project("lsp-writes");
    let _ = &sandbox;
    let text = MAIN.replace(
        "  console.write(",
        "  half = 2\n  p = shapes.Point(x: 1)\n  _ = missing(half, \"a\")\n  figure.\n  console.write(",
    );
    server.change(M, &text);
    let uri = server.uri(M);
    let titles = |server: &mut Server, before: &str| {
        let range = json!({ "start": position(&text, before), "end": position(&text, before) });
        let params = json!({ "textDocument": { "uri": uri }, "range": range,
            "context": { "diagnostics": [], "only": ["refactor"] } });
        server.request("textDocument/codeAction", params).to_string()
    };
    for (before, expected) in [
        ("  half", "Add the type"),
        ("p = shapes.Point(x: ", "Add the missing arguments"),
        ("_ = miss", "Create function `missing`"),
    ] {
        let found = titles(&mut server, before);
        assert!(found.contains(expected), "{before}: {found}");
    }
    let found = server.at("textDocument/completion", M, &text, "  figure.", json!({}));
    assert!(labels(&found).contains(&"match".to_string()), "{found}");
    let found = server.at("textDocument/hover", M, &text, "  orig", json!({}));
    assert!(found["contents"]["value"].as_str().is_some_and(|v| v.contains("Go to `Point`")), "{found}");
}

#[test]
fn built_ins_have_somewhere_to_go() {
    let (_sandbox, mut server) = project("lsp-builtins");
    let text =
        MAIN.replace("  console.write(", "  console.write(\"{[1].get(0)} {\"a\".trim().length}\")\n  console.write(");
    server.change(M, &text);
    for (before, listed) in [
        ("items: Li", "type List"),
        ("console.wri", "public function write"),
        ("uses cons", "permission console"),
        ("[1].ge", "List.get"),
        ("\"a\".tri", "Text.trim"),
        (".trim().leng", "Text.length"),
    ] {
        let found = server.at("textDocument/definition", M, &text, before, json!({}));
        let path = found["uri"]
            .as_str()
            .unwrap_or_else(|| panic!("{before}: {found}"))
            .trim_start_matches("file://")
            .to_string();
        let source = std::fs::read_to_string(path).expect("builtins");
        let line = found["range"]["start"]["line"].as_u64().expect("line") as usize;
        let line = source.lines().nth(line).expect("line");
        assert!(line.starts_with(listed), "{before}: {line}");
    }
}

#[test]
fn completes_a_name_that_already_has_parentheses() {
    let (_sandbox, mut server) = project("lsp-callee");
    for (typed, wanted) in
        [("  console.wri(1)", "write"), ("  console.write(tot([figure]))", "total"), ("  _ = figure.are()", "area")]
    {
        let before = &typed[..typed.rfind("(").expect("call")];
        let before = if wanted == "total" { "  console.write(tot" } else { before };
        let text = MAIN.replace("  console.write(total([figure]) + origin.x)", typed);
        server.change(M, &text);
        let found = server.at("textDocument/completion", M, &text, before, json!({}));
        let item = found.as_array().expect("items").iter().find(|i| i["label"] == wanted);
        let item = item.unwrap_or_else(|| panic!("{typed}: {found}"));
        assert!(!item["insertText"].as_str().is_some_and(|t| t.contains('(')), "{item}");
    }
}

const SWEEP_MAIN: &str = include_str!("sweep/main.ray");
const SWEEP_SHAPES: &str = include_str!("sweep/shapes.ray");

const KEYWORDS: &str = "import type function public fails fail try or match if else for in while return mutable uses \
                        test expect parallel true false none break continue";

/// The words of a line that are code, with their columns: not comments, nor
/// the text of strings, but what is between braces in one.
fn code_words(line: &str) -> Vec<(usize, &str)> {
    let (mut out, mut quoted, mut braces) = (Vec::new(), false, false);
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' if !braces => quoted = !quoted,
            '{' if quoted => braces = true,
            '}' if quoted => braces = false,
            '/' if !quoted && line[at..].starts_with("//") => break,
            _ if (!quoted || braces) && (c.is_ascii_alphabetic() || c == '_') => {
                let mut end = at + 1;
                while let Some(&(i, c)) = chars.peek() {
                    if !(c.is_ascii_alphanumeric() || c == '_') {
                        break;
                    }
                    end = i + 1;
                    chars.next();
                }
                out.push((at, &line[at..end]));
            }
            _ => {}
        }
    }
    out
}

/// What the editor had closed by itself and is still after the cursor.
fn autoclosed(typed: &str) -> String {
    let mut open = Vec::new();
    for c in typed.chars() {
        match c {
            '"' if open.last() == Some(&'"') => {
                open.pop();
            }
            '"' => open.push('"'),
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            ')' | ']' | '}' if open.last() == Some(&c) => {
                open.pop();
            }
            _ => {}
        }
    }
    // The brace of a block comes with its own line.
    if typed.trim_end().ends_with('{') {
        open.pop();
    }
    open.into_iter().rev().collect()
}

/// Hover and definition on every name, and completion while each one is typed,
/// both over existing code and as new code.
#[test]
fn every_name_can_be_explained_followed_and_completed() {
    let sandbox = Sandbox::new("lsp-sweep");
    sandbox.write("rayline.toml", "[package]\nname = \"sweep\"\n");
    sandbox.write("source/shapes.ray", SWEEP_SHAPES);
    sandbox.write("source/main.ray", SWEEP_MAIN);
    let mut server = Server::start(&sandbox);
    let mut missing = Vec::new();
    for (file, source) in [("source/main.ray", SWEEP_MAIN), ("source/shapes.ray", SWEEP_SHAPES)] {
        server.open(file, source);
        let uri = server.uri(file);
        let lines: Vec<&str> = source.lines().collect();
        for (number, line) in lines.iter().enumerate() {
            let mut previous = "";
            for (column, word) in code_words(line) {
                let before = &line[..column];
                let declares = ["function", "type", "for", "mutable"].contains(&previous)
                    || (before.trim().is_empty() || before == "public ")
                        && line[column + word.len()..].starts_with(" = ");
                previous = word;
                if KEYWORDS.split(' ').any(|k| k == word) || before.trim_end() == "test" {
                    continue;
                }
                let place = format!("{file}:{}:{} `{word}` in `{}`", number + 1, column + 1, line.trim());
                let params =
                    json!({ "textDocument": { "uri": uri }, "position": { "line": number, "character": column + 1 } });
                let definition = server.request("textDocument/definition", params.clone());
                if server.request("textDocument/hover", params).is_null() {
                    missing.push(format!("hover {place}"));
                }
                if definition.is_null() {
                    missing.push(format!("definition {place}"));
                    continue;
                }
                let start = &definition["range"]["start"];
                let itself =
                    definition["uri"] == uri.as_str() && start["line"] == number && start["character"] == column;
                if itself || declares || word.len() < 2 || before.starts_with("import ") {
                    continue;
                }
                let typed = format!("{before}{}", &word[..2]);
                let over = format!("{typed}{}", &line[column + word.len()..]);
                let new = format!("{typed}{}", autoclosed(&typed));
                for changed in [over, new] {
                    let mut text = lines.clone();
                    text[number] = &changed;
                    server.change(file, &(text.join("\n") + "\n"));
                    let at = json!({ "textDocument": { "uri": uri }, "position": { "line": number, "character": typed.len() } });
                    let found = server.request("textDocument/completion", at);
                    let named = format!("{word}:");
                    if !labels(&found).iter().any(|l| l == word || *l == named) {
                        missing.push(format!("completion of {place}, typed as `{}`", changed.trim()));
                    }
                }
                server.change(file, source);
            }
        }
    }
    assert!(missing.is_empty(), "{} missing:\n{}", missing.len(), missing.join("\n"));
}

#[test]
fn completes_over_what_is_left_open() {
    let (_sandbox, mut server) = project("lsp-open");
    let call = "  console.write(total([figure]) + origin.x)";
    for (typed, wanted) in [
        ("  x = (\n  console.write(\"a\")\n  tot", "total"),
        ("  x = [1,\n  tot", "total"),
        ("  console.write(\"{tot", "total"),
        ("  if tot", "total"),
        ("  for item in [figure] {\n  }\n  while fig", "figure"),
    ] {
        let text = MAIN.replace(call, typed);
        server.change(M, &text);
        let found = server.at("textDocument/completion", M, &text, typed, json!({}));
        assert!(labels(&found).iter().any(|l| l == wanted), "{typed}: {found}");
    }
    // Plain text has no names to offer.
    let text = MAIN.replace(call, "  console.write(\"tot");
    server.change(M, &text);
    let found = server.at("textDocument/completion", M, &text, "  console.write(\"tot", json!({}));
    assert_eq!(found, json!([]), "{found}");
    // Only what is not written yet is inserted after `import source.`.
    let text = MAIN.replace("import source.shapes", "import source.sha");
    server.change(M, &text);
    let found = server.at("textDocument/completion", M, &text, "import source.sha", json!({}));
    assert_eq!(labels(&found), ["shapes"]);
}

#[test]
fn documentation_reaches_every_place_it_shows() {
    let (_sandbox, mut server) = project("lsp-docs");
    let text = MAIN.replace(
        "  console.write(total([figure]) + origin.x)",
        "  console.write(total([figure]) + origin.x)\n  _ = \"a\".trim()\n  _ = shapes.area(figure)",
    );
    server.change(M, &text);
    let doc = "The surface it covers.";
    let found = server.at("textDocument/completion", M, &text, "_ = shapes.ar", json!({}));
    let item = found.as_array().expect("items").iter().find(|i| i["label"] == "area").expect("area");
    assert_eq!(item["documentation"]["value"], doc, "{item}");
    let found = server.at("textDocument/signatureHelp", M, &text, "_ = shapes.area(", json!({}));
    assert_eq!(found["signatures"][0]["documentation"]["value"], doc, "{found}");
    for (before, expected) in [("  console.wri", "as a line"), ("\"a\".tri", "Without the spaces")] {
        let found = server.at("textDocument/hover", M, &text, before, json!({}));
        assert!(found["contents"]["value"].as_str().is_some_and(|v| v.contains(expected)), "{before}: {found}");
    }
}

#[test]
fn works_with_names_imported_one_by_one() {
    let (_sandbox, mut server) = project("lsp-named");
    let named = "import console\nimport source.shapes { Shape, area }\n\nfunction main() uses console {\n  console.write(area(Circle(radius: 1)))\n  kept: Shape? = none\n  console.write(\"{kept == none}\")\n}\n";
    server.change(M, named);
    let found = server.at("textDocument/definition", M, named, "{ Shape, ar", json!({}));
    assert!(found["uri"].as_str().is_some_and(|u| u.ends_with("shapes.ray")), "{found}");
    // The path is one thing to follow, and each listed name another.
    let found = server.at("textDocument/hover", M, named, "import source.sha", json!({}));
    assert_eq!(found["range"]["end"]["character"], "import source.shapes".len(), "{found}");

    // The quick fix for a name of another file goes into the braces.
    let found = server.problems(M, |d| !d.is_empty());
    let uri = server.uri(M);
    let range = found[0]["range"].clone();
    let actions = server.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": uri }, "range": range, "context": { "diagnostics": [] } }),
    );
    let edit = actions[0]["edit"]["changes"][&uri][0]["newText"].clone();
    assert_eq!(edit, ", Circle", "{actions}");

    // Writing its name offers it with the same edit, and the braces list the rest.
    let typed = named.replace("console.write(area(Circle(radius: 1)))", "Poi");
    server.change(M, &typed);
    let found = server.at("textDocument/completion", M, &typed, "  Poi", json!({}));
    let item = found.as_array().expect("items").iter().find(|i| i["label"] == "Point").expect("Point");
    assert_eq!(item["additionalTextEdits"][0]["newText"], ", Point", "{item}");
    let listed = named.replace("{ Shape, area }", "{ Shape, area, }");
    server.change(M, &listed);
    let found = server.at("textDocument/completion", M, &listed, "area, ", json!({}));
    let offered = labels(&found);
    assert!(offered.contains(&"Point".to_string()) && !offered.contains(&"area".to_string()), "{offered:?}");
}

#[test]
fn arguments_are_documented_where_they_are_declared() {
    let (_sandbox, mut server) = project("lsp-arguments");
    let text = MAIN.replace(
        "function total(items: List<shapes.Shape>): Integer {",
        "/// Adds areas.\nfunction total(\n  /// What to measure.\n  items: List<shapes.Shape>,\n): Integer {",
    );
    server.change(M, &text);
    let found = server.at("textDocument/signatureHelp", M, &text, "console.write(total(", json!({}));
    let parameter = &found["signatures"][0]["parameters"][0];
    assert_eq!(parameter["documentation"]["value"], "What to measure.", "{found}");
    for (method, before) in
        [("textDocument/hover", "console.write(tot"), ("textDocument/completion", "console.write(tot")]
    {
        let found = server.at(method, M, &text, before, json!({})).to_string();
        assert!(found.contains("- `items`: What to measure."), "{method}: {found}");
    }
    let found = server.at("textDocument/hover", M, &text, "  for item in ite", json!({}));
    assert!(found.to_string().contains("What to measure."), "{found}");
    // The parameter and its uses are one thing to rename.
    let edit = server.at("textDocument/rename", M, &text, "  for item in ite", json!({ "newName": "shapes_in" }));
    assert_eq!(edit["changes"][&server.uri(M)].as_array().expect("edits").len(), 2, "{edit}");
}

/// Whatever is half written, what is around it keeps its meaning.
#[test]
fn half_written_code_keeps_colours_and_documentation() {
    const WHOLE: &str = "import console\n\ntype User { name: Text }\n\nfunction greet(\n  /// Who.\n  name: Text,\n  times: Integer,\n): Text {\n  return \"{name} {times}\"\n}\n\nfunction main() uses console {\n  total = 1\n  console.write(greet(\"a\", total))\n}\n";
    let (_sandbox, mut server) = project("lsp-half");
    let uri = server.uri(M);
    for (old, new) in [
        ("name: Text,\n  times", "name: ,\n  times"),
        ("name: Text,\n  times", "name: List<,\n  times"),
        ("times: Integer,", "times"),
        ("times: Integer,", "times: "),
        ("): Text {", "): {"),
        ("): Text {", "Text {"),
        ("): Text {\n  return \"{name} {times}\"\n}", "): Text"),
        ("total = 1", "total = "),
        ("console.write(greet(\"a\", total))", "console.write(\""),
        ("type User { name: Text }", "type User { name: }"),
        ("uses console {", "uses {"),
        ("greet(\"a\", total)", "greet(name: )"),
        ("greet(\"a\", total)", "greet(\"a\" + )"),
        ("total = 1", "total = greet(name: \"a\", times: )"),
        ("total = 1", "total = 1\n  while total <"),
        ("total = 1", "total = 1\n  for item"),
        ("total = 1", "total = 1\n  if total ="),
        ("total = 1", "total = 1\n  match total {\n    one =>\n  }"),
    ] {
        let text = WHOLE.replacen(old, new, 1);
        server.change(M, &text);
        let data = server.request("textDocument/semanticTokens/full", json!({ "textDocument": { "uri": uri } }));
        let data: Vec<u64> = data["data"].as_array().expect("tokens").iter().filter_map(Value::as_u64).collect();
        let (mut line, mut column, mut coloured) = (0, 0, Vec::new());
        for token in data.chunks(5) {
            line += token[0] as usize;
            column = if token[0] == 0 { column + token[1] as usize } else { token[1] as usize };
            let written = text.lines().nth(line).expect("line");
            coloured.push(written[column..column + token[2] as usize].to_string());
        }
        for name in ["User", "greet", "name"] {
            assert!(coloured.iter().any(|c| c == name), "{new:?}: {name} is not coloured: {coloured:?}");
        }
        let found = server.at("textDocument/hover", M, &text, "  na", json!({}));
        assert!(found.to_string().contains("Who."), "{new:?}: {found}");
        // And the call keeps its meaning, with the name being given a value.
        if new.starts_with("greet(") {
            for before in ["console.write(gre", "console.write(greet(na"] {
                if text.contains(before) {
                    let found = server.at("textDocument/hover", M, &text, before, json!({}));
                    assert!(found.to_string().contains("Who."), "{new:?} at {before}: {found}");
                }
            }
        }
    }
}

#[test]
fn accepting_a_suggestion_imports_it() {
    let (_sandbox, mut server) = project("lsp-auto");
    let bare = "import console\n\nfunction main() uses console {\n  console.write(\"a\")\n}\n";
    for (typed, label, import) in [
        ("  ar", "area", "import source.shapes { area }\n"),
        ("  no", "now", "import time { now }\n"),
        ("  kept: Sha", "Shape", "import source.shapes { Shape }\n"),
        ("  at: Inst", "Instant", "import time { Instant }\n"),
    ] {
        let text = bare.replace("  console.write(\"a\")", typed);
        server.change(M, &text);
        let found = server.at("textDocument/completion", M, &text, typed, json!({}));
        let item = found.as_array().expect("items").iter().find(|i| i["label"] == label);
        let item = item.unwrap_or_else(|| panic!("{typed}: {found}"));
        assert_eq!(item["additionalTextEdits"][0]["newText"], import, "{typed}: {item}");
    }
}

const VIEWS: &str = r#"import console

type Style { padding: Integer = 0, color: Text = "black" }

type Node =
  | Label(content: Text, style: Style = Style())
  | Column(children: List<Node>, gap: Integer = 0)

function view(items: List<Text>, active: Boolean): Node {
  return Column(gap: 8) {
    for item in items {
      Label(content: item)
    }
    if active and not items.contains("x") {
      Label(content: if active { "on" } else { "off" })
    }
  }
}

function main() uses console {
  console.write(view(["a"], active: true))
}
"#;

#[test]
fn understands_blocks_defaults_and_if_as_a_value() {
    let sandbox = Sandbox::new("lsp-views");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", VIEWS);
    let mut server = Server::start(&sandbox);
    let file = "source/main.ray";
    server.open(file, VIEWS);
    assert!(server.problems(file, |_| true).is_empty());

    let hover =
        |server: &mut Server, before: &str| server.at("textDocument/hover", file, VIEWS, before, json!({})).to_string();
    assert!(hover(&mut server, "content: ite").contains("item: Text"));
    assert!(hover(&mut server, "if act").contains("active: Boolean"));
    assert!(hover(&mut server, "return Colu").contains("Column"));
    assert!(hover(&mut server, "return Column(ga").contains("gap"));

    let defined = server.at("textDocument/definition", file, VIEWS, "for item in ite", json!({}));
    assert!(defined.to_string().contains("main.ray"), "{defined}");
    let renamed = server.at("textDocument/rename", file, VIEWS, "for ite", json!({ "newName": "name" }));
    assert_eq!(renamed.to_string().matches("\"name\"").count(), 2, "{renamed}");

    // Names inside a block, a condition and an `if` used as a value.
    for (before, typed, wanted) in [
        ("      Label(content: item)\n", "      Label(content: it)\n", "item"),
        ("    if active and not ite", "    if active and not ite", "items"),
        ("Label(content: if act", "Label(content: if act", "active"),
    ] {
        let text = VIEWS.replacen(before, typed, 1);
        server.change(file, &text);
        let cursor = if typed.ends_with('\n') { "content: it" } else { typed };
        let found = labels(&server.at("textDocument/completion", file, &text, cursor, json!({})));
        assert!(found.iter().any(|l| l == wanted), "{wanted} after {cursor}: {found:?}");
    }
    let text = VIEWS.replacen("  console.write(view", "  console.write(Style().padding)\n  console.write(view", 1);
    server.change(file, &text);
    let found = labels(&server.at("textDocument/completion", file, &text, "Style().", json!({})));
    assert!(found.iter().any(|l| l == "with") && found.iter().any(|l| l == "color"), "{found:?}");
    let text =
        VIEWS.replacen("  console.write(view", "  console.write(Style().with(padding: 1))\n  console.write(view", 1);
    server.change(file, &text);
    let shown = server.at("textDocument/hover", file, &text, "Style().wi", json!({})).to_string();
    assert!(shown.contains("Style.with"), "{shown}");
    server.change(file, VIEWS);

    let document = json!({ "textDocument": { "uri": server.uri(file) } });
    let folds = server.request("textDocument/foldingRange", document.clone());
    assert!(folds.as_array().is_some_and(|f| f.iter().any(|r| r["startLine"] == 8)), "{folds}");
    let tokens = server.request("textDocument/semanticTokens/full", document.clone());
    assert!(tokens["data"].as_array().is_some_and(|d| !d.is_empty()), "{tokens}");
    let symbols = server.request("textDocument/documentSymbol", document.clone());
    assert!(symbols.to_string().contains("view"), "{symbols}");
    let at = json!({ "textDocument": { "uri": server.uri(file) }, "positions": [position(VIEWS, "content: ite")] });
    let selection = server.request("textDocument/selectionRange", at);
    assert!(selection[0]["parent"]["parent"].is_object(), "{selection}");
    let formatted = server.request(
        "textDocument/formatting",
        json!({
            "textDocument": { "uri": server.uri(file) }, "options": { "tabSize": 2, "insertSpaces": true }
        }),
    );
    assert!(formatted.as_array().is_none_or(Vec::is_empty), "{formatted}");
}

/// Each remedy offered, applied on its own, leaves a program that checks.
#[test]
fn offers_ways_out_of_optionals_and_numbers_as_text() {
    let head = "import console\n\nfunction greet(name: Text): Text {\n  return name\n}\n\nfunction main() uses console {\n  name = console.readLine()\n";
    for (line, titles) in [
        ("  console.write(greet(name))", &["Use `\"\"` when it is `none`", "Handle `none` with `match`"][..]),
        ("  console.write(name.toUpperCase())", &["Use `\"\"` when it is `none`", "Handle `none` with `match`"][..]),
        ("  count = 3\n  console.write(greet(count))\n  _ = name", &["Write it inside a text"][..]),
    ] {
        let text = format!("{head}{line}\n}}\n");
        let sandbox = Sandbox::new("lsp-remedies");
        sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
        sandbox.write("source/main.ray", &text);
        let mut server = Server::start(&sandbox);
        server.open(M, &text);
        server.problems(M, |d| !d.is_empty());
        let uri = server.uri(M);
        let whole = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 40, "character": 0 } });
        let actions = server.request(
            "textDocument/codeAction",
            json!({ "textDocument": { "uri": uri }, "range": whole, "context": { "diagnostics": [], "only": ["quickfix"] } }),
        );
        let actions = actions.as_array().expect("actions");
        for title in titles {
            let found = actions.iter().find(|a| a["title"] == *title).unwrap_or_else(|| panic!("{line}: {actions:?}"));
            let edit = &found["edit"]["changes"][&uri][0];
            let offset = |at: &Value| {
                let (row, column) = (at["line"].as_u64().expect("line"), at["character"].as_u64().expect("column"));
                text.split_inclusive('\n').take(row as usize).map(str::len).sum::<usize>() + column as usize
            };
            let mut fixed = text.clone();
            let range = offset(&edit["range"]["start"])..offset(&edit["range"]["end"]);
            fixed.replace_range(range, edit["newText"].as_str().expect("text"));
            sandbox.write("source/main.ray", &fixed);
            let checked = sandbox.rayline(".", &["check"]);
            assert!(checked.status.success(), "{title}:\n{fixed}\n{}", common::text(&checked));
            sandbox.write("source/main.ray", &text);
        }
    }
}

#[test]
fn a_task_sees_the_modules_of_its_project() {
    let sandbox = Sandbox::new("lsp-task");
    sandbox.write("rayline.toml", "[package]\nname = \"demo\"\n");
    sandbox.write("source/main.ray", "function main() {}\n");
    sandbox.write("source/words.ray", "public function word(): Text {\n  return \"hi\"\n}\n");
    let task =
        "import console\nimport source.words\n\nfunction main() uses console {\n  console.write(words.word() + 1)\n}\n";
    sandbox.write("tasks/seed.ray", task);
    let mut server = Server::start(&sandbox);
    server.open("tasks/seed.ray", task);
    // Only the mistake in it: the import is found.
    server.problems("tasks/seed.ray", |d| !d.is_empty() && d.iter().all(|d| d["code"] == "type"));
}
