//! The C runtime, compiled with the same clang that builds Ray programs.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;

const HEADERS: &[(&str, &str)] = &[
    ("ray.h", include_str!("../c/ray.h")),
    ("http.h", include_str!("../c/http.h")),
    ("database.h", include_str!("../c/database.h")),
];
const SOURCES: &[(&str, &str)] = &[
    ("memory.c", include_str!("../c/memory.c")),
    ("buffer.c", include_str!("../c/buffer.c")),
    ("value.c", include_str!("../c/value.c")),
    ("text.c", include_str!("../c/text.c")),
    ("list.c", include_str!("../c/list.c")),
    ("map.c", include_str!("../c/map.c")),
    ("report.c", include_str!("../c/report.c")),
    ("task.c", include_str!("../c/task.c")),
    ("channel.c", include_str!("../c/channel.c")),
    ("database.c", include_str!("../c/database.c")),
    ("sqlite.c", include_str!("../c/sqlite.c")),
    ("postgres.c", include_str!("../c/postgres.c")),
    ("system.c", include_str!("../c/system.c")),
    ("regex.c", include_str!("../c/regex.c")),
    ("websocket.c", include_str!("../c/websocket.c")),
    ("math.c", include_str!("../c/math.c")),
    ("bytes.c", include_str!("../c/bytes.c")),
    ("net.c", include_str!("../c/net.c")),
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

/// Returns the runtime objects, compiling them once per source and flag set.
pub fn objects(cache: &Path, flags: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut hash = Sha256::new();
    for (name, source) in HEADERS.iter().chain(SOURCES) {
        hash.update(name);
        hash.update(source);
    }
    hash.update(flags.join(" "));
    let key: String = hash.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    let directory = cache.join("runtime").join(key);
    let objects: Vec<PathBuf> = SOURCES.iter().map(|(n, _)| directory.join(n).with_extension("o")).collect();
    if objects.iter().all(|o| o.exists()) {
        return Ok(objects);
    }
    let io = |e: std::io::Error| format!("could not prepare the runtime in {}: {e}", directory.display());
    std::fs::create_dir_all(&directory).map_err(io)?;
    let write = |path: &Path, content: &str| -> Result<(), String> {
        let partial = path.with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&partial, content).map_err(io)?;
        std::fs::rename(&partial, path).map_err(io)
    };
    for (name, header) in HEADERS {
        write(&directory.join(name), header)?;
    }
    for ((name, source), object) in SOURCES.iter().zip(&objects) {
        let path = directory.join(name);
        write(&path, source)?;
        // Renamed into place so that concurrent builds never see half an object.
        let partial = object.with_extension(format!("o.{}", std::process::id()));
        let output = Command::new("clang")
            .args(["-std=gnu17", "-D_GNU_SOURCE", "-Wall", "-c"])
            .args(flags)
            .arg(&path)
            .arg("-o")
            .arg(&partial)
            .output()
            .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
        if !output.status.success() {
            return Err(format!("clang failed on the runtime:\n{}", String::from_utf8_lossy(&output.stderr)));
        }
        std::fs::rename(&partial, object).map_err(io)?;
    }
    Ok(objects)
}
