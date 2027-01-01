//! Files by parts, live processes and the raw terminal, sanitized and with the
//! leak detector on.
#![cfg(target_os = "linux")]
mod common;

use common::{text, Sandbox};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn run(sandbox: &Sandbox, source: &str) -> Output {
    sandbox.write("t.ray", source);
    sandbox.rayline(".", &["run", "t.ray"])
}

#[track_caller]
fn expect(output: &Output, status: i32, stdout: &str) {
    assert_eq!(output.status.code(), Some(status), "{}", text(output));
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{}", text(output));
}

#[test]
fn files_by_parts() {
    let sandbox = Sandbox::new("system_files");
    sandbox.write("in.txt", "one\r\ntwo\n\nlast");
    let output = run(
        &sandbox,
        r#"import console
import files
import process

function lines() fails files.Error uses console, files {
  file = try files.open("in.txt")
  mutable line = try file.readLine()
  while line != none {
    console.write("[{line or ""}]")
    line = try file.readLine()
  }
  try file.seek(0)
  console.write((try file.readChunk(2)) or "none".toBytes())
  console.write((try file.readLine()) or "none")
  console.write(try file.position())
  console.write(try file.size())
  file.close()
  match file.readLine() {
    _: Text? => console.write("read")
    error: files.Error => console.write("{error.path}: {error.message}")
  }

  out = try files.create("out.txt")
  try out.writeLine("abc")
  try out.writeChunk("def".toBytes())
  out.close()
  more = try files.openAppend("out.txt")
  try more.writeLine("!")
  update = try files.openUpdate("out.txt")
  console.write((try update.readLine()) or "none")
  // Writing goes where reading got to, not where it read ahead to.
  try update.writeChunk("DEF".toBytes())
  console.write(try files.read("out.txt"))
  long = try files.open("out.txt")
  match long.readLine(limit: 2) {
    _: Text? => console.write("read")
    error: files.Error => console.write(error.message)
  }
}

function refused(path: Text) uses console, files {
  match files.open(path) {
    _: files.File => console.write("opened {path}")
    error: files.Error => console.write("{path}: {error.message}")
  }
}

function main() fails files.Error uses console, files, process {
  try lines()
  refused(".")
  _ = process.run("mkfifo", ["pipe"]) or error => return console.write(error.message)
  refused("pipe")
}
"#,
    );
    expect(
        &output,
        0,
        "[one]\n[two]\n[]\n[last]\nBytes(6f6e)\ne\n5\n14\nin.txt: the file is closed\nabc\nabc\nDEF!\n\nthe line is longer than `limit`\n.: not a file\npipe: not a file\n",
    );
}

#[test]
fn limited_files_and_processes_stay_limited() {
    let sandbox = Sandbox::new("system_limits");
    sandbox.write("data/a", "inside\n");
    sandbox.write("secret", "outside\n");
    std::os::unix::fs::symlink("../secret", sandbox.path.join("data/link")).expect("link");
    let source = |path: &str| {
        format!(
            "import console\nimport files\n\n\
             function show(path: Text) fails files.Error uses console, files(\"data\") {{\n  \
             file = try files.open(path)\n  console.write((try file.readLine()) or \"\")\n}}\n\n\
             function main() uses console, files(\"data\") {{\n  \
             show(\"{path}\") or error => console.write(error.message)\n}}\n"
        )
    };
    expect(&run(&sandbox, &source("data/a")), 0, "inside\n");
    let output = run(&sandbox, &source("data/link"));
    assert_eq!(output.status.code(), Some(102), "{}", text(&output));

    let output = run(
        &sandbox,
        "import process\n\nfunction main() fails process.Error uses process(\"cat\") {\n  \
         _ = try process.start(\"ls\")\n}\n",
    );
    assert!(!output.status.success() && text(&output).contains("permission"), "{}", text(&output));

    let output = run(
        &sandbox,
        "import process\n\nfunction start(name: Text) fails process.Error uses process(\"cat\") {\n  \
         _ = try process.start(name)\n}\n\n\
         function main() fails process.Error uses process {\n  try start(\"ls\")\n}\n",
    );
    assert_eq!(output.status.code(), Some(102), "{}", text(&output));

    let output = run(&sandbox, "import files\n\nfunction main() fails files.Error {\n  _ = try files.open(\"a\")\n}\n");
    assert!(!output.status.success() && text(&output).contains("permission"), "{}", text(&output));
}

