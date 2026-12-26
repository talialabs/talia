use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use talia_prims::{Clock as _, SystemClock, descriptors, stack};
use talia_server::DESCRIPTORS;
use talia_server::TraceLines;
use talia_server::hints;
use talia_server::launcher;
use talia_server::logfile::LogFile;
use talia_server::login_path;
use talia_server::options::{Command, Options, Surroundings, USAGE, parse};
use talia_server::shell::leave_agent;
use talia_server::version;
use talia_sign_ins::chatgpt::token;
use tokio::runtime::Builder;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{Level, Subscriber};
use tracing_subscriber::filter::{FilterExt as _, LevelFilter, filter_fn};
use tracing_subscriber::layer::{Layer as _, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, fmt, registry};

/// The target of a panic in the log: the terminal has Rust's own message.
const PANIC: &str = "panic";

/// What the program writes to its log: to the terminal at `level`, unless
/// `quiet`, and to `file` from info up, whatever the terminal shows. Finer
/// levels would put whole requests of libraries into it.
fn log(
    level: Level,
    file: Option<LogFile>,
    trace: Option<TraceLines>,
    quiet: bool,
) -> impl Subscriber + Send + Sync {
    let filter = EnvFilter::builder()
        .with_default_directive(level.into())
        .from_env_lossy();
    let terminal = fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_filter(filter.and(filter_fn(|about| about.target() != PANIC)));
    let terminal = (!quiet).then_some(terminal);
    let file = file.map(|file| {
        fmt::layer()
            .with_writer(move || file.clone())
            .with_ansi(false)
            .with_filter(LevelFilter::INFO)
    });
    let trace = trace.map(|trace| trace.with_filter(LevelFilter::INFO));
    registry().with(terminal).with(file).with(trace)
}

/// Starts the log, with the file in `state_dir` if it can be had.
fn start_log(options: &Options, version: &str) {
    let file = LogFile::open(&options.server.state_dir);
    let (file, failed) = match file {
        Ok(file) => (Some(file), None),
        Err(error) => (None, Some(error)),
    };
    // A service's output goes to the system's journal, which others can read and
    // where no secret is cut out. It gets only what cannot go to the file.
    let quiet = options.service && file.is_some();
    log(
        options.log_level,
        file,
        Some(options.recorder.layer()),
        quiet,
    )
    .init();
    if let Some(error) = failed {
        tracing::warn!(%error, "there is no log file, only this terminal");
    }
    let shown = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        tracing::error!(target: PANIC, "{panic}");
        if !quiet {
            shown(panic);
        }
    }));
    tracing::info!("{}", version.replace('\n', ", "));
    if let Some(folder) = &options.server.static_dir {
        tracing::info!("web app files from {}", folder.display());
    }
    if let Some(misplaced) = &options.misplaced {
        tracing::warn!("{misplaced}");
    }
}

