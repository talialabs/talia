//! What `talia-cli`'s commands get from this program: the machine's clock and
//! random numbers, and the data directory as the server reads `--base-dir`.

use std::process::ExitCode;
use std::sync::Arc;

use talia_cli::Around;
use talia_prims::SystemRandom;

use crate::options::Surroundings;
use crate::{access, offline};

/// Runs the command the words say.
pub fn run(words: &[String]) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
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
        thread: std::env::var("T3CODE_THREAD_ID").ok(),
        local: Box::new(|options| Box::pin(offline::open(options))),
        data: Box::new(|options| Box::pin(offline::data(options))),
    };
    ExitCode::from(runtime.block_on(talia_cli::run(words, around)))
}
