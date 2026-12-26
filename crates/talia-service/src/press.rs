//! SECURITY: `talia service finish-update <id>`: the last part of an update that
//! somebody pressed for in a client. The server cannot do it, because it ends
//! on the way; systemd or launchd runs this outside the service, from the
//! version before, whose folder stays (`Manager::hand_over`).
//!
//! It fetches nothing and is told nothing but the id. What it installs is the
//! release that the server has fetched and checked (`waiting.rs`), by the same
//! steps as `talia update` ([`Service::update_under`]), under the same lock.
//!
//! **When this is killed, or cannot do a step**, whoever runs it starts it
//! again, five times in all, and it goes on from its journal:
//! - before the first change: from the start. The old version runs all the time.
//! - after it: the version that is installed is started if it was not, and looked
//!   after. When that does not start, the version from before comes back.
//! - on the way back: the way back is walked again.
//!
//! It goes on only while the installed version is one of the two. After the last
//! try the service is started with whatever is installed then. When the machine
//! goes down in between, the service starts with the machine, and nobody goes
//! back by itself: `talia service status` names the version, and the versions
//! stay on the disk.

use std::time::Duration;

use crate::command::{self, Lock};
use crate::journal::{self, Journal, Status};
use crate::manager::Manager;
use crate::update::Underway;
use crate::{Around, Refused, Service, one_line, release, waiting};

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

const NOTHING: &str = "There is nothing to finish.\n";

/// An error only when it is to be started again.
pub(crate) async fn finish(id: &str, around: &Around) -> Result<String, Refused> {
    let manager = Manager::reach(around).await.map_err(|why| why.why)?;
    let service = Service::new(around, manager).await;
    if service.installed()?.is_none() {
        // Removed meanwhile, which is what somebody wanted.
        return Ok(format!("{}\n", service.not_installed()));
    }
    let options = service.may_update()?;
    let path = journal::path(&options.base_dir);
    let read = || journal::read(&path).filter(|record| record.id == id && record.status.is_open());
    let Some(record) = read() else {
        return Ok(NOTHING.to_owned());
    };
    let patience = if record.begun.is_none() { 20 } else { COPYING };
    let taken = lock(around, patience).await;
    // Whoever had the lock can have been another one of this.
    let Some(record) = read() else {
        return Ok(NOTHING.to_owned());
    };
    let is_untried = record.status == Status::Pending && record.tries == 0;
    let journal = Journal::new(path.clone(), record.clone(), around.progress);
    let nothing = |why: Refused| {
        journal.note(Status::Failed, Some(why.0.clone()));
        Ok(format!("{why}\nNothing was changed.\n"))
    };
    let lock = match taken {
        Ok(lock) => lock,
        Err(why) if is_untried => return nothing(why),
        Err(why) => return Err(why),
    };
    let is_last = journal.begins();

    let installed = around.installed_folder();
    let version = installed.as_ref().and_then(|now| around.release_in(now));
    let has_it = version.as_ref() == Some(&record.release);
    if let Some(begun) = &record.begun {
        if !has_it && installed.as_ref() != Some(&begun.before) {
            let why = "Another version was installed before the update was done, and stays.";
            journal.note(Status::Failed, Some(why.to_owned()));
            return Ok(format!("{why}\n"));
        }
    } else if version.is_none_or(|now| release::compare(&record.release, &now).is_le()) {
        return nothing(Refused(format!(
            "talia {} is not newer than the installed version.",
            record.release
        )));
    }

    if record.status == Status::GoingBack {
        let done = service.back_under(&lock, &journal).await;
        return match done {
            Ok(()) => Ok("The version before runs again.\n".to_owned()),
            Err(why) => again(&service, &journal, why, is_last).await,
        };
    }
    let package = match installed.filter(|_| has_it) {
        Some(installed) => Ok(installed),
        None => match waiting::there(around).filter(|there| there.version == record.release) {
            Some(release) => waiting::package(around, &release).await,
            None => Err(Refused(format!(
                "talia {} does not wait any more.",
                record.release
            ))),
        },
    };
    let package = match package {
        Ok(package) => package,
        Err(why) => {
            forget(around, &lock);
            return nothing(why);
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
    let record = journal.record();
    if record.status == Status::Committed {
        forget(around, &lock);
    }
    let Err(why) = done else {
        return done;
    };
    let before = record.begun.map(|begun| begun.before);
    let is_changed = before.is_some() && around.installed_folder() != before;
    match record.status {
        Status::GoingBack => again(&service, journal, why, is_last).await,
        // Nobody knows yet whether the new version runs. If it does, it says so
        // itself; launchd would start this again for ever.
        Status::Installed | Status::Begun if is_changed => {
            if !is_last {
                return Err(why);
            }
            let state = service.manager.state().await?;
            if !state.is_up() {
                service.manager.restart().await?;
            } else if around.by_hand.is_some() && Service::running_folder(&state) == before {
                // It was installed before the press, and nothing has begun.
                journal.note(Status::Failed, Some(why.0.clone()));
            }
            Ok(format!("{why}\n"))
        }
        Status::Pending | Status::Begun | Status::Installed => {
            journal.note(Status::Failed, Some(why.0.clone()));
            Ok(format!("{why}\n"))
        }
        _ => Ok(format!("{}\n", one_line(&why.0))),
    }
}

/// After a way back that is not at its end: to be started again, or what is left
/// to do when that was the last time.
async fn again(
    service: &Service<'_>,
    journal: &Journal,
    why: Refused,
    is_last: bool,
) -> Result<String, Refused> {
    if !is_last {
        return Err(why);
    }
    let why = format!(
        "{why}\nThat was tried {} times. Then talia was started as it is installed.",
        journal::TRIES
    );
    // Before it starts, which then tells its clients.
    journal.note(Status::Failed, Some(why.clone()));
    service.manager.restart().await?;
    Ok(format!("{why}\n"))
}

fn forget(around: &Around, lock: &Lock) {
    if let Err(error) = waiting::remove(around, lock) {
        (around.progress)(&format!("Could not remove the package: {error}"));
    }
}
