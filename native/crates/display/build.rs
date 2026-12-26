//! Takes the web engine's program (`native/web-linux`) into the app where `TALIA_WEB_ENGINE` names
//! it, as the release's build does. Without it there is none, and nothing of the system's is
//! needed to build.

use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-env-changed=TALIA_WEB_ENGINE");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo names a folder"));
    let program = match std::env::var_os("TALIA_WEB_ENGINE") {
        Some(path) if !path.is_empty() => {
            println!("cargo::rerun-if-changed={}", path.display());
            std::fs::read(&path).expect("TALIA_WEB_ENGINE names the program")
        }
        _ => Vec::new(),
    };
    std::fs::write(out.join("web-engine"), program).expect("the build's folder can be written to");
}
