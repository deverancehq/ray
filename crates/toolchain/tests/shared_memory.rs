//! Descriptors from a peer that does not play fair.
#![cfg(target_os = "linux")]
mod common;

use common::{text, Sandbox};
use std::process::Command;

const SERVER: &str = r#"import console
import memory
import network

function serve() fails network.Error uses console, listen, network("unix:peer.sock") {
  listener = try network.listenUnix("peer.sock")
  console.write("ready")
  connection = try listener.accept()
  message = try connection.receiveWithDescriptors(16)
  mutable accepted: List<memory.SharedMemory> = []
  for descriptor in message.descriptors {
    match memory.map(descriptor) {
      region: memory.SharedMemory => {
        console.write("mapped {region.size()} {region.writable()}")
        accepted.push(region)
      }
      error: memory.Error => console.write(error.message)
    }
  }
  try connection.send("shrink".toBytes())
  console.write((try connection.receive(16)).toText())
  // The last byte is still there: no SIGBUS.
  for region in accepted {
    console.write(region.read(region.size() - 1, region.size()).toHex())
  }
  connection.close()
  listener.close()
}

function main() uses console, listen, network("unix:peer.sock") {
  match serve() {
    _ => {}
    error: network.Error => console.write(error.message)
  }
}
"#;

#[test]
fn what_a_peer_could_shrink_or_should_not_reach_is_refused() {
    let sandbox = Sandbox::new("hostile-peer");
    let peer = sandbox.path.join("peer");
    let built = Command::new("clang")
        .args(["-D_GNU_SOURCE", "-o"])
        .arg(&peer)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hostile_peer.c"))
        .status()
        .expect("clang");
    assert!(built.success());
    sandbox.write("t.ray", SERVER);

    let directory = sandbox.path.clone();
    let client = std::thread::spawn(move || {
        // The server is compiled first, which takes a while.
        for _ in 0..3000 {
            if directory.join("peer.sock").exists() {
                let status = Command::new(&peer).current_dir(&directory).status().expect("peer");
                return status.success();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        false
    });
    let output = sandbox.rayline(".", &["run", "t.ray"]);
    let refused = "not shared memory: only a `memfd` can be mapped";
    let unsealable = "the other side could shrink it: its size is not sealed and cannot be";
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        // A file in a `tmpfs` has seals that cannot change, one elsewhere none.
        format!(
            "ready\n{unsealable}\n{}\n{refused}\nmapped 8192 false\nmapped 8192 false\nmapped 8192 true\nkept\n00\n00\n00\n",
            if String::from_utf8_lossy(&output.stdout).contains(&format!("{unsealable}\n{unsealable}")) {
                unsealable
            } else {
                refused
            }
        ),
        "{}",
        text(&output)
    );
    assert!(output.status.success(), "{}", text(&output));
    assert!(client.join().expect("client"), "the peer failed");
}
