//! How far an update by a press is, in a file with the server's data. The
//! program that does it (`press.rs`) is outside the service: it writes this, and
//! reads it when it was killed and is started again. The servers before and
//! after the update read it to tell the clients (upstream: the launcher's state,
//! `cloud/serviceProtocol.ts`).

use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::by_hand::ByHand;
use crate::{Refused, server};

const NAME: &str = "self-update.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Status {
    /// Asked for. Nothing is changed.
    Pending,
    /// The installed version is about to change, or has.
    Begun,
    /// It has, and the service is about to start it.
    Installed,
    /// The new version was ready.
    Committed,
    /// The new version did not start, and the one before is being put back.
    GoingBack,
    /// The one before is back. Nothing is left to do.
    RolledBack,
    /// It ended, and the version before was not stopped, or could not be
    /// started again: the reason says which.
    Failed,
}

impl Status {
    /// Somebody has to go on with it.
    pub(crate) fn is_open(self) -> bool {
        !matches!(self, Self::Committed | Self::RolledBack | Self::Failed)
    }
}

/// How often the program outside is started for one update: what systemd is
/// told, and what is counted here, because launchd does not count.
pub(crate) const TRIES: u32 = 5;

/// What somebody who goes on has to know of the time before the change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Begun {
    /// The folder of the version to go back to.
    pub before: PathBuf,
    /// The last migration that the database had.
    pub migration: Option<u32>,
    /// The copies of the database there were.
    pub copies: Vec<PathBuf>,
    /// [`server::last_ready`].
    pub last_ready: [Option<String>; 2],
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub id: String,
    /// What the servers before and after say as `serverVersion`.
    pub from_version: String,
    pub target_version: String,
    /// The version of talia that ran before, and the one that is installed.
    pub from_release: String,
    pub release: String,
    pub status: Status,
    /// How often the program outside has begun with it.
    #[serde(default)]
    pub tries: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub begun: Option<Begun>,
    /// The server that is replaced, when no service manager runs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<ByHand>,
}

impl Record {
    /// `ServerSelfUpdateOutcome`, for a server of version `own` that is ready.
    /// None: it is not over.
    pub(crate) fn outcome(&self, own: Option<&str>) -> Option<Value> {
        let why = self.reason.clone().unwrap_or_default();
        let (status, reason) = match self.status {
            // The program outside waits for this server and has not seen it yet.
            Status::Installed if own == Some(&self.release) => ("committed", None),
            Status::Pending | Status::Begun | Status::Installed => return None,
            Status::Committed => ("committed", None),
            // It can have ended on the way, with the new version still there.
            Status::GoingBack | Status::RolledBack if own == Some(&self.from_release) => (
                "rolled-back",
                Some(format!("{why}\nThe version before runs again.")),
            ),
            Status::GoingBack | Status::RolledBack => {
                let own = own.unwrap_or("of another version");
                ("failed", Some(format!("{why}\nNow talia {own} runs.")))
            }
            Status::Failed => ("failed", Some(why)),
        };
        let mut outcome = json!({
            "id": self.id,
            "fromVersion": self.from_version,
            "targetVersion": self.target_version,
            "status": status,
        });
        if let Some(reason) = reason {
            outcome["reason"] = json!(reason);
        }
        Some(outcome)
    }
}

pub(crate) fn path(base_dir: &Path) -> PathBuf {
    server::state(base_dir).path().join(NAME)
}

pub(crate) fn read(path: &Path) -> Option<Record> {
    talia_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Never seen half written, also not after a power cut.
pub(crate) fn write(path: &Path, record: &Record) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    let text = talia_json::to_string(record).map_err(std::io::Error::other)?;
    let mut file = tempfile::Builder::new()
        .prefix(".self-update-")
        .tempfile_in(folder)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    std::fs::File::open(folder)?.sync_all()
}

/// The record of the update that this program does.
pub(crate) struct Journal {
    path: PathBuf,
    record: RefCell<Record>,
    progress: fn(&str),
}

impl Journal {
    pub(crate) fn new(path: PathBuf, record: Record, progress: fn(&str)) -> Self {
        Self {
            path,
            progress,
            record: RefCell::new(record),
        }
    }

    pub(crate) fn record(&self) -> Record {
        self.record.borrow().clone()
    }

    /// What was noted by a program that did this before and was killed.
    pub(crate) fn begun(&self) -> Option<Begun> {
        self.record.borrow().begun.clone()
    }

    fn change(&self, change: impl FnOnce(&mut Record)) -> std::io::Result<()> {
        let mut record = self.record.borrow_mut();
        change(&mut record);
        write(&self.path, &record)
    }

    /// One more begins with it. Gives whether it is the last one.
    pub(crate) fn begins(&self) -> bool {
        if let Err(error) = self.change(|record| record.tries += 1) {
            self.could_not(&error);
        }
        self.record.borrow().tries >= TRIES
    }

    fn could_not(&self, error: &std::io::Error) {
        (self.progress)(&format!("Could not write {}: {error}", self.path.display()));
    }

    /// Before the first change. Whoever cannot note it may not begin.
    pub(crate) fn begin(&self, begun: Begun) -> Result<(), Refused> {
        let noted = self.change(|record| {
            record.status = Status::Begun;
            record.begun = Some(begun);
        });
        noted.map_err(|error| {
            Refused(format!(
                "Could not write {}: {error}. Nothing was changed.",
                self.path.display()
            ))
        })
    }

    /// From here on somebody else than this program can end the update, so what
    /// cannot be written does not stop it: the servers then say less.
    pub(crate) fn note(&self, status: Status, reason: Option<String>) {
        let noted = self.change(|record| {
            record.status = status;
            record.reason = reason;
        });
        if let Err(error) = noted {
            self.could_not(&error);
        }
    }
}
