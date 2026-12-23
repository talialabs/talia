//! SECURITY: `talia service finish-update <id>`: the last part of an update that
//! somebody pressed for in a client. The server cannot do it, because it ends
//! on the way; systemd or launchd runs this outside the service, from the
//! version before, whose folder stays (`Manager::hand_over`).
//!
//! It fetches nothing and is told nothing but the id. What it installs is the
//! release that the server has fetched and checked (`waiting.rs`), by the same
//! steps as `talia update` ([`Service::update_under`]), under the same lock.
//!
//! **When this is killed**, whoever runs it starts it again, and it goes on from
//! its journal:
//! - before the first change: from the start. The old version runs all the time.
//! - after it: the version that is installed is started if it was not, and looked
//!   after. When that does not start, the version from before comes back.
//! - on the way back: the way back is walked again.
//!
//! When it is killed five times, systemd starts the service with whatever is
//! installed then. When the machine goes down in between, the service starts
//! with the machine, and nobody goes back by itself: `talia service status`
//! names the version, and the versions stay on the disk.

use std::time::Duration;

use crate::command::{self, Lock};
use crate::journal::{self, Journal, Status};
use crate::manager::Manager;
use crate::update::Underway;
use crate::{Around, Refused, Service, one_line, waiting};

/// What a talia is called with to do this.
pub(crate) const COMMAND: &str = "finish-update";

const LOOK: Duration = Duration::from_millis(500);
/// A copy of a package that somebody who was killed has begun goes on, and has
/// the lock.
const COPYING: u32 = 15 * 60 * 2;

async fn lock(around: &Around, patience: u32) -> Result<Lock, Refused> {
    let mut left = patience;
    loop {
        match command::lock(around) {
            Err(_) if left > 0 => left -= 1,
            taken => return taken,
        }
        around.clock.sleep(LOOK).await;
    }
}

/// An error only when it is to be started again.
pub(crate) async fn finish(id: &str, around: &Around) -> Result<String, Refused> {
    let manager = Manager::reach(around).await.map_err(|why| why.why)?;
    let service = Service::new(around, manager).await;
    let options = service.may_update()?;
    let path = journal::path(&options.base_dir);
    let is_open = |status| matches!(status, Status::Pending | Status::Begun | Status::Installed);
    let record = journal::read(&path).filter(|record| record.id == id);
    let Some(record) =
        record.filter(|record| is_open(record.status) || record.status == Status::RolledBack)
    else {
        return Ok("There is nothing to finish.\n".to_owned());
    };
    let journal = Journal::new(path, record.clone(), around.progress);
    let is_first = record.begun.is_none();
    let lock = match lock(around, if is_first { 20 } else { COPYING }).await {
        Ok(lock) => lock,
        Err(why) if is_first => {
            journal.note(Status::Failed, Some(why.0));
            return Ok("Nothing was changed.\n".to_owned());
        }
        Err(why) => return Err(why),
    };
    if record.status == Status::RolledBack {
        return Ok(match service.back_under(&lock, &journal).await {
            Ok(()) => "The version before runs again.\n".to_owned(),
            Err(why) => format!("{why}\n"),
        });
    }
    let release = waiting::there(around).filter(|there| there.version == record.release);
    let package = release
        .ok_or_else(|| Refused(format!("talia {} does not wait any more.", record.release)))
        .and_then(|release| waiting::package(around, &release));
    let package = match package {
        Ok(package) => package,
        // It is installed, so the folder of the versions has it, too.
        Err(_) if record.status == Status::Installed => {
            let installed = around.installed_folder();
            installed.ok_or_else(|| Refused("The installed version is gone.".to_owned()))?
        }
        Err(why) => {
            journal.note(Status::Failed, Some(why.0));
            return Ok("Nothing was changed.\n".to_owned());
        }
    };
    let underway = Underway {
        journal: Some(journal),
        ..Underway::default()
    };
    let done = service.update_under(&lock, &package, &underway).await;
    let Some(journal) = &underway.journal else {
        return done;
    };
    match (done, journal.record().status) {
        (Ok(said), status) => {
            if status == Status::Committed {
                forget(around, &lock);
            }
            Ok(said)
        }
        (Err(why), Status::Pending | Status::Begun) => {
            journal.note(Status::Failed, Some(why.0.clone()));
            Ok(format!("{why}\n"))
        }
        // Nobody knows yet whether the new version runs.
        (Err(why), Status::Installed) => Err(why),
        (Err(why), status) => {
            if status == Status::Committed {
                forget(around, &lock);
            }
            Ok(format!("{}\n", one_line(&why.0)))
        }
    }
}

fn forget(around: &Around, lock: &Lock) {
    if let Err(error) = waiting::remove(around, lock) {
        (around.progress)(&format!("Could not remove the package: {error}"));
    }
}
