//! `talia tunnel`: takes up a tunnel that exists at Cloudflare, says how it
//! is, and lets it go. It never speaks to Cloudflare; the server opens the
//! tunnel, now if it runs, and at every start from then on.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use talia_kernel::Env;
use talia_store::{StateDir, is_owner_lock_held};

use crate::HostName;
use crate::feature::end_leftover;
use crate::files::{Chosen, FileError, Files, Told, Word};
use crate::setting::{MAX_TOKEN_FILE, check_token};

/// How long `setup` waits for the tunnel; the first time includes a download.
const OPENS: Duration = Duration::from_secs(180);
/// How long `remove` waits for the server to end the program.
const CLOSES: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Setup { host: HostName, token_file: PathBuf },
    Status,
    Remove,
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error(transparent)]
    File(#[from] FileError),
    #[error("{path} cannot be read: {source}")]
    TokenFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error(
        "What is in {0} is not the run token of a tunnel. Cloudflare shows it as the long word \
         after `cloudflared service install` or `--token`."
    )]
    NotAToken(PathBuf),
    #[error(
        "The tunnel https://{0} is set up already. Let it go first with `talia tunnel remove`."
    )]
    SetUpAlready(String),
    #[error("Could not see whether talia runs: {0}")]
    Owner(#[from] talia_store::Error),
    #[error("The tunnel is set up, but there is none yet. {0}")]
    Failed(String),
    #[error("{0}")]
    StillOpen(&'static str),
}

/// The host of `--address https://talia.example.org`.
///
/// # Errors
/// What is wrong with it, for the person who typed it.
pub fn host_of(address: &str) -> Result<HostName, String> {
    let host = match address.split_once("://") {
        Some(("https", host)) => host,
        Some(_) => return Err(format!("{address} has to start with https://")),
        None => address,
    };
    let host = host.strip_suffix('/').unwrap_or(host);
    host.parse().map_err(|error| format!("{error}"))
}

pub struct Around {
    pub state_dir: PathBuf,
    pub env: Env,
    /// Hears what is waited for.
    pub progress: fn(&str),
}

impl Around {
    fn server_runs(&self) -> Result<bool, Refused> {
        // There is no server where there is no folder, and none is made here.
        if !self.state_dir.is_dir() {
            return Ok(false);
        }
        Ok(is_owner_lock_held(&StateDir::new(&self.state_dir))?)
    }
}

/// Does what `command` says; the answer is for the terminal.
///
/// # Errors
/// What stood in the way.
pub async fn run(command: Command, around: &Around) -> Result<String, Refused> {
    let files = Files::of(&around.state_dir);
    match command {
        Command::Setup { host, token_file } => set_up(&files, around, host, &token_file).await,
        Command::Status => status(&files, around),
        Command::Remove => remove(&files, around).await,
    }
}

fn read_token(path: &Path) -> Result<String, Refused> {
    let mut text = String::new();
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(MAX_TOKEN_FILE).read_to_string(&mut text));
    read.map_err(|source| Refused::TokenFile {
        path: path.to_owned(),
        source,
    })?;
    let token = text.trim();
    check_token(token).ok_or_else(|| Refused::NotAToken(path.to_owned()))?;
    Ok(token.to_owned())
}

async fn set_up(
    files: &Files,
    around: &Around,
    host: HostName,
    token_file: &Path,
) -> Result<String, Refused> {
    let token = read_token(token_file)?;
    if let Some(chosen) = files.chosen()? {
        return Err(Refused::SetUpAlready(chosen.host));
    }
    let chosen = Chosen {
        host: host.to_string(),
        set_up_at: around.env.now().to_string(),
    };
    files.choose(&chosen, &token)?;
    let kept = format!(
        "talia keeps the run token for itself now; {} can be deleted.\n",
        token_file.display()
    );
    if !around.server_runs()? {
        return Ok(format!(
            "The tunnel {} opens when talia starts.\n{kept}",
            host.origin()
        ));
    }
    (around.progress)("Waiting for the tunnel ...");
    let told = wait(around, OPENS, || {
        let told = files.told().filter(|told| told.chosen == chosen)?;
        matches!(told.state, Word::Connected | Word::Failed).then_some(told)
    });
    match told.await {
        Some(Told {
            state: Word::Connected,
            ..
        }) => Ok(format!(
            "The tunnel is open: {}\n\
             Whoever opens it needs a pairing link: Settings > Connections makes one.\n{kept}",
            host.origin()
        )),
        Some(told) => Err(Refused::Failed(told.why.unwrap_or_default())),
        None => {
            let word = files
                .told()
                .map_or("it has not begun", |told| told.state.words());
            Err(Refused::Failed(format!(
                "After {} minutes {word}. `talia tunnel status` says how it goes on, and talia's \
                 log why.",
                OPENS.as_secs() / 60
            )))
        }
    }
}

async fn wait<T>(around: &Around, most: Duration, found: impl Fn() -> Option<T>) -> Option<T> {
    let clock = Arc::clone(&around.env.clock);
    let end = clock.monotonic() + most;
    loop {
        if let Some(found) = found() {
            return Some(found);
        }
        if clock.monotonic() >= end {
            return None;
        }
        clock.sleep(LOOK).await;
    }
}

impl Word {
    fn words(self) -> &'static str {
        match self {
            Self::Starting => "it is being opened",
            Self::Unrouted => {
                "cloudflared is connected, but at Cloudflare the tunnel has no public host name \
                 that leads to talia"
            }
            Self::Connected => "it is open",
            Self::Failed => "there is none",
        }
    }
}

fn status(files: &Files, around: &Around) -> Result<String, Refused> {
    let Some(chosen) = files.chosen()? else {
        return Ok("No tunnel is set up.\n".to_owned());
    };
    let address = format!("https://{}", chosen.host);
    if !around.server_runs()? {
        return Ok(format!(
            "{address}: talia does not run; the tunnel opens when it starts.\n"
        ));
    }
    let Some(told) = files.told().filter(|told| told.chosen == chosen) else {
        return Ok(format!(
            "{address}: talia has not taken it up. It may be a version without tunnels.\n"
        ));
    };
    let why = told.why.map_or_else(String::new, |why| format!("\n{why}"));
    Ok(format!(
        "{address}: {}, since {}.{why}\n",
        told.state.words(),
        told.since
    ))
}

async fn remove(files: &Files, around: &Around) -> Result<String, Refused> {
    // Also what a setup left that broke off, or a setting nobody can read.
    let chosen = files.chosen();
    if matches!(chosen, Ok(None)) && !files.token().exists() {
        return Ok("No tunnel is set up.\n".to_owned());
    }
    files.forget()?;
    if around.server_runs()? {
        let ended = wait(around, CLOSES, || files.told().is_none().then_some(()));
        if ended.await.is_none() {
            return Err(Refused::StillOpen(
                "The run token is forgotten, but talia still holds the tunnel open. Restart talia.",
            ));
        }
    } else {
        end_leftover(&around.state_dir, Arc::clone(&around.env.clock)).await;
    }
    let address = match chosen {
        Ok(Some(chosen)) => format!("https://{}", chosen.host),
        _ => "The address".to_owned(),
    };
    Ok(format!(
        "{address} no longer leads to talia, and the run token is forgotten.\n\
         The tunnel itself is still in your Cloudflare account; delete it there if you do not \
         need it.\n"
    ))
}
