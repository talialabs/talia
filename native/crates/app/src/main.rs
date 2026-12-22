//! The native desktop app of talia. `--list-scenes` and `--snap` draw it without a window and
//! without a server: see `docs/design/native.md`.

fn main() {
    #[cfg(target_os = "macos")]
    rune::prewarm_gpu();
    talia_native::host().run();
}
