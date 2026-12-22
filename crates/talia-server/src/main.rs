use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use talia_server::options::{Command, Options, Surroundings, USAGE, parse};
use talia_server::shell::leave_agent;
use tokio::signal::unix::{SignalKind, signal};
use tracing::{Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::util::SubscriberInitExt as _;

/// What the program writes to its log.
fn log(level: Level) -> impl Subscriber + Send + Sync {
    let filter = EnvFilter::builder()
        .with_default_directive(level.into())
        .from_env_lossy();
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .finish()
}

fn main() -> ExitCode {
    // Before anything else reads the environment.
    if let Err(error) = tracing::subscriber::with_default(log(Level::INFO), leave_agent) {
        eprintln!(
            "Could not start again outside the T3 Code agent whose shell this is: {error}. \
             Start talia from a terminal of your own."
        );
        return ExitCode::from(1);
    }
    let command = std::env::current_dir()
        .map_err(anyhow::Error::from)
        .and_then(|cwd| {
            let around = Surroundings {
                env: &|name| std::env::var(name).ok(),
                home: std::env::home_dir(),
                cwd,
                program: std::env::current_exe()
                    .and_then(|program| program.canonicalize())
                    .ok(),
            };
            Ok(parse(std::env::args_os().skip(1), &around)?)
        });
    let options = match command {
        Ok(Command::Run(options)) => *options,
        Ok(Command::Import(import)) => return run_import(import),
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
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(1);
        }
    };
    log(options.log_level).init();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let code = runtime.block_on(serve(options));
    // What still blocks a thread now has nothing left to finish.
    runtime.shutdown_background();
    code
}

fn run_import(import: talia_import::Import) -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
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

async fn serve(options: Options) -> ExitCode {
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
    tokio::spawn({
        let interrupted = Arc::clone(&interrupted);
        async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = hangup.recv() => {}
                _ = interrupt.recv() => interrupted.store(true, Ordering::Relaxed),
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