#[test]
fn live_processes() {
    let sandbox = Sandbox::new("system_processes");
    let output = run(
        &sandbox,
        r#"import console
import files
import process

function talk() fails process.Error uses console, process, files {
  open = (files.list("/proc/self/fd") or _ => []).length

  child = try process.start("cat")
  try child.writeLine("ping")
  console.write((try child.readLine(timeout: 5000)) or "end")
  try child.writeLine("pong")
  console.write((try child.readLine(timeout: 5000)) or "end")
  match child.readLine(timeout: 20) {
    _: Text? => console.write("read")
    error: process.Error => console.write(error.message)
  }
  console.write((try child.wait(timeout: 0)) or -1)
  // More than the pipes hold, in both directions at once.
  big = "x".repeat(4000000)
  try child.writeLine(big)
  child.closeInput()
  console.write(((try child.readLine(timeout: 30000)) or "").length)
  console.write((try child.readLine(timeout: 5000)) or "end")
  console.write((try child.wait()) or -1)
  child.close()

  both = try process.start("sh", ["-c", "echo out; echo problem >&2; printf tail; exit 3"])
  console.write((try both.wait(timeout: 5000)) or -1)
  console.write((try both.readErrorLine()) or "end")
  console.write((try both.readLine()) or "end")
  console.write((try both.readLine()) or "end")
  console.write((try both.readChunk()) or "end".toBytes())
  both.close()

  sleeper = try process.start("sleep", ["100"])
  sleeper.kill()
  console.write((try sleeper.wait()) or -1)
  sleeper.close()

  // It is gone before all is written: an error, not the end of this program.
  deaf = try process.start("true")
  _ = try deaf.wait()
  match deaf.writeLine(big) {
    value: Unit => console.write("written")
    error: process.Error => console.write(error.message)
  }
  deaf.close()
  console.write((files.list("/proc/self/fd") or _ => []).length - open)

  match process.start("no-such-program") {
    _: process.Child => console.write("started")
    error: process.Error => console.write(error.message)
  }
}

// Nothing waits for it: it is killed and reaped when the function returns.
function forget(): Text fails process.Error uses process {
  child = try process.start("sh", ["-c", "echo $$; exec sleep 100"])
  return (try child.readLine(timeout: 5000)) or ""
}

function main() fails process.Error uses console, process, files {
  try talk()
  pid = try forget()
  console.write(files.exists("/proc/{pid}"))
}
"#,
    );
    expect(
        &output,
        0,
        "ping\npong\ntimed out\n-1\n4000000\nend\n0\n3\nproblem\nout\ntail\nBytes(656e64)\n137\n\
         the program closed its input\n0\nNo such file or directory\nfalse\n",
    );
}

fn gone(pid: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            // A zombie here is waiting for `init`, not for the program.
            Ok(stat) if !stat.contains(") Z ") => std::thread::sleep(Duration::from_millis(20)),
            _ => return true,
        }
    }
    false
}

fn build(sandbox: &Sandbox, source: &str) -> std::path::PathBuf {
    sandbox.write("t.ray", source);
    let built = sandbox.rayline(".", &["build", "t.ray", "-o", "t"]);
    assert!(built.status.success(), "{}", text(&built));
    sandbox.path.join("t")
}

fn signal(child: &Child, name: &str) {
    let sent = Command::new("kill").args([name, &child.id().to_string()]).status().expect("kill");
    assert!(sent.success());
}

#[test]
fn no_child_outlives_the_program() {
    let sandbox = Sandbox::new("system_orphans");
    for (ending, status) in [
        ("process.exit(0)", Some(0)),
        ("x = [1]\n  console.write(x[3])", Some(101)),
        ("console.write((try child.readLine()) or \"\")", None), // killed by a signal
    ] {
        let binary = build(
            &sandbox,
            &format!(
                "import console\nimport process\n\n\
                 function main() fails process.Error uses console, process {{\n  \
                 child = try process.start(\"sh\", [\"-c\", \"echo $$; exec sleep 100\"])\n  \
                 console.write((try child.readLine(timeout: 5000)) or \"\")\n  {ending}\n}}\n"
            ),
        );
        let mut program =
            Command::new(binary).env("RAY_LEAKCHECK", "1").stdout(Stdio::piped()).spawn().expect("run the program");
        let started = Instant::now();
        let mut out = program.stdout.take().expect("stdout");
        let mut pid = Vec::new();
        let mut byte = [0];
        while out.read(&mut byte).expect("pid") == 1 && byte[0] != b'\n' {
            pid.push(byte[0]);
        }
        // Otherwise the output only arrived because the child ended on its own.
        assert!(started.elapsed() < Duration::from_secs(60), "{ending}: output stayed buffered");
        if status.is_none() {
            signal(&program, "-TERM");
        }
        assert_eq!(program.wait().expect("wait").code(), status, "{ending}");
        assert!(gone(std::str::from_utf8(&pid).expect("pid")), "{ending}: the child is still running");
    }
}

extern "C" {
    fn posix_openpt(flags: i32) -> i32;
    fn grantpt(fd: i32) -> i32;
    fn unlockpt(fd: i32) -> i32;
    fn ptsname_r(fd: i32, name: *mut u8, length: usize) -> i32;
}

/// The two ends of a new pseudo terminal.
fn pseudo_terminal() -> (File, File) {
    // O_RDWR | O_NOCTTY
    // SAFETY: the calls take a descriptor this function owns and a buffer of the length given.
    let (keyboard, path) = unsafe {
        let fd = posix_openpt(0o2 | 0o400);
        assert!(fd >= 0 && grantpt(fd) == 0 && unlockpt(fd) == 0, "no pseudo terminal");
        let keyboard = OwnedFd::from_raw_fd(fd);
        let mut name = [0u8; 64];
        assert_eq!(ptsname_r(keyboard.as_raw_fd(), name.as_mut_ptr(), name.len()), 0);
        let length = name.iter().position(|b| *b == 0).expect("name");
        (File::from(keyboard), String::from_utf8(name[..length].to_vec()).expect("name"))
    };
    let screen = OpenOptions::new().read(true).write(true).open(path).expect("open the terminal");
    (keyboard, screen)
}

