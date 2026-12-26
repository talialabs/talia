//! What `talia-cli`'s commands get from this program: the machine's clock and
//! random numbers, and the data directory as the server reads `--base-dir`.

use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};
use std::sync::Arc;

use talia_cli::Around;
use talia_prims::SystemRandom;

use crate::options::Surroundings;
use crate::{access, hints, offline};

/// Runs the command the words say.
pub fn run(words: &[String]) -> ExitCode {
    let runtime = talia_prims::stack::runtime(tokio::runtime::Builder::new_current_thread());
    let (runtime, cwd) = match (runtime, std::env::current_dir()) {
        (Ok(runtime), Ok(cwd)) => (runtime, cwd),
        (Err(error), _) | (_, Err(error)) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let home = std::env::home_dir();
    let around = Around {
        cwd: cwd.clone(),
        home: home.clone(),
        env: crate::system_env(),
        random: Arc::new(SystemRandom),
        data_dir: Box::new(move |named| {
            let around = Surroundings {
                env: &|name| std::env::var(name).ok(),
                home: home.clone(),
                cwd: cwd.clone(),
                program: None,
            };
            around.base_dir(named).map_err(|error| error.to_string())
        }),
        address: Box::new(access::address),
        names: Box::new(hints::put),
        thread: std::env::var("T3CODE_THREAD_ID").ok(),
        local: Box::new(|options| Box::pin(offline::open(options))),
        data: Box::new(|options| Box::pin(offline::data(options))),
    };
    ExitCode::from(runtime.block_on(talia_cli::run(words, around)))
}

/// Asks for a command (`--wizard`), and runs this program again with it, as if
/// it had been typed.
pub fn wizard(words: &[String]) -> ExitCode {
    let (input, out) = (std::io::stdin(), std::io::stdout());
    let version = env!("CARGO_PKG_VERSION");
    let built = talia_cli::wizard(words, version, &mut input.lock(), &mut out.lock());
    let Some(built) = built else {
        return ExitCode::SUCCESS;
    };
    let error = match std::env::current_exe() {
        Ok(program) => Command::new(program).args(built).exec(),
        Err(error) => error,
    };
    eprintln!("Could not run the command: {error}");
    ExitCode::from(1)
}
