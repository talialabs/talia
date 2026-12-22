//! The command with which `codex` asks the server for the token of an account
//! that the server keeps, and the two lines that go over the socket between them
//! (`CodexManagedTokenProtocol.ts`, `managedChatGptToken.ts`).
//!
//! `codex` runs it (its `auth.command`) each time it needs a token, and takes
//! what it prints for the token. So it prints that and nothing else. Neither the
//! arguments nor what it says of an error hold anything secret.

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use talia_model::ProviderInstanceId;
use talia_prims::clock::timeout;
use talia_prims::{Clock, SystemClock};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

/// The first argument with which this program is that command.
pub const COMMAND: &str = "__managed-chatgpt-token";
/// For the whole of it: a renewal that waits for its turn, and OpenAI.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(80);
pub(super) const MOST_ASKED: usize = 1024;
/// A longer answer is none: a token is never cut.
pub(super) const MOST_ANSWERED: usize = 64 * 1024;

const FAILED: &str = "Could not access the managed ChatGPT connection. Reconnect in T3 Code.";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    version: u8,
    pub instance_id: ProviderInstanceId,
    pub environment_id: String,
    /// Of the sign-in that `codex` was started with
    /// ([`Credentials::key`](super::Credentials::key)).
    pub profile_key: String,
}

impl Request {
    pub fn is_valid(&self) -> bool {
        let is_hex = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        self.version == 1
            && !self.environment_id.is_empty()
            && self.profile_key.len() == 64
            && self.profile_key.bytes().all(is_hex)
    }
}

/// It has no `Debug`, for what it holds.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Answer {
    pub token: String,
}

/// The one line that the other side sends, if that is what it sends.
pub(super) async fn read<T: DeserializeOwned>(
    from: &mut (impl AsyncRead + Unpin),
    most: usize,
) -> Option<T> {
    let (mut line, mut chunk) = (Vec::new(), [0; 4096]);
    loop {
        let read = from.read(&mut chunk).await.ok()?;
        if read == 0 || line.len() + read > most {
            return None;
        }
        line.extend_from_slice(&chunk[..read]);
        if let Some(end) = line.iter().position(|byte| *byte == b'\n') {
            let is_all = end + 1 == line.len();
            return serde_json::from_slice(&line).ok().filter(|_| is_all);
        }
    }
}

/// `value` as a line, unless it is too long.
pub(super) fn line(value: &impl Serialize, most: usize) -> Option<String> {
    let line = format!("{}\n", talia_json::to_string(value).ok()?);
    (line.len() <= most).then_some(line)
}

/// The arguments of the command for one sign-in.
pub(crate) fn arguments(
    endpoint: &str,
    instance: &ProviderInstanceId,
    environment: &str,
    key: &str,
) -> Vec<String> {
    [COMMAND, endpoint, instance.as_str(), environment, key]
        .map(str::to_owned)
        .into()
}

/// Asks the server for the token. `args` are those after [`COMMAND`].
pub async fn ask(args: &[String], clock: &dyn Clock) -> Option<String> {
    let [endpoint, instance, environment, key] = args else {
        return None;
    };
    let request = Request {
        version: 1,
        instance_id: ProviderInstanceId::try_from(instance.clone()).ok()?,
        environment_id: environment.clone(),
        profile_key: key.clone(),
    };
    let request = Some(request).filter(Request::is_valid)?;
    let answer = async {
        let mut server = UnixStream::connect(endpoint).await.ok()?;
        let request = line(&request, MOST_ASKED)?;
        server.write_all(request.as_bytes()).await.ok()?;
        read::<Answer>(&mut server, MOST_ANSWERED).await
    };
    let answer = timeout(clock, COMMAND_TIMEOUT, answer).await??;
    Some(answer.token).filter(|token| !token.is_empty())
}

/// All that the program does as this command.
pub fn run(args: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let args: Result<Vec<String>, _> = args.map(std::ffi::OsString::into_string).collect();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let token = match (args, runtime) {
        (Ok(args), Ok(runtime)) => runtime.block_on(ask(&args, &SystemClock::new())),
        _ => None,
    };
    let mut to_codex = std::io::stdout();
    let is_told = token.is_some_and(|token| {
        let written = to_codex.write_all(token.as_bytes());
        written.and_then(|()| to_codex.flush()).is_ok()
    });
    if is_told {
        return ExitCode::SUCCESS;
    }
    let _ = writeln!(std::io::stderr(), "{FAILED}");
    ExitCode::FAILURE
}
