//! HTTP bodies in parts, and PostgreSQL pools and certificates. Everything
//! runs against local servers; the PostgreSQL ones here speak just enough of
//! the protocol, so that no installation is needed.
mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{text, Sandbox};

fn run(sandbox: &Sandbox, args: &[&str]) -> String {
    let output = sandbox.rayline(".", args);
    assert!(output.status.success() && !text(&output).contains("AddressSanitizer"), "{}", text(&output));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").expect("port").local_addr().expect("address").port()
}

/// Kills the process even when an assertion fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn connect(port: u16) -> TcpStream {
    let started = Instant::now();
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => return stream,
            Err(error) => assert!(started.elapsed() < Duration::from_secs(120), "no server: {error}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn bodies_travel_in_parts_both_ways() {
    let sandbox = Sandbox::new("parts");
    let port = free_port();
    sandbox.write(
        "s.ray",
        &format!(
            r#"import console
import http
import channels {{ Channel, channel }}

function handle(request: http.Request): http.Reply {{
  if request.path == "/events" {{
    return http.events(writer => {{
      for i in range(0, 3) {{
        http.writeEvent(writer, data: "line {{i}}\nsecond", event: "tick", id: "{{i}}") or _error => return
      }}
    }})
  }}
  if request.path == "/upload" {{
    mutable total = 0
    mutable parts = 0
    while true {{
      part = request.receivePart(limit: 100000) or error => return http.reply(
        status: 413,
        body: error.message,
      )
      match part {{
        data: Bytes => {{
          total = total + data.length()
          parts = parts + 1
        }}
        none => break
      }}
    }}
    return http.reply(status: 200, body: "{{total}}")
  }}
  return http.reply(status: 404, body: "no")
}}

function client(ready: Channel<Boolean>) fails http.Error uses console, network, listen {{
  _ = ready.receive()
  stream = try http.open(method: "GET", url: "http://127.0.0.1:{port}/events")
  head = try stream.response()
  console.write("{{head.status}}")
  while true {{
    match try stream.receiveEvent() {{
      event: http.Event => console.write(event)
      none => break
    }}
  }}
  upload = try http.open(method: "POST", url: "http://127.0.0.1:{port}/upload")
  part = "x".repeat(1_000_000).toBytes()
  for _i in range(0, 20) {{
    try upload.send(part)
  }}
  console.write("{{(try upload.response()).status}}")
  while true {{
    data = (try upload.receive()) or break
    console.write(data.toText())
  }}
  big = try http.request(method: "POST", url: "http://127.0.0.1:{port}/upload", body: "y".repeat(12_000_000))
  console.write("{{big.status}} {{big.body}}")
  small = http.request(method: "GET", url: "http://127.0.0.1:{port}/events", body: "", limit: 10) or error => {{
    console.write(error.message)
    return
  }}
  console.write(small.status)
}}

function server(ready: Channel<Boolean>) fails http.Error uses listen {{
  try http.serve(
    address: "127.0.0.1",
    port: {port},
    handler: handle,
    ready: () => ready.send(true),
    limit: 30_000_000,
    streaming: true,
  )
}}

function attempt(ready: Channel<Boolean>) fails http.Error uses console, network, listen {{
  try client(ready)
  fail http.Error(status: 0, message: "done")
}}

function run() fails http.Error uses console, network, listen {{
  ready: Channel<Boolean> = channel(1)
  parallel {{
    try server(ready)
    try attempt(ready)
  }}
}}

function main() uses console, network, listen {{
  run() or error => console.write(error.message)
}}
"#
        ),
    );
    let events: String =
        (0..3).map(|i| format!("http.Event(event: \"tick\", data: \"line {i}\\nsecond\", id: \"{i}\")\n")).collect();
    let expected = format!("200\n{events}200\n20000000\n200 12000000\nthe response is larger than the limit\ndone\n");
    assert_eq!(run(&sandbox, &["run", "s.ray"]), expected);
}

#[test]
fn a_faked_request_in_parts_answers_without_a_connection() {
    let sandbox = Sandbox::new("faked_parts");
    sandbox.write(
        "f.ray",
        r#"import http

function read(url: Text): Text fails http.Error uses network {
  stream = try http.open(method: "POST", url: url)
  try stream.send("ignored".toBytes())
  first = (try stream.receiveEvent()) or return "nothing"
  return first.data
}

test "events" with http.fake([http.fakeReply(url: "*", body: "data: a\r\ndata:b\r\n\r\ndata: cut")]) {
  match read("http://example.invalid/") {
    value: Text => expect value == "a\nb"
    error: http.Error => expect error.message == ""
  }
}
"#,
    );
    run(&sandbox, &["test", "f.ray"]);
}

