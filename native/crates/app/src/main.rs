//! The native desktop app of talia. `--list-scenes` and `--snap` draw it without a window and
//! without a server: see `docs/design/native.md`.

fn main() {
    #[cfg(target_os = "macos")]
    rune::prewarm_gpu();
    if std::env::var_os("TALIA_MEASURE").is_some() {
        std::thread::spawn(print_launch);
    }
    talia_native::host().run();
}

/// How long the launch took, step by step, for `scripts/measure`.
fn print_launch() {
    std::thread::sleep(std::time::Duration::from_secs(5));
    let now = std::time::Instant::now();
    let Some(age) = rune::process_age() else {
        return;
    };
    for (name, at) in rune::marks::marks() {
        let since_start = age.saturating_sub(now - at);
        eprintln!("{name} {:.0} ms", since_start.as_secs_f64() * 1_000.0);
    }
}
