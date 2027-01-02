//! Cheap content identity of a project, read before parsing any source.
use crate::{Graph, Loaded, Result, SOURCE, TESTS};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};

const VERSION: &[u8] = b"rayline-source-fingerprint-v1";
const STAT_VERSION: &str = "rayline-source-stat-v1";

fn feed(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    mtime: i64,
    mtime_ns: i64,
    ctime: i64,
    ctime_ns: i64,
    ino: u64,
}

#[cfg(unix)]
fn stamp(meta: &Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt;
    Stamp {
        size: meta.len(),
        mtime: meta.mtime(),
        mtime_ns: meta.mtime_nsec(),
        ctime: meta.ctime(),
        ctime_ns: meta.ctime_nsec(),
        ino: meta.ino(),
    }
}

#[cfg(not(unix))]
fn stamp(meta: &Metadata) -> Stamp {
    use std::time::UNIX_EPOCH;
    let seconds = |time: std::io::Result<std::time::SystemTime>| {
        time.ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or((0, 0), |d| (d.as_secs() as i64, d.subsec_nanos() as i64))
    };
    let (mtime, mtime_ns) = seconds(meta.modified());
    let (ctime, ctime_ns) = seconds(meta.created());
    Stamp { size: meta.len(), mtime, mtime_ns, ctime, ctime_ns, ino: 0 }
}

#[derive(Clone, Serialize, Deserialize)]
struct StatEntry {
    package: usize,
    path: String,
    stamp: Stamp,
    hash: String,
}

#[derive(Serialize, Deserialize)]
struct StatFile {
    version: String,
    entries: Vec<StatEntry>,
}

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn content_hash(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes))
}

fn stat_path(root: &Path) -> PathBuf {
    root.join("build/source-stat")
}

fn read_stat(root: &Path) -> HashMap<(usize, String), StatEntry> {
    let Ok(bytes) = std::fs::read(stat_path(root)) else { return HashMap::new() };
    let Ok(file) = bincode::deserialize::<StatFile>(&bytes) else { return HashMap::new() };
    if file.version != STAT_VERSION {
        return HashMap::new();
    }
    file.entries.into_iter().map(|entry| ((entry.package, entry.path.clone()), entry)).collect()
}

fn write_stat(root: &Path, entries: &[StatEntry]) {
    let path = stat_path(root);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let file = StatFile { version: STAT_VERSION.into(), entries: entries.to_vec() };
    let Ok(bytes) = bincode::serialize(&file) else { return };
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Content identity of every package, manifest edge and `.ray` source file.
///
/// Stat signatures let an unchanged project skip reading and hashing its
/// sources again; a changed timestamp, size, inode or timestamp of change
/// re-reads that file and updates the cache.
pub fn project(graph: &Graph) -> Result<String> {
    let no_cache = std::env::var_os("RAYLINE_NO_CACHE").is_some();
    let old = if no_cache { HashMap::new() } else { read_stat(&graph.root) };
    let mut entries = Vec::new();
    let mut changed = false;
    let mut hash = Sha256::new();
    hash.update(VERSION);
    feed(&mut hash, ray_source::BUILD_ID.as_bytes());
    for (package_index, package) in graph.packages.iter().enumerate() {
        hash.update((package_index as u64).to_le_bytes());
        feed(&mut hash, package.name.as_bytes());
        hash.update([package.developed as u8]);
        match &package.allow {
            Some(allow) => {
                hash.update([1]);
                for item in allow {
                    feed(&mut hash, item.as_bytes());
                }
            }
            None => hash.update([0]),
        }
        for (name, index) in &package.dependencies {
            feed(&mut hash, name.as_bytes());
            hash.update((*index as u64).to_le_bytes());
        }
        let mut files = Vec::new();
        for directory in [SOURCE, TESTS] {
            // Only the code of a dependency is read.
            if directory == SOURCE || package.developed {
                crate::load::sources(&package.directory.join(directory), &mut files)?;
            }
        }
        files.sort();
        hash.update((files.len() as u64).to_le_bytes());
        for file in files {
            let relative =
                file.strip_prefix(&package.directory).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            let meta = std::fs::metadata(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let stamp = stamp(&meta);
            let key = (package_index, relative.clone());
            let cached = old.get(&key).filter(|entry| entry.stamp == stamp);
            let (content, fresh) = match cached {
                Some(entry) => (entry.hash.clone(), false),
                None => {
                    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
                    (content_hash(&bytes), true)
                }
            };
            if fresh {
                changed = true;
            }
            feed(&mut hash, relative.as_bytes());
            feed(&mut hash, content.as_bytes());
            entries.push(StatEntry { package: package_index, path: relative, stamp, hash: content });
        }
    }
    if !no_cache && (changed || entries.len() != old.len()) {
        write_stat(&graph.root, &entries);
    }
    Ok(hex(hash.finalize()))
}

/// Identity for a lone `.ray` file, whose standard library comes from the compiler.
pub fn loaded(loaded: &Loaded) -> String {
    let mut hash = Sha256::new();
    hash.update(VERSION);
    feed(&mut hash, ray_source::BUILD_ID.as_bytes());
    for id in 0..loaded.map.len() as u32 {
        let file = loaded.map.file(id);
        feed(&mut hash, file.path.to_string_lossy().as_bytes());
        feed(&mut hash, file.text.as_bytes());
    }
    hex(hash.finalize())
}
