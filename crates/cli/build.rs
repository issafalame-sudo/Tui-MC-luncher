//! Build metadata for the About screen and `--version` details:
//! - `TUI_MC_BUILD_COMMIT`: the checked-out commit, read from `.git` files
//!   (no `git` subprocess); "unavailable" outside a Git checkout.
//! - `TUI_MC_RUSTC_VERSION`: `rustc --version` of the compiler in use.
//! - `TUI_MC_REPOSITORY_URL`: passed through when set at build time (the
//!   project declares no repository URL yet; none is ever invented).
use std::path::Path;

fn main() {
    let git = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.git");
    println!("cargo:rerun-if-changed={}", git.join("HEAD").display());
    println!("cargo:rerun-if-env-changed=TUI_MC_REPOSITORY_URL");
    let commit = commit(&git).unwrap_or_else(|| "unavailable".to_owned());
    println!("cargo:rustc-env=TUI_MC_BUILD_COMMIT={commit}");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let version = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() < 200)
        .unwrap_or_else(|| "unavailable".into());
    println!("cargo:rustc-env=TUI_MC_RUSTC_VERSION={version}");
}

fn commit(git: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let hash = match head.strip_prefix("ref: ") {
        Some(r) => {
            // Only plain ref names (refs/heads/...), never a path escape.
            if r.contains("..") || !r.starts_with("refs/") {
                return None;
            }
            println!("cargo:rerun-if-changed={}", git.join(r).display());
            println!(
                "cargo:rerun-if-changed={}",
                git.join("packed-refs").display()
            );
            match std::fs::read_to_string(git.join(r)) {
                Ok(h) => h.trim().to_owned(),
                Err(_) => std::fs::read_to_string(git.join("packed-refs"))
                    .ok()?
                    .lines()
                    .find_map(|l| {
                        let (h, name) = l.split_once(' ')?;
                        (name == r).then(|| h.to_owned())
                    })?,
            }
        }
        None => head.to_owned(),
    };
    (hash.len() >= 7 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| hash[..12.min(hash.len())].to_owned())
}
