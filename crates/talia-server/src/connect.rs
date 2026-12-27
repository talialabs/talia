//! `talia connect`, and Talia Connect for `talia up`: what `talia-connect` has
//! to know of this process, and how it gets a server in the background.

use std::io::IsTerminal as _;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use talia_connect::command::{self, Around, Background, Browser, Command, Doing, Host, Refused};
use talia_prims::{SystemRandom, stack};
use talia_service::{Ensured, Install};
use talia_tunnel::{RelayClient, Stage, Status};
use tokio::runtime::Builder;

use crate::options::DEFAULT_PORT;
use crate::{hints, service};

/// This machine, for the data in `base_dir`.
struct Machine {
    base_dir: PathBuf,
}

/// The first port that a new service is tried on, for the tests alone: the usual
/// one may be that of a talia which is in use.
const FIRST_PORT: &str = "TALIA_TEST_FIRST_PORT";

/// What the commands of the service see. None without a home.
fn seen() -> Option<talia_service::Around> {
    let home = std::env::home_dir().filter(|home| home.is_absolute())?;
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    Some(service::around(home, program.ok()))
}

impl Host for Machine {
    fn may_run(&self) -> Result<(), String> {
        let refused = seen().map_or(Ok(()), |around| around.refuse_root());
        refused.map_err(|why| why.to_string())
    }

    fn background(&self) -> Doing<'_, Background> {
        Box::pin(async {
            let Some(around) = seen() else {
                return Background::Unavailable;
            };
            let first = std::env::var(FIRST_PORT).ok();
            let first = first.and_then(|port| port.parse().ok());
            // As upstream's: only this machine reaches it otherwise.
            let fresh = Install {
                base_dir: self.base_dir.clone(),
                host: Ipv4Addr::LOCALHOST.to_string(),
                lan: false,
                port: first.unwrap_or(DEFAULT_PORT),
                tailscale_serve: None,
                static_dir: None,
                log_level: None,
            };
            match talia_service::ensure(&fresh, &around).await {
                Ensured::Runs(how) => Background::Runs(how),
                Ensured::Unavailable => Background::Unavailable,
                Ensured::Failed(why) => Background::Failed(why),
                Ensured::Stuck(why) => Background::Stuck(why),
            }
        })
    }

    fn tunnel_program(&self) -> Doing<'_, Result<(), String>> {
        Box::pin(async {
            let variables = Arc::new(|name: &str| std::env::var(name).ok());
            let clock = crate::system_env().clock;
            let client = RelayClient::new(&self.base_dir, variables, clock);
            if matches!(client.resolve().await, Status::Available(_)) {
                return Ok(());
            }
            let report = |stage| {
                if stage == Stage::Downloading {
                    eprintln!("Fetching the program for the tunnel (cloudflared) ...");
                }
            };
            let installed = client.install(&report).await;
            installed.map(drop).map_err(|error| match error.reason {
                "unsupported_platform" => format!(
                    "There is no cloudflared to fetch for this machine. Install one and name it \
                     in {}.",
                    talia_tunnel::OVERRIDE
                ),
                _ => error.message,
            })
        })
    }
}

/// Does `what` with what `talia-connect` sees of this process.
async fn with<T>(
    state_dir: &Path,
    what: impl AsyncFnOnce(&mut Around<'_>) -> Result<T, Refused>,
) -> Result<T, Refused> {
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
    let base_dir = hints::base_dir(state_dir);
    let host = Machine {
        base_dir: base_dir.clone(),
    };
    let mut around = Around {
        host: &host,
        state_dir: state_dir.to_owned(),
        env: crate::system_env(),
        random: Arc::new(SystemRandom),
        variable: &variable,
        browser: Browser::at_hand(variable, terminal, cfg!(target_os = "macos")),
        callback_port: talia_connect::CALLBACK_PORT,
        host_name: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
        version: talia_web::SERVER_VERSION,
        screen: talia_connect::Screen {
            say: &|what| eprintln!("{}", hints::put(what, &base_dir)),
            browse: &crate::browse,
            lines: &mut lines,
        },
        draws: None,
        is_watched: std::io::stderr().is_terminal(),
    };
    what(&mut around).await
}

pub fn run(command: Command, state_dir: PathBuf) -> ExitCode {
    let runtime = match stack::runtime(Builder::new_multi_thread()) {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("Could not start: {error}");
            return ExitCode::from(1);
        }
    };
    let term = std::env::var("TERM").ok();
    let seen = std::io::stdout().is_terminal() && term.is_none_or(|term| term != "dumb");
    let done = with(&state_dir, async |around| {
        around.draws = seen.then_some(talia_cli::qr::terminal);
        command::run(command, around).await
    });
    hints::told(runtime.block_on(done), &hints::base_dir(&state_dir))
}

/// The account of whoever runs `talia up`.
pub(crate) struct Account;

/// As a text for `talia up`, whose commands are called as they are here.
fn told(result: Result<String, Refused>, base_dir: &Path) -> Result<String, String> {
    match result {
        Ok(said) => Ok(hints::put(&said, base_dir)),
        Err(why) => Err(hints::put(&why.to_string(), base_dir)),
    }
}

impl talia_service::Link for Account {
    fn want<'a>(
        &'a self,
        base_dir: &'a Path,
        headless: bool,
    ) -> talia_service::Doing<'a, Result<(), String>> {
        let state_dir = base_dir.join("userdata");
        Box::pin(async move {
            let browser = headless.then_some(Browser::Elsewhere);
            let wanted = with(&state_dir, async |around| {
                command::want(around, browser).await.map(|()| String::new())
            });
            told(wanted.await, base_dir).map(drop)
        })
    }

    fn arrive<'a>(
        &'a self,
        base_dir: &'a Path,
    ) -> talia_service::Doing<'a, Result<String, String>> {
        let state_dir = base_dir.join("userdata");
        Box::pin(async move {
            let arrived = with(&state_dir, async |around| command::arrive(around).await);
            told(arrived.await, base_dir)
        })
    }

    fn end<'a>(&'a self, base_dir: &'a Path) -> talia_service::Doing<'a, Result<String, String>> {
        let state_dir = base_dir.join("userdata");
        Box::pin(async move {
            let ended = with(&state_dir, async |around| {
                command::run(Command::Unlink, around).await
            });
            told(ended.await, base_dir)
        })
    }
}
