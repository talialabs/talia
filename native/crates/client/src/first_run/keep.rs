//! What is on the disk about the server on this computer: the record it writes of itself, and
//! what the app remembers of it.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::access::Extent;
use crate::store::Store;

/// `userdata/server-runtime.json`, as far as it is needed here.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub pid: u32,
    pub port: u16,
    pub origin: String,
    pub started_at: String,
    /// The https port it was started to be published at on the tailnet.
    #[serde(default)]
    pub tailscale_serve_port: Option<u16>,
}

/// The record of the server of this data folder. One that was killed leaves it: only asking the
/// server says whether it is there.
#[must_use]
pub fn record(base_dir: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(base_dir.join("userdata/server-runtime.json")).ok()?;
    serde_json::from_str(text.trim()).ok()
}

/// What the app remembers of the server on this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Marker {
    /// The server that is "this computer" among the saved ones.
    pub environment_id: Option<String>,
    /// Kept, so that the address stays the same.
    pub port: Option<u16>,
    /// The person had the server published on the tailnet at this https port: each one that the
    /// app starts is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub serve_port: Option<u16>,
    /// The process this app started, so that one that outlived an app that was killed is still
    /// the app's to stop.
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    /// The app that started it. While that one runs, no other stops the server.
    pub by: Option<u32>,
    /// The server the app has had a sign-in for. When that is gone, the person removed it: it
    /// is not signed in to again unless asked.
    pub signed_in: Option<String>,
    /// The program ([`program_now`]) that said that it cannot give a sign-in every scope. It is not
    /// asked again; another one is. No other failure is written down: it is tried again.
    pub no_every_scope: Option<String>,
    /// The session that the app went by when it last asked, by its id.
    pub goes_by: Option<String>,
    /// That one is bound to this device's key. It is not ended when another takes its place, but
    /// left to run out: the server would end every other session of the key with it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub by_key: bool,
    /// That sign-in, or one it took the place of, was made for less than the standard scopes by
    /// somebody: what is made in its place by itself gets those at most. None: never seen.
    pub less: Option<bool>,
    /// The sessions that another took the place of. Each is ended once the app goes by another.
    pub replaces: Vec<String>,
    /// The sessions that were made, until the app was seen to go by them. One that it never went by
    /// is ended: nobody has its token.
    pub made: Vec<Made>,
}

/// A session that a running app made and has not gone by yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub session: String,
    /// The app's process. While it runs, the session is its own to deal with.
    pub by: u32,
    /// The run of the computer that `by` is a process of: after a restart the number is another's.
    pub boot: Option<String>,
}

impl Made {
    /// One that this app makes.
    #[must_use]
    pub fn here(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            by: std::process::id(),
            boot: boot(),
        }
    }

    /// Whether the app that made it still runs.
    #[must_use]
    pub fn runs(&self) -> bool {
        self.boot == boot() && alive(self.by)
    }
}

impl Marker {
    fn file(store: &Store) -> PathBuf {
        store.folder().join("local-server.json")
    }

    /// Empty when there is none or it cannot be read.
    #[must_use]
    pub fn read(store: &Store) -> Self {
        let text = std::fs::read(Self::file(store)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// The sessions that are to be ended when the app goes by this one: those whose place was taken,
    /// and those that an app which is gone made and did not go over to.
    #[must_use]
    pub fn left_over(&self, own: &str) -> Vec<String> {
        let made = { self.made.iter() }
            .filter(|made| made.session != own && !made.runs())
            .map(|made| &made.session);
        let replaced = self.replaces.iter().filter(|session| *session != own);
        replaced.chain(made).cloned().collect()
    }

    /// `session` is to have another in its place.
    pub(super) fn is_replaced(&mut self, session: &str) {
        let runs_out = self.by_key && self.goes_by.as_deref() == Some(session);
        if !runs_out && !self.replaces.iter().any(|one| one == session) {
            self.replaces.push(session.to_owned());
        }
    }

    /// The app is connected with this session, which may do so much, and is bound to this device's
    /// key or not.
    pub fn went_by(&mut self, session: &str, extent: Extent, by_key: bool) {
        self.made.retain(|made| made.session != session);
        self.goes_by = Some(session.to_owned());
        self.by_key = by_key;
        self.less = Some(match extent {
            Extent::Less => true,
            Extent::Every => false,
            // It may be what was made in the place of one for less.
            Extent::Standard => self.less == Some(true),
        });
    }

    /// The sessions that this running app made and has not gone by.
    #[must_use]
    pub fn made_here(&self) -> Vec<String> {
        let ours = { self.made.iter() }.filter(|made| made.by == std::process::id() && made.runs());
        ours.map(|made| made.session.clone()).collect()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn write(&self, store: &Store) -> io::Result<()> {
        store.make_folder()?;
        let file = Self::file(store);
        let beside = file.with_extension(format!("json.new-{}", std::process::id()));
        let _ = std::fs::remove_file(&beside);
        let written = private(&beside).and_then(|mut open| {
            open.write_all(&serde_json::to_vec(self)?)?;
            open.sync_all()?;
            std::fs::rename(&beside, &file)
        });
        if written.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
        written
    }
}

/// What tells this program from another one at its place: another version is another file. None
/// when it cannot be looked at.
pub(super) fn program_now(program: &Path) -> Option<String> {
    let file = std::fs::metadata(program).ok()?;
    let changed = file.modified().ok()?;
    let changed = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
    let (size, changed) = (file.len(), changed.as_nanos());
    Some(format!("{} {size} {changed}", program.display()))
}

/// There is no safe call for it in the standard library.
pub(super) fn signal(signal: &str, pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg(signal)
        .arg(pid.to_string())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub(super) fn alive(pid: u32) -> bool {
    signal("-0", pid)
}

/// What tells this run of the computer from the one before. None where the system does not say.
fn boot() -> Option<String> {
    let said = if cfg!(target_os = "macos") {
        let asked = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.bootsessionuuid"])
            .output();
        String::from_utf8(asked.ok()?.stdout).ok()?
    } else {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?
    };
    let said = said.trim();
    (!said.is_empty()).then(|| said.to_owned())
}

/// A new file that only its owner can read.
pub(super) fn private(file: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)
}

/// Whether the app looks after a server on this computer: it has no server yet, or one of its
/// servers is the one on this computer. Another that was removed stays removed.
#[must_use]
pub fn wanted(store: &Store) -> bool {
    let machines = store.machines();
    let local = Marker::read(store).environment_id;
    machines.is_empty() || { machines.iter() }
        .any(|one| Some(&one.environment_id) == local.as_ref())
}