fn main() -> ExitCode {
    // Before anything that takes time: a desktop app may be gone by then.
    let launcher = launcher::at_start(
        std::env::var(launcher::NOTED).ok().as_deref(),
        std::process::id(),
        std::os::unix::process::parent_id(),
    );
    // Every request of this process goes by these, a helper's too.
    talia_net::install(talia_net::Proxies::from_variables(
        |name| std::env::var(name).ok(),
        Arc::new(talia_prims::SystemClock::new()),
    ));
    // `codex` runs this program for its tokens, in an environment of its own.
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(first) if first == token::COMMAND => return token::run(args),
        // The server runs this program on each attached document, so that no
        // document can end the server.
        Some(first) if first == talia_documents::child::COMMAND => {
            return talia_documents::child::run(args);
        }
        // And on each page an agent wrote, to draw it.
        Some(first) if first == talia_pages::child::COMMAND => return talia_pages::child::run(),
        // An agent runs these to reach this server's tools, with the address
        // and the bearer of its session.
        Some(first) if talia_acp_bridge::is_command(&first) => {
            return talia_acp_bridge::run(&first, args);
        }
        _ => {}
    }
    if std::env::args_os()
        .skip(1)
        .eq(talia_service::LAST_MIGRATION)
    {
        println!("{}", talia_store::HEAD);
        return ExitCode::SUCCESS;
    }
    if std::env::args_os().skip(1).eq(talia_service::SPEAKS) {
        println!("{}", talia_web::SERVER_VERSION);
        return ExitCode::SUCCESS;
    }
    // `talia thread …` and the like talk to a running server and are over.
    if let Some(words) = std::env::args_os()
        .skip(1)
        .map(|word| word.into_string().ok())
        .collect::<Option<Vec<_>>>()
    {
        if talia_cli::wants_wizard(&words) {
            return talia_server::commands::wizard(&words);
        }
        if talia_cli::claims(&words) {
            return talia_server::commands::run(&words);
        }
    }
    // Before anything else reads the environment.
    if let Err(error) =
        tracing::subscriber::with_default(log(Level::INFO, None, None, false), leave_agent)
    {
        eprintln!(
            "Could not start again outside the T3 Code agent whose shell this is: {error}. \
             Start talia from a terminal of your own."
        );
        return ExitCode::from(1);
    }
    // Looked up once, with its links resolved: the files beside it are those of
    // this build, whatever a link points to later.
    let program = std::env::current_exe()
        .and_then(|program| program.canonicalize())
        .ok();
    let version = version::of(program.as_deref());
    let command = std::env::current_dir()
        .map_err(anyhow::Error::from)
        .and_then(|cwd| {
            let around = Surroundings {
                env: &|name| std::env::var(name).ok(),
                home: std::env::home_dir(),
                cwd,
                program: program.clone(),
            };
            Ok(parse(std::env::args_os().skip(1), &around)?)
        });
    let options = match command {
        Ok(Command::Run(options)) => *options,
        Ok(Command::Import(import)) => return run_import(import),
        Ok(Command::Service(command)) => {
            return talia_server::service::run(command, program);
        }
        Ok(Command::Tunnel(command, state_dir)) => return run_tunnel(command, state_dir),
        Ok(Command::Connect(command, state_dir)) => return run_connect(command, state_dir),
        Ok(Command::Methods(show)) => {
            let (lines, summary) = talia_server::listing::listing(show);
            print!("{lines}");
            eprintln!("{summary}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Help) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("{version}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            let usual = std::env::home_dir().unwrap_or_default().join(".talia");
            eprintln!("{}", hints::put(&error.to_string(), &usual));
            // Not into the system's journal at each try.
            if !std::env::args_os().any(|argument| argument == "--service") {
                eprintln!("\n{USAGE}");
            }
            return ExitCode::from(1);
        }
    };
    // Before anything is written into the data: an import is making it.
    let state = &options.server.state_dir;
    if let Some(home) = state.parent()
        && state.ends_with("userdata")
        && talia_import::is_running(home)
    {
        // systemd leaves the service stopped after this; a Mac tries again by itself.
        let again = if options.service && cfg!(target_os = "linux") {
            "When it has ended, run `talia service restart`."
        } else {
            "Start talia again when it has ended."
        };
        let why = format!(
            "talia does not start: `talia import` is copying data into {}. {again}",
            home.display()
        );
        eprintln!("{}", hints::put(&why, home));
        return ExitCode::from(78);
    }
    // Before the first thread starts.
    talia_memory::give_back_freed();
    if options.service
        && let Err(error) = talia_server::service_env::take_up(&options.server.base_dir)
    {
        eprintln!("The variables in service.env are not set: {error}");
    }
    // Before anything looks for a program: the program runs again with what the
    // login shell adds to `PATH`.
    let read = tracing::subscriber::with_default(log(options.log_level, None, None, false), || {
        login_path::take_up(&options.server.state_dir, |again| {
            launcher::hand_to(again, launcher);
            match &options.envelope {
                Some(line) => line.hand_to(again),
                None => Ok(()),
            }
        })
    });
    // After the last time the program runs again, which would inherit it as if
    // it had been started with it, and before it starts any other.
    let open_files = descriptors::raise(DESCRIPTORS);
    start_log(&options, &version);
    // As Node does: the certificates are those of the start.
    talia_tls::load();
    if let Some(open_files) = open_files {
        tracing::info!("up to {open_files} files and connections may be open");
    }
    if let Err(error) = read {
        tracing::warn!(%error, "the login shell's PATH was not taken up");
    }
    let runtime = match stack::runtime(Builder::new_multi_thread()) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let code = runtime.block_on(serve(options, launcher));
    // What still blocks a thread now has nothing left to finish. The tasks are
    // dropped first, which asks their git to stop; one that does not is killed
    // after a second, which is waited for. On a machine under load the dropping
    // takes time too; without anything that blocks, this ends as soon as it is done.
    runtime.shutdown_timeout(Duration::from_secs(1));
    talia_git::wait_for_abandoned(Duration::from_secs(3));
    code
}