#[test]
fn chunked_requests_are_read_strictly_and_within_the_limit() {
    let sandbox = Sandbox::new("chunked");
    let port = free_port();
    sandbox.write(
        "s.ray",
        &format!(
            r#"import http

function handle(request: http.Request): http.Reply {{
  if request.path == "/cut" {{
    return http.stream(status: 200, headers: {{}}, write: writer => {{
      http.write(writer, "first".toBytes()) or _error => return
      nothing: List<Integer> = []
      http.write(writer, "{{nothing[0]}}".toBytes()) or _error => return
    }})
  }}
  return http.reply(status: 200, body: "got {{request.body}}")
}}

function main() uses listen {{
  http.serve(address: "127.0.0.1", port: {port}, handler: handle, limit: 10) or _error => return
}}
"#
        ),
    );
    run(&sandbox, &["build", "s.ray", "-o", "server"]);
    let _server = Running(Command::new(sandbox.path.join("server")).spawn().expect("server"));
    let send = |headers: &str, body: &str| {
        let mut stream = connect(port);
        stream.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
        let request = format!("POST / HTTP/1.1\r\nConnection: close\r\n{headers}\r\n{body}");
        stream.write_all(request.as_bytes()).expect("send");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("receive");
        response
    };
    // A panic while writing leaves the reply visibly unfinished.
    let mut stream = connect(port);
    stream.write_all(b"GET /cut HTTP/1.1\r\n\r\n").expect("send");
    let mut cut = String::new();
    stream.read_to_string(&mut cut).expect("receive");
    assert!(cut.ends_with("\r\n\r\n5\r\nfirst\r\n"), "{cut:?}");
    // The line end after a chunk may arrive in two reads.
    let mut stream = connect(port);
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let head = "POST / HTTP/1.1\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n";
    stream.write_all(format!("{head}3\r\nabc\r").as_bytes()).expect("send");
    std::thread::sleep(Duration::from_millis(300));
    stream.write_all(b"\n0\r\n\r\n").expect("send");
    let mut split = String::new();
    stream.read_to_string(&mut split).expect("receive");
    assert!(split.starts_with("HTTP/1.1 200") && split.ends_with("got abc"), "{split}");
    let chunked = "Transfer-Encoding: chunked\r\n";
    let good = send(chunked, "3\r\nabc\r\n2\r\nde\r\n0\r\nX: y\r\n\r\n");
    assert!(good.starts_with("HTTP/1.1 200") && good.ends_with("got abcde"), "{good}");
    let asked = send("Expect: 100-continue\r\nContent-Length: 2\r\n", "ok");
    assert!(asked.starts_with("HTTP/1.1 100 Continue") && asked.ends_with("got ok"), "{asked}");
    for (headers, body, status) in [
        (chunked, "b\r\n", "413"),
        (chunked, "6\r\nabcdef\r\n5\r\n", "413"),
        (chunked, "ffffffffffffffffffff\r\n", "413"),
        (chunked, "3;x=y\r\nabc\r\n0\r\n\r\n", "400"),
        (chunked, "3\r\nabcd\r\n0\r\n\r\n", "400"),
        (chunked, "-1\r\n", "400"),
        ("Content-Length: 11\r\n", "", "413"),
        ("Content-Length: 3\r\nTransfer-Encoding: chunked\r\n", "0\r\n\r\n", "400"),
        ("Transfer-Encoding: gzip, chunked\r\n", "", "501"),
        ("X: a\nTransfer-Encoding: chunked\r\n", "", "400"),
    ] {
        let response = send(headers, body);
        assert!(response.starts_with(&format!("HTTP/1.1 {status}")), "{headers:?} {body:?}: {response}");
    }
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend((body.len() as u32 + 4).to_be_bytes());
    out.extend(body);
    out
}

fn read_exactly(from: &mut impl Read, n: usize) -> Option<Vec<u8>> {
    let mut data = vec![0; n];
    from.read_exact(&mut data).ok().map(|_| data)
}

fn length(from: &mut impl Read) -> Option<usize> {
    let bytes = read_exactly(from, 4)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize - 4)
}

