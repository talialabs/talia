//! `server-runtime.json`: how other programs of this user find the running
//! server (upstream's `serverRuntimeState.ts`).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
use talia_app::ServerOptions;
use talia_prims::DateTimeUtc;

use crate::front;

const FILE: &str = "server-runtime.json";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeState<'a> {
    version: u8,
    pid: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    private_network_only: bool,
    port: u16,
    origin: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    dev_url: Option<&'a str>,
    started_at: String,
    /// The version the app is told (`server.getConfig` says the same).
    server_version: &'a str,
    /// talia's own, for `talia triage`: the commit this server's package was
    /// built from. `server_version` is the web app's.
    #[serde(skip_serializing_if = "Option::is_none")]
    talia_commit: Option<String>,
    owner_id: &'a str,
    /// talia's own, for `talia pair`: the https port of `--tailscale-serve`,
    /// whose route the server takes down when it stops.
    #[serde(skip_serializing_if = "Option::is_none")]
    tailscale_serve_port: Option<u16>,
    /// talia's own: `talia pair --tailscale` does not publish a server with a
    /// test session.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    test_session: bool,
}

/// Whether another server says there that it runs, and does. One that crashed left it behind.
pub fn is_anothers(state_dir: &Path) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Named {
        pid: u32,
        started_at: Option<String>,
    }
    let text = std::fs::read_to_string(state_dir.join(FILE)).unwrap_or_default();
    let Ok(named) = talia_json::from_str::<Named>(&text) else {
        return false;
    };
    let written = { named.started_at.as_deref() }.and_then(DateTimeUtc::parse);
    // In a container each server can have the same number.
    named.pid != std::process::id() && lives(named.pid, written)
}

/// Whether the process that wrote this at that time still runs. Its number may be another one's by
/// now, which then began later than that. To the second, as the system tells it.
fn lives(pid: u32, written: Option<DateTimeUtc>) -> bool {
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    let kind = ProcessRefreshKind::nothing().without_tasks();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
    let Some(process) = system.process(pid) else {
        return false;
    };
    let began = i64::try_from(process.start_time()).unwrap_or(0);
    let has_ended = matches!(
        process.status(),
        ProcessStatus::Zombie | ProcessStatus::Dead
    );
    !has_ended && written.is_none_or(|written| began <= written.millis() / 1000 + 2)
}

/// The published file. It is removed by [`Self::clear`], unless another
/// server has written its own since.
pub struct Published {
    path: PathBuf,
    owner_id: String,
}

impl Published {
    pub fn write(
        options: &ServerOptions,
        private_network_only: bool,
        tailscale_serve_port: Option<u16>,
        test_session: bool,
        dev_url: Option<&str>,
        started_at: String,
        owner_id: String,
    ) -> std::io::Result<Self> {
        // Upstream writes `host` only when it is not empty.
        let host = options.host.as_deref().filter(|host| !host.is_empty());
        let state = RuntimeState {
            version: 1,
            pid: std::process::id(),
            host,
            private_network_only,
            port: options.port,
            origin: front::origin(host, options.port),
            dev_url,
            started_at,
            server_version: talia_web::SERVER_VERSION,
            talia_commit: talia_triage::package_commit(),
            owner_id: &owner_id,
            tailscale_serve_port,
            test_session,
        };
        let path = options.state_dir.join(FILE);
        let text = talia_json::to_string(&state).map_err(std::io::Error::other)?;
        // Stays when this server has ended, for `talia service update`, which
        // must know whether somebody can have used it.
        write(&options.state_dir, "last-ready", &owner_id)?;
        write(&options.state_dir, FILE, &text)?;
        Ok(Self { path, owner_id })
    }

    pub fn clear(self) {
        if owner_of(&self.path).as_deref() == Some(self.owner_id.as_str())
            && let Err(error) = std::fs::remove_file(&self.path)
        {
            tracing::warn!(%error, "could not remove the runtime state");
        }
    }
}

/// Readable by its owner alone, and never seen half written.
fn write(folder: &Path, name: &str, text: &str) -> std::io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    writeln!(file, "{text}")?;
    file.persist(folder.join(name))?;
    Ok(())
}

fn owner_of(path: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Owner {
        #[serde(rename = "ownerId")]
        owner_id: String,
    }
    let text = std::fs::read_to_string(path).ok()?;
    talia_json::from_str::<Owner>(&text)
        .ok()
        .map(|owner| owner.owner_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `talia triage` reads the build under this name.
    #[test]
    fn the_build_is_written_as_triage_reads_it() {
        let state = RuntimeState {
            version: 1,
            pid: 1,
            host: None,
            private_network_only: false,
            port: 1,
            origin: String::new(),
            dev_url: None,
            started_at: String::new(),
            server_version: "0.1.17",
            talia_commit: Some("abc1234".to_owned()),
            owner_id: "",
            tailscale_serve_port: None,
            test_session: false,
        };
        let text = talia_json::to_string(&state).unwrap();
        assert!(text.contains(r#""taliaCommit":"abc1234""#), "{text}");
    }
}