fn stty(screen: &File, argument: &[&str]) -> String {
    let output = Command::new("stty").args(argument).stdin(screen.try_clone().expect("clone")).output().expect("stty");
    assert!(output.status.success(), "{}", text(&output));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn until(reader: &mut impl Read, marker: &str, seen: &mut String) {
    let mut byte = [0];
    while !seen.ends_with(marker) {
        assert_eq!(reader.read(&mut byte).expect("output"), 1, "ended before {marker:?}: {seen}");
        seen.push(byte[0] as char);
    }
}

#[test]
fn raw_terminal_reads_keys_and_is_always_restored() {
    let sandbox = Sandbox::new("system_terminal");
    let read_keys =
        "match try raw.readKey(timeout: 10000) {\n      key: terminal.Key => {\n        console.write(key)\n        \
                     done = key == terminal.Character(\"q\")\n      }\n      none => { done = true }\n    }";
    for (ending, keys, signal_name, status) in [
        ("raw.close()", true, None, Some(0)),
        ("done = true", true, None, Some(0)),
        ("process.exit(4)", true, None, Some(4)),
        ("x = [1]\n  console.write(x[3])", true, None, Some(101)),
        ("done = true", false, Some("-TERM"), None),
        ("done = true", false, Some("-INT"), None),
        ("done = true", false, Some("-HUP"), None),
    ] {
        let (import, uses) = match ending.starts_with("process.") {
            true => ("import process\n", ", process"),
            false => ("", ""),
        };
        let binary = build(
            &sandbox,
            &format!(
                "import console\n{import}import terminal\n\n\
                 function main() fails terminal.Error uses console{uses} {{\n  \
                 raw = try terminal.raw()\n  size = try terminal.size()\n  \
                 console.write(\"{{size.columns}}x{{size.rows}} ready\")\n  \
                 mutable done = false\n  while not done {{\n    {read_keys}\n  }}\n  {ending}\n}}\n"
            ),
        );
        let (mut keyboard, screen) = pseudo_terminal();
        stty(&screen, &["cols", "80", "rows", "24"]);
        let before = stty(&screen, &["-g"]);
        let mut program = Command::new(binary)
            .env("RAY_LEAKCHECK", "1")
            .stdin(screen.try_clone().expect("clone"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("run the program");
        let mut out = program.stdout.take().expect("stdout");
        let mut seen = String::new();
        until(&mut out, "ready\n", &mut seen);
        assert_eq!(seen, "80x24 ready\n");
        assert_ne!(stty(&screen, &["-g"]), before, "not raw");
        if keys {
            // One at a time, without a newline and without echo.
            for (bytes, shown) in [
                (&b"a"[..], "Character(text: \"a\")"),
                ("é".as_bytes(), "Character"),
                (b"\x1b[A", "Up"),
                (b"\x1b[3~", "Delete"),
                (b"\x18", "Control(letter: \"x\")"),
                (b"\r", "Enter"),
                (b"\x7f", "Backspace"),
                (b"\x1b", "Escape"),
                (b"q", "Character(text: \"q\")"),
            ] {
                keyboard.write_all(bytes).expect("type");
                seen.clear();
                until(&mut out, "\n", &mut seen);
                assert!(seen.starts_with(shown), "{bytes:?}: {seen}");
            }
        }
        if let Some(name) = signal_name {
            signal(&program, name);
        }
        assert_eq!(program.wait().expect("wait").code(), status, "{ending}");
        assert_eq!(stty(&screen, &["-g"]), before, "{ending} {signal_name:?}: not restored");
    }

    let output = run(
        &sandbox,
        "import console\nimport terminal\n\nfunction main() uses console {\n  match terminal.raw() {\n    \
         _: terminal.RawMode => console.write(\"raw\")\n    error: terminal.Error => console.write(error.message)\n  }\n}\n",
    );
    expect(&output, 0, "standard input is not a terminal\n");
}

#[test]
fn a_line_too_long_keeps_its_end() {
    let sandbox = Sandbox::new("system_long_line");
    let output = run(
        &sandbox,
        r#"import console
import process

function main() fails process.Error uses console, process {
  child = try process.start("printf", ["abcdefgh\nxx\n"])
  _ = try child.wait(timeout: 5000)
  match child.readLine(limit: 5, timeout: 5000) {
    _: Text? => console.write("read")
    error: process.Error => console.write(error.message)
  }
  console.write((try child.readLine(timeout: 5000)) or "end")
  console.write((try child.readLine(timeout: 5000)) or "end")
}
"#,
    );
    expect(&output, 0, "the line is longer than `limit`\nabcdefgh\nxx\n");
}
