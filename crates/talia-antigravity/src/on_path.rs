//! What an `agy` on PATH is (`probeExternalVersion` and `resolvePath` of
//! `AntigravityInstallation.ts`).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use talia_acp::regex;
use talia_claude_cli::Command;
use talia_prims::{Clock, clock};

use crate::launch::Instance;
use crate::managed::Probed;
use crate::version;

/// How long one question may take.
pub const PROBE: Duration = Duration::from_secs(5);

/// `parseAntigravityCliVersion`: the whole answer is the version.
#[must_use]
pub fn cli_version(output: &str) -> Option<&str> {
    regex!(
        VERSION,
        r"^(?:v|agy_acp_server_)?([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)$"
    );
    let found = VERSION.captures(talia_prims::js::trim(output))?;
    Some(found.get(1)?.as_str())
}

/// What the program printed, if it ended well in time.
async fn answer(command: Command, clock: &dyn Clock) -> Option<String> {
    let output = tokio::process::Command::new(&command.program)
        .args(&command.args)
        .env_clear()
        .envs(&command.env)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = clock::timeout(clock, PROBE, output).await?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Instance {
    async fn ask(&self, program: &Path, clock: &dyn Clock) -> Probed {
        let question = self.version_command(program);
        let Some(said) = answer(question.clone(), clock).await else {
            return Probed::Unknown;
        };
        let Some(version) = cli_version(&said) else {
            return Probed::Unknown;
        };
        let new_enough = version::is_at_least(version::parse(version), version::OPEN_MODEL_ACCESS);
        let mut question = question;
        question.args = vec!["acp".to_owned(), "--help".to_owned()];
        // A release from before `acp --help` fails here and is too old.
        match (answer(question, clock).await.is_some(), new_enough) {
            (true, true) => Probed::Serves,
            (false, true) => Probed::Unknown,
            (_, false) => Probed::TooOld,
        }
    }

    /// Asks the `agy`s on PATH what they are, in order and up to the first that
    /// serves, so that [`Instance::executable`] can choose. An answer is kept
    /// until the file changes; one that did not say is asked `again` only when
    /// wished, as asking may take seconds.
    pub async fn probe_path(&self, again: bool) {
        let Some((runtimes, clock)) = self.probing() else {
            return;
        };
        for program in self.candidates() {
            let probed = match runtimes.noted(&program) {
                Some(Probed::Unknown) if again => None,
                known => known,
            };
            let probed = match probed {
                Some(probed) => probed,
                None => {
                    let probed = self.ask(&program, clock).await;
                    runtimes.note(&program, probed);
                    probed
                }
            };
            if probed == Probed::Serves {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_answer_is_a_version() {
        assert_eq!(cli_version("1.6.1\n"), Some("1.6.1"));
        assert_eq!(cli_version("v1.5.1-rc.1"), Some("1.5.1-rc.1"));
        assert_eq!(cli_version("agy_acp_server_1.5.30"), Some("1.5.30"));
        assert_eq!(cli_version("agy 1.6.1"), None);
        assert_eq!(cli_version("1.6"), None);
    }
}
