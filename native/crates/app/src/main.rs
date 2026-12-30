//! The native desktop app of talia. `--list-scenes` and `--snap` draw it without a window and
//! without a server: see `docs/design/native.md`.

use talia_native::app::updater;

fn main() -> std::process::ExitCode {
    // The processes that read a PDF, a workbook, a presentation or a document and show agents' pages for the running app: only
    // as the whole command line.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [kind] = args.as_slice() {
        if kind == "--pdf-worker" {
            return talia_native::pdf::worker::run();
        }
        if kind == "--sheet-worker" {
            return talia_native::sheets::worker::run();
        }
        if kind == "--document-worker" {
            return talia_native::documents::run();
        }
        if kind == "--slide-worker" {
            return talia_native::slides::run();
        }
        if kind == "--page-worker" {
            return talia_native::page::worker::run();
        }
        #[cfg(target_os = "linux")]
        if kind == talia_native::clips::first::LOOKS_FOR_PLAYERS {
            return talia_native::clips::first::look_for_players();
        }
    }
    // The copy of the app that takes a picture for the running one on KDE.
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use talia_native_client::snapshot::linux::kde;
        let mut args = std::env::args_os().skip(1);
        if args.next().is_some_and(|first| first == kde::ARG) {
            return kde::helper(args);
        }
    }
    // Before anything starts a thread: afterwards it does nothing.
    #[cfg(target_os = "linux")]
    rune_host::platform::xauthority::name_authority_file();
    let installed = updater::installed();
    if let Some(code) = updater::no_app(installed.as_ref()) {
        return code;
    }
    // A second start hands over to the running app before anything of a window is made.
    let start = match talia_native::app::outside::claim(installed.as_ref()) {
        Ok(start) => start,
        Err(code) => return code,
    };
    #[cfg(target_os = "macos")]
    rune::prewarm_gpu();
    if std::env::var_os("TALIA_MEASURE").is_some() {
        std::thread::spawn(print_launch);
    }
    start.run(installed);
    std::process::ExitCode::SUCCESS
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
