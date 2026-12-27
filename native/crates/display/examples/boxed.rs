//! Says whether the web engine's program keeps a page in a sandbox on this system, and else why not.
//!
//!     TALIA_WEB_ENGINE=<program> cargo run --example boxed

fn main() {
    #[cfg(target_os = "linux")]
    println!("{:?}", talia_native_display::boxed::tried());
}