/// A server that asks for no password and answers every query with `number`.
fn speak(mut from: impl Read, mut to: impl Write, number: usize) -> Option<()> {
    let startup = length(&mut from)?;
    read_exactly(&mut from, startup)?;
    let ready = |status: u8| message(b'Z', &[status]);
    let mut hello = message(b'R', &0u32.to_be_bytes());
    hello.extend(ready(b'I'));
    to.write_all(&hello).ok()?;
    to.flush().ok()?;
    let mut status = b'I';
    loop {
        let kind = read_exactly(&mut from, 1)?[0];
        let size = length(&mut from)?;
        let body = read_exactly(&mut from, size)?;
        let mut answer = Vec::new();
        match kind {
            b'Q' => answer.extend(message(b'C', b"DISCARD ALL\0")),
            b'P' if body.starts_with(b"\0begin\0") => status = b'T',
            b'S' => {
                let mut column = 1u16.to_be_bytes().to_vec();
                column.extend(b"n\0\0\0\0\0\0\0\0\0\0\x17\0\x04\xff\xff\xff\xff\0\0");
                let value = number.to_string();
                let mut row = 1u16.to_be_bytes().to_vec();
                row.extend((value.len() as u32).to_be_bytes());
                row.extend(value.as_bytes());
                answer.extend(message(b'T', &column));
                answer.extend(message(b'D', &row));
                answer.extend(message(b'C', b"SELECT 1\0"));
            }
            b'X' => return Some(()),
            _ => {}
        }
        if kind == b'Q' || kind == b'S' {
            answer.extend(ready(status));
            to.write_all(&answer).ok()?;
            to.flush().ok()?;
        }
    }
}

#[test]
fn a_pool_lends_resets_and_replaces_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("address").port();
    let opened = Arc::new(AtomicUsize::new(0));
    let counter = opened.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let number = counter.fetch_add(1, Ordering::SeqCst) + 1;
            std::thread::spawn(move || speak(stream.try_clone().expect("clone"), stream, number));
        }
    });
    let sandbox = Sandbox::new("pool");
    sandbox.write(
        "p.ray",
        &format!(
            r#"import console
import postgres {{ Connection, Error, Pool, pool }}

function number(connection: Connection): Integer fails Error {{
  rows: List<Integer> = try connection.query("select n")
  return rows[0]
}}

function once(connections: Pool): Integer fails Error {{
  connection = try connections.acquire()
  return try number(connection)
}}

function leave(connections: Pool) fails Error {{
  connection = try connections.acquire()
  _ = try connection.execute("begin")
}}

function two(connections: Pool) fails Error uses console {{
  first = try connections.acquire()
  second = try connections.acquire()
  match connections.acquire() {{
    _third: Connection => console.write("lent too many")
    error: Error => console.write(error.message)
  }}
  console.write("{{try number(first)}} {{try number(second)}}")
}}

function run() fails Error uses console, network("127.0.0.1") {{
  connections = try pool(
    host: "127.0.0.1",
    port: {port},
    database: "ray",
    user: "ray",
    password: "",
    secure: false,
    timeout: 300,
    size: 2,
  )
  for _i in range(0, 3) {{
    console.write(try once(connections))
  }}
  try two(connections)
  try two(connections)
  try leave(connections)
  try leave(connections)
  console.write(try once(connections))
}}

function main() uses console, network("127.0.0.1") {{
  run() or error => console.write(error.message)
}}
"#
        ),
    );
    let busy = "no connection of the pool became free in time\n";
    let output = run(&sandbox, &["run", "p.ray"]);
    // One connection serves the first three; the two left in a transaction
    // are closed, so the last one is new.
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines[..3], ["1", "1", "1"], "{output}");
    assert_eq!(output.matches(busy).count(), 2, "{output}");
    assert!(matches!(lines[6], "1 2" | "2 1"), "the same two are lent again: {output}");
    assert_eq!(lines[7], "3", "{output}");
    assert_eq!(opened.load(Ordering::SeqCst), 3, "{output}");
}

fn openssl(sandbox: &Sandbox, args: &[&str]) {
    let output = Command::new("openssl").args(args).current_dir(&sandbox.path).output().expect("openssl");
    assert!(output.status.success(), "{args:?}: {}", text(&output));
}

fn authority(sandbox: &Sandbox, name: &str) {
    let (key, certificate) = (format!("{name}.key"), format!("{name}.pem"));
    let subject = format!("/CN={name}");
    openssl(
        sandbox,
        &[
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            &subject,
            "-keyout",
            &key,
            "-out",
            &certificate,
        ],
    );
}

fn signed(sandbox: &Sandbox, name: &str, extension: &str) {
    let (key, request, certificate) = (format!("{name}.key"), format!("{name}.csr"), format!("{name}.pem"));
    let subject = format!("/CN={name}");
    openssl(sandbox, &["req", "-newkey", "rsa:2048", "-nodes", "-subj", &subject, "-keyout", &key, "-out", &request]);
    sandbox.write("extension", extension);
    openssl(
        sandbox,
        &[
            "x509",
            "-req",
            "-days",
            "2",
            "-in",
            &request,
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-extfile",
            "extension",
            "-out",
            &certificate,
        ],
    );
}

