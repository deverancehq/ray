use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A scratch directory and cache private to one test.
pub struct Sandbox {
    pub path: PathBuf,
}

#[allow(dead_code)] // each test binary uses its own part
impl Sandbox {
    pub fn new(name: &str) -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        if path.exists() {
            let _ = Command::new("chmod").args(["-R", "u+w"]).arg(&path).status();
            std::fs::remove_dir_all(&path).expect("clean sandbox");
        }
        std::fs::create_dir_all(&path).expect("create sandbox");
        Sandbox { path }
    }

    pub fn write(&self, file: &str, text: &str) {
        let target = self.path.join(file);
        std::fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        std::fs::write(target, text).expect("write");
    }

    /// Runs `rayline` with the leak detector and AddressSanitizer on.
    pub fn rayline(&self, directory: &str, args: &[&str]) -> Output {
        self.rayline_with(directory, args, &[])
    }

    /// Like `rayline`, with extra environment variables from fixtures.
    pub fn rayline_with(&self, directory: &str, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rayline"));
        command
            .args(args)
            .current_dir(self.path.join(directory))
            .env("RAYLINE_CACHE", self.path.join("cache"))
            .env("RAYLINE_SANITIZE", "1")
            .env("RAY_LEAKCHECK", "1");
        for (key, value) in envs {
            command.env(key, value);
        }
        command.output().expect("run rayline")
    }
}

#[allow(dead_code)]
pub fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The repository's `tests/` directory.
#[allow(dead_code)] // not every test binary reads the corpus
pub fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests")
}

#[allow(dead_code)]
pub fn ray_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
        .expect("corpus")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "ray"))
        .collect();
    files.sort();
    files
}
