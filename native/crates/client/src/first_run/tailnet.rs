//! Tailscale HTTPS for the server on this computer: `talia service tailscale`, which looks at what
//! stands in the way and changes the installed service. The server has no call for it, so that no
//! device that is paired with it can open the computer to others.

use std::time::Duration;

use serde::Deserialize;

use super::{Local, shown_lines};

/// The program gives up on `tailscale` long before.
const LOOK_PATIENCE: Duration = Duration::from_secs(60);

/// Who starts the server on this computer, and so whose the switch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Starts {
    /// This app.
    App,
    /// `talia service`.
    Service,
    /// Somebody in a terminal, or another copy of the app.
    ByHand,
}

/// What the program says. The words are for a person.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Look {
    /// The administrator's policy does not allow it.
    pub managed: Option<String>,
    /// Why it cannot be published at this port.
    pub refused: Option<String>,
    /// Where it would be.
    pub address: Option<String>,
    /// What of a program that does not run would be replaced.
    pub replaces: Option<String>,
    /// What a change does to lines of somebody's own in the service's file.
    pub rewrites: Option<String>,
}

/// The server's note of what it published, until that was taken down.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    serve_port: u16,
}

impl Local {
    /// The https port of a route that a server of this data folder set and did not take down yet.
    #[must_use]
    pub fn left_on_tailnet(&self) -> Option<u16> {
        let note = self.base_dir.join("userdata/tailscale-serve.json");
        let note: Note = serde_json::from_str(&std::fs::read_to_string(note).ok()?).ok()?;
        Some(note.serve_port)
    }

    /// Whether the server may be published at this https port, and where; without a port only
    /// whether the administrator lets it be, for which `tailscale` is not run. It takes a while.
    ///
    /// # Errors
    /// With words for a person.
    pub fn look_at_tailnet(&self, port: Option<u16>) -> Result<Look, String> {
        let port = port.map(|port| port.to_string());
        let words: Vec<&str> = { port.iter() }
            .flat_map(|port| ["--port", port.as_str()])
            .collect();
        let said = self.ask_about_tailnet(&words, Some(LOOK_PATIENCE))?;
        serde_json::from_str(said.trim())
            .map_err(|error| format!("talia's program answered something else: {error}"))
    }

    /// Has the installed service published at this port, or not any more, and starts it again. It
    /// takes a while.
    ///
    /// # Errors
    /// With words for a person. The service then runs as it did, or they say otherwise.
    pub fn publish_service(&self, port: Option<u16>) -> Result<(), String> {
        let port = port.map(|port| port.to_string());
        let words = match &port {
            Some(port) => vec!["on", "--port", port],
            None => vec!["off"],
        };
        // Its waits have their own ends, and half of it must not be left.
        self.ask_about_tailnet(&words, None).map(|_| ())
    }

    fn ask_about_tailnet(
        &self,
        words: &[&str],
        patience: Option<Duration>,
    ) -> Result<String, String> {
        let Some(program) = &self.program else {
            return Err("The program of talia's server was not found beside the app.".to_owned());
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        let mut command = self.command(program);
        command.args(["service", "tailscale"]).args(words);
        command.arg("--base-dir").arg(&self.base_dir);
        command.kill_on_drop(true);
        let printed = runtime.block_on(async {
            match patience {
                Some(patience) => tokio::time::timeout(patience, command.output()).await,
                None => Ok(command.output().await),
            }
        });
        let printed = printed
            .map_err(|_| "talia's program did not answer.".to_owned())?
            .map_err(|error| format!("talia's program could not be run: {error}"))?;
        if printed.status.success() {
            return Ok(String::from_utf8_lossy(&printed.stdout).into_owned());
        }
        let why = shown_lines(String::from_utf8_lossy(&printed.stderr).lines());
        Err(match why.is_empty() {
            true => format!("talia's program ended with {}.", printed.status),
            false => why.join(" "),
        })
    }
}