/// Prints what came of a command that is for the data in `base_dir`.
fn told<E: std::fmt::Display>(result: Result<String, E>, base_dir: &Path) -> ExitCode {
    match result {
        Ok(said) => {
            print!("{}", hints::put_answer(&said, base_dir));
            ExitCode::SUCCESS
        }
        Err(refused) => {
            eprintln!("{}", hints::put(&refused.to_string(), base_dir));
            ExitCode::from(1)
        }
    }
}

/// The folder that `--base-dir` names, whose `userdata` this is.
fn base_dir(state_dir: &Path) -> PathBuf {
    state_dir.parent().unwrap_or(state_dir).to_owned()
}

fn run_tunnel(command: talia_tunnel::command::Command, state_dir: PathBuf) -> ExitCode {
    let runtime = match stack::runtime(Builder::new_multi_thread()) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let base_dir = base_dir(&state_dir);
    let around = talia_tunnel::command::Around {
        state_dir,
        env: talia_server::system_env(),
        random: Arc::new(talia_prims::SystemRandom),
        cloudflare: talia_tunnel::cloudflare::ADDRESS.to_owned(),
        progress: |what| eprintln!("{what}"),
    };
    let done = runtime.block_on(talia_tunnel::command::run(command, &around));
    told(done, &base_dir)
}

fn run_connect(command: talia_connect::command::Command, state_dir: PathBuf) -> ExitCode {
    let runtime = match stack::runtime(Builder::new_multi_thread()) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let variable = |name: &str| std::env::var(name).ok();
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let (typed, mut lines) = tokio::sync::mpsc::unbounded_channel();
    if terminal {
        // A thread of its own: nothing waits for a line that never comes.
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                if typed.send(line).is_err() {
                    return;
                }
            }
        });
    }
    let base_dir = base_dir(&state_dir);
    let mut around = talia_connect::command::Around {
        state_dir,
        env: talia_server::system_env(),
        random: Arc::new(talia_prims::SystemRandom),
        variable: &variable,
        browser: talia_connect::command::Browser::at_hand(variable, terminal),
        callback_port: talia_connect::CALLBACK_PORT,
        host_name: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
        version: talia_web::SERVER_VERSION,
        screen: talia_connect::Screen {
            say: &|what| eprintln!("{}", hints::put(what, &base_dir)),
            browse: &talia_server::browse,
            lines: &mut lines,
        },
    };
    let done = runtime.block_on(talia_connect::command::run(command, &mut around));
    told(done, &base_dir)
}

fn run_import(import: talia_import::Import) -> ExitCode {
    let runtime = match stack::runtime(Builder::new_multi_thread()) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let progress = Box::new(|what: &str| eprintln!("{what} ..."));
    let env = talia_server::system_env();
    let imported = talia_import::import(import, &env, progress);
    match runtime.block_on(imported) {
        Ok(report) => {
            print!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Nothing was imported. {error}");
            ExitCode::from(1)
        }
    }
}

/// `launcher` is the parent's id at start.
async fn serve(options: Options, launcher: u32) -> ExitCode {
    let interrupted = Arc::new(AtomicBool::new(false));
    // A closed terminal or a lost SSH connection hangs up: that stops the
    // server as orderly as asking it to.
    let (mut terminate, mut interrupt, mut hangup) = match (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::hangup()),
    ) {
        (Ok(terminate), Ok(interrupt), Ok(hangup)) => (terminate, interrupt, hangup),
        (Err(error), _, _) | (_, Err(error), _) | (_, _, Err(error)) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let watch_parent = options.watch_parent;
    tokio::spawn({
        let interrupted = Arc::clone(&interrupted);
        async move {
            let clock = SystemClock::new();
            tokio::select! {
                _ = terminate.recv() => {}
                _ = hangup.recv() => {}
                _ = interrupt.recv() => interrupted.store(true, Ordering::Relaxed),
                () = launcher::gone(&clock, launcher, std::os::unix::process::parent_id),
                    if watch_parent =>
                {
                    tracing::warn!("the desktop app is gone: stopping");
                    let grace = clock.sleep(launcher::GRACE);
                    tokio::spawn(async {
                        grace.await;
                        tracing::warn!("stopping took too long after the app had gone");
                        std::process::exit(1);
                    });
                }
            }
            let _ = stop.send(());
            // Whoever asks twice does not want to wait.
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            tracing::warn!("asked to stop twice: leaving at once");
            std::process::exit(130);
        }
    });
    let result = talia_server::run(options, async {
        let _ = stopped.await;
    })
    .await;
    match result {
        // As upstream's process ends after each signal.
        Ok(()) if interrupted.load(Ordering::Relaxed) => ExitCode::from(130),
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::from(error.exit_code())
        }
    }
}
