//! Content keys for shard IR and objects.
//!
//! A shard key depends on everything that shapes its IR: compiler and flags,
//! global declarations and interfaces, the reachable function signatures, and
//! the source content of the functions in the shard. Editing one function body
//! therefore invalidates only the shard that emits it.
use crate::frontend::Target;
use ray_codegen::{is_test, Entry};
use ray_hir::Program;
use ray_project::ModuleHashes;
use sha2::{Digest, Sha256};

const VERSION: &[u8] = b"rayline-shard-ir-v1";

fn feed(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub struct Keys {
    meta: String,
    file_hashes: Vec<String>,
}

/// The key of a shard given its meta and the file hash of every function in it.
pub fn shard_key(meta: &str, group: &[usize], file_hashes: &[String]) -> String {
    let mut hash = Sha256::new();
    hash.update(VERSION);
    feed(&mut hash, meta.as_bytes());
    feed(&mut hash, b"shard");
    hash.update((group.len() as u64).to_le_bytes());
    for (index, &function) in group.iter().enumerate() {
        hash.update((function as u64).to_le_bytes());
        feed(&mut hash, file_hashes.get(index).map_or("", String::as_str).as_bytes());
    }
    hex(hash)
}

/// The key of the glue module for this meta.
pub fn glue_key(meta: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(VERSION);
    feed(&mut hash, meta.as_bytes());
    feed(&mut hash, b"glue");
    hex(hash)
}

impl Keys {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        program: &Program,
        entry: Entry,
        target: &Target,
        hashes: &ModuleHashes,
        reachable: &[usize],
        debugging: bool,
        cost: bool,
        optimisation: &[&str],
        sanitize: &[&str],
    ) -> Result<Self, String> {
        let mut hash = Sha256::new();
        hash.update(VERSION);
        feed(&mut hash, ray_source::BUILD_ID.as_bytes());
        feed(&mut hash, target.name.as_bytes());
        feed(&mut hash, format!("{entry:?}").as_bytes());
        feed(&mut hash, format!("debugging={debugging};cost={cost}").as_bytes());
        for flag in optimisation.iter().chain(sanitize.iter()) {
            feed(&mut hash, flag.as_bytes());
        }
        feed(&mut hash, ray_runtime::clang_identity()?.as_bytes());
        feed(&mut hash, std::env::consts::OS.as_bytes());
        feed(&mut hash, std::env::consts::ARCH.as_bytes());
        // Any change to a public face can alter the HIR of a function in another module.
        hash.update((hashes.names.len() as u64).to_le_bytes());
        for index in 0..hashes.names.len() {
            feed(&mut hash, hashes.names[index].as_bytes());
            feed(&mut hash, hashes.interface[index].as_bytes());
        }
        feed(&mut hash, format!("{:?}", program.types).as_bytes());
        feed(&mut hash, format!("{:?}", program.links).as_bytes());
        feed(&mut hash, format!("{:?}{:?}", program.layouts, program.unions).as_bytes());
        feed(&mut hash, format!("{:?}", program.main).as_bytes());
        // Decides whether any function looks for cancellation.
        hash.update([ray_codegen::has_tasks(program, reachable) as u8]);
        for test in &program.tests {
            feed(&mut hash, test.name.as_bytes());
            hash.update((test.function as u64).to_le_bytes());
        }
        let mut defaults: Vec<_> = program.defaults.iter().collect();
        defaults.sort();
        for ((ty, variant, field), function) in defaults {
            hash.update((*ty as u64).to_le_bytes());
            hash.update((*variant as u64).to_le_bytes());
            hash.update((*field as u64).to_le_bytes());
            hash.update((*function as u64).to_le_bytes());
        }
        hash.update((reachable.len() as u64).to_le_bytes());
        for &index in reachable {
            let function = &program.functions[index];
            hash.update((index as u64).to_le_bytes());
            feed(&mut hash, function.name.as_bytes());
            hash.update((function.params.len() as u64).to_le_bytes());
            hash.update([function.fails.is_some() as u8, is_test(program, index, entry) as u8]);
        }
        let meta = hex(hash);

        // Module files reuse the interface cache's content hashes; only extra
        // synthetic files (documentation examples) are hashed here.
        let mut module_files: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
        for (index, module) in target.loaded.input.modules.iter().enumerate() {
            module_files.insert(module.file, index);
        }
        let mut file_hashes = Vec::with_capacity(target.loaded.map.len());
        for id in 0..target.loaded.map.len() as u32 {
            if let Some(index) = module_files.get(&id) {
                file_hashes.push(hashes.content[*index].clone());
            } else {
                let file = target.loaded.map.file(id);
                let mut h = Sha256::new();
                h.update(b"rayline-file-v1");
                feed(&mut h, file.path.to_string_lossy().as_bytes());
                feed(&mut h, file.text.as_bytes());
                file_hashes.push(hex(h));
            }
        }
        Ok(Self { meta, file_hashes })
    }

    pub fn meta(&self) -> &str {
        &self.meta
    }

    pub fn shard(&self, program: &Program, group: &[usize]) -> String {
        let hashes: Vec<String> = group
            .iter()
            .map(|&index| {
                let file = program.functions[index].span.file as usize;
                self.file_hashes.get(file).cloned().unwrap_or_default()
            })
            .collect();
        shard_key(&self.meta, group, &hashes)
    }

    pub fn glue(&self) -> String {
        glue_key(&self.meta)
    }
}
