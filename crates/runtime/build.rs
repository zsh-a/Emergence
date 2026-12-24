//! 将源码与锁文件的摘要写入二进制，用于在清单中标识构建。

use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("Cargo.lock"), root.join("Cargo.toml")];
    for name in ["core", "learning", "runtime"] {
        let dir = root.join("crates").join(name);
        println!("cargo:rerun-if-changed={}", dir.join("src").display());
        files.push(dir.join("Cargo.toml"));
        collect(&dir.join("src"), &mut files);
    }
    files.sort();
    // FNV-1a 64：只用于识别构建差异，不承担安全用途
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            hash = (hash ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
        }
    };
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let name = path.strip_prefix(&root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        feed(name.as_bytes());
        feed(&fs::read(path).unwrap_or_default());
    }
    let rustc = Command::new(env::var("RUSTC").unwrap_or("rustc".into()))
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or("unknown".into());
    println!("cargo:rustc-env=EMERGENCE_SOURCE_DIGEST={hash:016x}");
    println!("cargo:rustc-env=EMERGENCE_RUSTC={rustc}");
    println!("cargo:rustc-env=EMERGENCE_TARGET={}", env::var("TARGET").unwrap_or_default());
    println!("cargo:rustc-env=EMERGENCE_PROFILE={}", env::var("PROFILE").unwrap_or_default());
}