/// Answers `SSLRequest`, then lets `openssl s_server` do the TLS, requiring a
/// client certificate; what it decrypts is answered by `speak`.
fn tls_server(directory: std::path::PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let directory = directory.clone();
            std::thread::spawn(move || {
                read_exactly(&mut client, 8)?;
                client.write_all(b"S").ok()?;
                let inner = free_port();
                let accept = format!("127.0.0.1:{inner}");
                let mut tls = Running(
                    Command::new("openssl")
                        .args(["s_server", "-quiet", "-accept", &accept, "-cert", "server.pem", "-key", "server.key"])
                        .args(["-CAfile", "ca.pem", "-Verify", "1", "-verify_return_error"])
                        .current_dir(directory)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn()
                        .expect("openssl s_server"),
                );
                let server = connect(inner);
                let (mut from, mut to) = (client.try_clone().ok()?, server.try_clone().ok()?);
                std::thread::spawn(move || std::io::copy(&mut from, &mut to));
                let (mut from, mut to) = (server, client);
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(std::net::Shutdown::Both);
                });
                let (output, input) = (tls.0.stdout.take()?, tls.0.stdin.take()?);
                speak(output, input, 7)
            });
        }
    });
    port
}

#[test]
fn postgres_trusts_its_own_authority_and_shows_a_client_certificate() {
    let sandbox = Sandbox::new("certificates");
    authority(&sandbox, "ca");
    authority(&sandbox, "other");
    signed(&sandbox, "server", "subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n");
    signed(&sandbox, "client", "extendedKeyUsage=clientAuth\n");
    let port = tls_server(sandbox.path.clone());
    sandbox.write(
        "c.ray",
        &format!(
            r#"import console
import files
import postgres {{ Connection, Error, connect, pool }}

function attempt(host: Text, authority: Text, certificate: Text, key: Text, secure: Boolean)
  uses console, network
{{
  match connect(
    host: host,
    port: {port},
    database: "ray",
    user: "ray",
    password: "",
    secure: secure,
    timeout: 20000,
    certificateAuthority: authority,
    certificate: certificate,
    key: key,
  ) {{
    connection: Connection => show(connection)
    error: Error => console.write(error.message)
  }}
}}

function show(connection: Connection) uses console {{
  rows: List<Integer> = connection.query("select n") or error => {{
    console.write("refused")
    return
  }}
  console.write(rows[0])
}}

function pooled(authority: Text, certificate: Text, key: Text) fails Error uses console, network {{
  connections = try pool(
    host: "127.0.0.1",
    port: {port},
    database: "ray",
    user: "ray",
    password: "",
    secure: true,
    certificateAuthority: authority,
    certificate: certificate,
    key: key,
  )
  for _i in range(0, 2) {{
    show(try connections.acquire())
  }}
}}

function run() fails files.Error uses console, files, network {{
  ca = try files.read("ca.pem")
  other = try files.read("other.pem")
  certificate = try files.read("client.pem")
  key = try files.read("client.key")
  otherKey = try files.read("other.key")
  attempt(host: "127.0.0.1", authority: ca, certificate: certificate, key: key, secure: true)
  pooled(authority: ca, certificate: certificate, key: key) or error => console.write(error.message)
  attempt(host: "127.0.0.1", authority: "", certificate: certificate, key: key, secure: true)
  attempt(host: "127.0.0.1", authority: other, certificate: certificate, key: key, secure: true)
  attempt(host: "localhost", authority: ca, certificate: certificate, key: key, secure: true)
  attempt(host: "127.0.0.1", authority: ca, certificate: "", key: "", secure: true)
  attempt(host: "127.0.0.1", authority: ca, certificate: certificate, key: "", secure: true)
  attempt(host: "127.0.0.1", authority: ca, certificate: certificate, key: otherKey, secure: true)
  attempt(host: "127.0.0.1", authority: "not PEM", certificate: "", key: "", secure: true)
  attempt(host: "127.0.0.1", authority: ca, certificate: "", key: "", secure: false)
}}

function main() uses console, files, network {{
  run() or error => console.write(error.message)
}}
"#
        ),
    );
    let output = run(&sandbox, &["run", "c.ray"]);
    let lines: Vec<&str> = output.lines().collect();
    let handshake = "the TLS handshake failed: check the certificate and the host name";
    assert_eq!(lines[..6], ["7", "7", "7", handshake, handshake, handshake], "{output}");
    // TLS 1.3 tells a client it wanted a certificate only after the handshake.
    assert!(lines[6] == "the server closed the connection" || lines[6] == handshake, "{output}");
    assert_eq!(
        lines[7..],
        [
            "a client certificate and its key go together",
            "could not read the client certificate, or the key is not its own",
            "could not read the certificate authority",
            "certificates need `secure: true`",
        ],
        "{output}"
    );
}

