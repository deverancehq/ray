//! Which clang to run: `RAYLINE_CLANG`, the one shipped beside rayline, or the one on `PATH`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

#[derive(Debug, PartialEq)]
enum Toolchain {
    /// A command name or path, used as it is.
    External(OsString),
    /// The directory of a release's trimmed clang and lld.
    Bundled(PathBuf),
}

/// `sanitize` skips the bundle, which has no sanitizer runtimes.
fn choose(clang: Option<OsString>, sanitize: bool, executable: Option<&Path>) -> Toolchain {
    if let Some(clang) = clang.filter(|c| !c.is_empty()) {
        return Toolchain::External(clang);
    }
    executable
        .and_then(Path::parent)
        .map(|directory| directory.join("toolchain"))
        .filter(|bundle| !sanitize && bundle.join("bin/clang").is_file())
        .map_or_else(|| Toolchain::External("clang".into()), Toolchain::Bundled)
}

fn current() -> &'static Toolchain {
    static CURRENT: OnceLock<Toolchain> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let sanitize = std::env::var_os("RAYLINE_SANITIZE").is_some();
        choose(std::env::var_os("RAYLINE_CLANG"), sanitize, std::env::current_exe().ok().as_deref())
    })
}

/// A clang that compiles.
pub fn clang() -> Command {
    match current() {
        Toolchain::External(program) => Command::new(program),
        Toolchain::Bundled(bundle) => {
            let mut command = Command::new(bundle.join("bin/clang"));
            // The shared libraries it was packaged with; lld inherits this.
            let mut libraries = bundle.join("lib").into_os_string();
            if let Some(inherited) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
                libraries.push(":");
                libraries.push(inherited);
            }
            command.env("LD_LIBRARY_PATH", libraries);
            command
        }
    }
}

/// A clang that also links.
pub fn linker() -> Command {
    let mut command = clang();
    if let Toolchain::Bundled(bundle) = current() {
        // compiler-rt instead of libgcc, so that linking does not need GCC.
        let mut lld = OsString::from("--ld-path=");
        lld.push(bundle.join("bin/ld.lld"));
        command.args(["--rtlib=compiler-rt", "--unwindlib=none"]).arg(lld);
    }
    command
}

/// Explains a bundle that cannot work here. `version` is the output of `--version`.
pub(crate) fn verify(version: &Output) -> Result<(), String> {
    if !matches!(current(), Toolchain::Bundled(_)) {
        return Ok(());
    }
    if !version.status.success() {
        return Err(format!(
            "the bundled clang does not run here (set RAYLINE_CLANG=clang to use your own):\n{}",
            String::from_utf8_lossy(&version.stderr)
        ));
    }
    let start = clang().arg("-print-file-name=Scrt1.o").output().map_err(|e| format!("could not run clang: {e}"))?;
    // clang echoes the bare name back when it cannot find the file.
    if String::from_utf8_lossy(&start.stdout).trim() == "Scrt1.o" || !Path::new("/usr/include/stdio.h").is_file() {
        return Err("the C library development files are missing; install them and try again:\n  \
                    Debian, Ubuntu: sudo apt install libc6-dev\n  \
                    Fedora:         sudo dnf install glibc-devel\n  \
                    Arch:           sudo pacman -S glibc\n  \
                    openSUSE:       sudo zypper install glibc-devel"
            .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_then_bundle_then_path() {
        let root = std::env::temp_dir().join(format!("ray-toolchain-{}", std::process::id()));
        std::fs::create_dir_all(root.join("toolchain/bin")).unwrap();
        std::fs::write(root.join("toolchain/bin/clang"), "").unwrap();
        let executable = root.join("rayline");
        let path = Toolchain::External("clang".into());
        let own = Toolchain::External("/opt/clang".into());
        assert_eq!(choose(Some("/opt/clang".into()), false, Some(&executable)), own);
        assert_eq!(choose(None, false, Some(&executable)), Toolchain::Bundled(root.join("toolchain")));
        assert_eq!(choose(Some("".into()), true, Some(&executable)), path);
        assert_eq!(choose(None, false, Some(Path::new("/nowhere/rayline"))), path);
        std::fs::remove_dir_all(root).unwrap();
    }
}
