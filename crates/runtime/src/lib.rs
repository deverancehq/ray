//! The C runtime, compiled with the same clang that builds Ray programs.

mod toolchain;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
pub use toolchain::{clang, linker};

const HEADERS: &[(&str, &str)] = &[
    ("ray.h", include_str!("../c/ray.h")),
    ("http.h", include_str!("../c/http.h")),
    ("database.h", include_str!("../c/database.h")),
];
const SOURCES: &[(&str, &str)] = &[
    ("diagnose.c", include_str!("../c/diagnose.c")),
    ("decimal.c", include_str!("../c/decimal.c")),
    ("sample.c", include_str!("../c/sample.c")),
    ("substitute.c", include_str!("../c/substitute.c")),
    ("memory.c", include_str!("../c/memory.c")),
    ("buffer.c", include_str!("../c/buffer.c")),
    ("value.c", include_str!("../c/value.c")),
    ("text.c", include_str!("../c/text.c")),
    ("list.c", include_str!("../c/list.c")),
    ("map.c", include_str!("../c/map.c")),
    ("report.c", include_str!("../c/report.c")),
    ("task.c", include_str!("../c/task.c")),
    ("channel.c", include_str!("../c/channel.c")),
    ("state.c", include_str!("../c/state.c")),
    ("database.c", include_str!("../c/database.c")),
    ("sqlite.c", include_str!("../c/sqlite.c")),
    ("postgres.c", include_str!("../c/postgres.c")),
    ("system.c", include_str!("../c/system.c")),
    ("ffi.c", include_str!("../c/ffi.c")),
    ("stream.c", include_str!("../c/stream.c")),
    ("regex.c", include_str!("../c/regex.c")),
    ("websocket.c", include_str!("../c/websocket.c")),
    ("compression.c", include_str!("../c/compression.c")),
    ("math.c", include_str!("../c/math.c")),
    ("bytes.c", include_str!("../c/bytes.c")),
    ("network.c", include_str!("../c/network.c")),
    ("shared.c", include_str!("../c/shared.c")),
    ("zone.c", include_str!("../c/zone.c")),
    ("crypto.c", include_str!("../c/crypto.c")),
    ("http.c", include_str!("../c/http.c")),
    ("headers.c", include_str!("../c/headers.c")),
    ("server.c", include_str!("../c/server.c")),
    ("json_encode.c", include_str!("../c/json_encode.c")),
    ("json_decode.c", include_str!("../c/json_decode.c")),
];

/// Linker arguments the runtime needs.
pub const LIBRARIES: &[&str] = &["-lpthread", "-ldl", "-lm"];

/// The identity of the clang that builds the runtime and programs.
pub fn clang_identity() -> Result<String, String> {
    static IDENTITY: OnceLock<Result<String, String>> = OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            let output = clang()
                .arg("--version")
                .output()
                .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
            toolchain::verify(&output)?;
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            Ok(text)
        })
        .clone()
}

/// A full content key for the runtime objects and anything linked with them.
pub fn fingerprint(flags: &[&str]) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(std::env::consts::OS.as_bytes());
    hash.update(std::env::consts::ARCH.as_bytes());
    hash.update(clang_identity()?);
    for (name, source) in HEADERS.iter().chain(SOURCES) {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update((source.len() as u64).to_le_bytes());
        hash.update(source.as_bytes());
    }
    for flag in flags {
        hash.update((flag.len() as u64).to_le_bytes());
        hash.update(flag.as_bytes());
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    let io = |e: std::io::Error| format!("could not write {}: {e}", path.display());
    if std::fs::read(path).ok().as_deref() == Some(content.as_bytes()) {
        return Ok(());
    }
    let partial = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&partial, content).map_err(io)?;
    std::fs::rename(&partial, path).map_err(io)
}

/// Jobs for compiling runtime objects: `RAYLINE_JOBS`, or available cores.
pub fn jobs(count: usize) -> usize {
    let configured = std::env::var("RAYLINE_JOBS").ok().and_then(|v| v.parse::<usize>().ok());
    let default = std::thread::available_parallelism().map_or(1, |n| n.get());
    configured.unwrap_or(default).max(1).min(count.max(1)).min(32)
}

/// Returns the runtime objects, compiling them once per source, clang, and flag set.
pub fn objects(cache: &Path, flags: &[&str]) -> Result<Vec<PathBuf>, String> {
    let key = fingerprint(flags)?;
    let directory = cache.join("runtime").join(key);
    let objects: Vec<PathBuf> = SOURCES.iter().map(|(n, _)| directory.join(n).with_extension("o")).collect();
    if objects.iter().all(|o| std::fs::metadata(o).is_ok_and(|m| m.is_file() && m.len() > 0)) {
        return Ok(objects);
    }
    let io = |e: std::io::Error| format!("could not prepare the runtime in {}: {e}", directory.display());
    std::fs::create_dir_all(&directory).map_err(io)?;
    for (name, header) in HEADERS {
        write_atomic(&directory.join(name), header)?;
    }
    for (name, source) in SOURCES {
        write_atomic(&directory.join(name), source)?;
    }
    let next = AtomicUsize::new(0);
    let failure = Mutex::new(None::<String>);
    let workers = jobs(SOURCES.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                if failure.lock().is_ok_and(|f| f.is_some()) {
                    break;
                }
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= SOURCES.len() {
                    break;
                }
                let (name, _) = SOURCES[index];
                let path = directory.join(name);
                let object = &objects[index];
                let partial = object.with_extension(format!("o.{}.{}", std::process::id(), index));
                let output = clang()
                    .args(["-std=gnu17", "-D_GNU_SOURCE", "-Wall", "-c"])
                    .args(flags)
                    .arg(&path)
                    .arg("-o")
                    .arg(&partial)
                    .output();
                let result = match output {
                    Ok(out) if out.status.success() => std::fs::rename(&partial, object)
                        .map_err(|e| format!("could not finish {}: {e}", object.display())),
                    Ok(out) => {
                        Err(format!("clang failed on the runtime ({name}):\n{}", String::from_utf8_lossy(&out.stderr)))
                    }
                    Err(e) => Err(format!("could not run clang (is it installed?): {e}")),
                };
                if let Err(message) = result {
                    if let Ok(mut slot) = failure.lock() {
                        if slot.is_none() {
                            *slot = Some(message);
                        }
                    }
                }
            });
        }
    });
    if let Some(message) = failure.into_inner().ok().flatten() {
        return Err(message);
    }
    Ok(objects)
}