#[test]
fn a_real_postgres_serves_a_pool() {
    let Ok(port) = std::env::var("RAYLINE_TEST_POSTGRES") else {
        eprintln!("skipped: set RAYLINE_TEST_POSTGRES to the port of a server with user, password and database `ray`");
        return;
    };
    let sandbox = Sandbox::new("real_pool");
    sandbox.write(
        "p.ray",
        &format!(
            r#"import console
import postgres {{ Error, Pool, pool }}

function leave(connections: Pool) fails Error {{
  connection = try connections.acquire()
  _ = try connection.execute("create temporary table left_behind (n int)")
}}

function run() fails Error uses console, network("127.0.0.1") {{
  connections = try pool(
    host: "127.0.0.1",
    port: {port},
    database: "ray",
    user: "ray",
    password: "ray",
    secure: false,
    size: 1,
  )
  try leave(connections)
  try leave(connections)
  console.write("reset")
}}

function main() uses console, network("127.0.0.1") {{
  run() or error => console.write(error.message)
}}
"#
        ),
    );
    assert_eq!(run(&sandbox, &["run", "p.ray"]), "reset\n");
}

#[test]
fn a_streamed_reply_asks_for_the_body_before_its_head() {
    let sandbox = Sandbox::new("stream_continue");
    let port = free_port();
    sandbox.write(
        "s.ray",
        &format!(
            r#"import http

function handle(request: http.Request): http.Reply {{
  return http.stream(status: 200, headers: {{}}, write: writer => {{
    part = http.receivePart(request) or _error => return
    http.write(writer, part or "none".toBytes()) or _error => return
  }})
}}

function main() uses listen {{
  http.serve(address: "127.0.0.1", port: {port}, handler: handle, streaming: true) or _error => return
}}
"#
        ),
    );
    run(&sandbox, &["build", "s.ray", "-o", "server"]);
    let _server = Running(Command::new(sandbox.path.join("server")).spawn().expect("server"));
    let mut stream = connect(port);
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let head = "POST / HTTP/1.1\r\nConnection: close\r\nExpect: 100-continue\r\nContent-Length: 3\r\n\r\n";
    stream.write_all(head.as_bytes()).expect("send");
    let proceed = b"HTTP/1.1 100 Continue\r\n\r\n";
    let mut first = [0; 25];
    stream.read_exact(&mut first).expect("go on");
    assert_eq!(&first, proceed);
    stream.write_all(b"abc").expect("body");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("receive");
    assert!(reply.starts_with("HTTP/1.1 200") && reply.ends_with("\r\n\r\n3\r\nabc\r\n0\r\n\r\n"), "{reply:?}");
}

#[test]
fn a_streamed_reply_carries_its_writer() {
    let sandbox = Sandbox::new("stream_carried");
    let port = free_port();
    sandbox.write(
        "s.ray",
        &format!(
            r#"import http

function streamed(text: Text): http.Reply {{
  return http.stream(status: 200, headers: {{}}, write: writer => {{
    http.write(writer, text.toBytes()) or _error => return
  }})
}}

function handle(request: http.Request): http.Reply {{
  parallel {{
    one = streamed("one {{request.path}}")
    _two = streamed("two {{request.path}}")
  }}
  return one
}}

test "a handler called outside a server releases the writer" {{
  reply = handle(http.Request(method: "GET", path: "/", query: "", headers: {{}}, body: ""))
  expect reply.status == 200
  expect reply.body == ""
}}

function main() uses listen {{
  http.serve(address: "127.0.0.1", port: {port}, handler: handle) or _error => return
}}
"#
        ),
    );
    run(&sandbox, &["test", "s.ray"]);
    run(&sandbox, &["build", "s.ray", "-o", "server"]);
    let _server = Running(Command::new(sandbox.path.join("server")).spawn().expect("server"));
    let mut stream = connect(port);
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    stream.write_all(b"GET /x HTTP/1.1\r\nConnection: close\r\n\r\n").expect("send");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("receive");
    assert!(reply.ends_with("\r\n\r\n6\r\none /x\r\n0\r\n\r\n"), "{reply:?}");
}
