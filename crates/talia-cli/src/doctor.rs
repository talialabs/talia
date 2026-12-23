//! `talia doctor` (`cli/doctor.ts`): what is wrong with the data folder, and
//! its repair. What it changes is in `talia-store`'s `doctor.rs`. talia installs
//! no background service, so a server is stopped by whoever started it, and
//! prunes no old events yet, so the repair only rewrites the file.

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::Path;

use talia_prims::Clock;
use talia_store::{DoctorError, Inspection, LegacyOnly, StateDir, Unchecked, format_bytes};

use crate::Around;
use crate::failure::Failure;
use crate::server;
use crate::spec::Line;

/// `DATABASE_COMPACTION_RECOMMENDED_BYTES`.
const RECOMMENDED: i64 = 1 << 30;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Repair {
    Database,
    Legacy,
}

struct Offer {
    repair: Repair,
    title: &'static str,
    description: String,
    recommended: bool,
}

fn whole(bytes: i64) -> String {
    format_bytes(u64::try_from(bytes).unwrap_or(0))
}

fn offers(found: &Inspection) -> Vec<Offer> {
    let size = found.size;
    let shrinks = size.auto_vacuum == 2;
    let mut offers = Vec::new();
    if !shrinks || size.free_bytes != 0 {
        let returns = if shrinks {
            "Returns unused space to disk."
        } else {
            "Returns unused space to disk and turns on automatic shrinking."
        };
        offers.push(Offer {
            repair: Repair::Database,
            title: "Reclaim database space",
            description: format!(
                "{returns}\n  Rewrites the whole {} database, which can take more than an hour on \
                 a large database or slow disk.\n  Needs the server to be stopped and may need \
                 temporary disk space.",
                whole(size.database_bytes)
            ),
            recommended: !shrinks || size.free_bytes >= RECOMMENDED,
        });
    }
    let complete = found.legacy_only == Some(Ok(LegacyOnly::default()));
    if let Some(bytes) = found.legacy_bytes.filter(|_| complete) {
        offers.push(Offer {
            repair: Repair::Legacy,
            title: "Delete the database from before 0.1.0",
            description: format!(
                "Frees {}.\n  Warning: after this, a T3 Code version before 0.1.0 starts with no \
                 threads or settings, so you can no longer roll back. Old tool activity, plans and \
                 diffs exist only in this file and are lost.",
                format_bytes(bytes)
            ),
            recommended: false,
        });
    }
    offers
}

/// What an answer to "[Y/n]" or "[y/N]" says.
pub(crate) fn yes(answer: &str, default: bool) -> bool {
    match answer.trim().to_ascii_lowercase().as_str() {
        "" => default,
        answer => matches!(answer, "y" | "yes"),
    }
}

/// Asks in the terminal about one repair. No answer at all is a no.
fn ask(offer: &Offer) -> bool {
    let choices = if offer.recommended { "Y/n" } else { "y/N" };
    let mut out = std::io::stdout();
    let _ = write!(out, "\n{}? [{choices}] ", offer.title);
    let _ = out.flush();
    let mut answer = String::new();
    match std::io::stdin().lock().read_line(&mut answer) {
        Ok(0) | Err(_) => false,
        Ok(_) => yes(&answer, offer.recommended),
    }
}

/// `m:ss` since `started`.
fn elapsed(clock: &dyn Clock, started: i64) -> String {
    let seconds = (clock.now_millis() - started).max(0) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Why a repair was refused, with the server's process if one holds the data.
fn refused(error: &DoctorError, base_dir: &Path) -> Failure {
    match (error, server::running(base_dir)) {
        (DoctorError::InUse, Some(running)) => Failure::new(format!(
            "Stop talia server process {} before repairing the database.",
            running.pid
        )),
        _ => Failure::new(error.to_string()),
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, DoctorError> + Send + 'static,
    base_dir: &Path,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Failure::new(format!("The repair stopped: {error}")))?
        .map_err(|error| refused(&error, base_dir))
}

/// The server only logs a rejected settings file and runs on defaults.
fn report_settings(state: &StateDir) {
    let path = state.path().join("settings.json");
    if let Ok(Some(failure)) = talia_settings::file_failure(&path) {
        crate::print(&format!(
            "Settings file rejected: {}\n  talia is using default settings and cannot save \
             changes until this file is fixed:\n  {}",
            path.display(),
            failure.message.replace('\n', "\n  ")
        ));
    }
}

fn report(found: &Inspection) {
    crate::print(&format!(
        "Database: {}, {} reclaimable.",
        whole(found.size.database_bytes),
        whole(found.size.free_bytes)
    ));
    let Some(bytes) = found.legacy_bytes else {
        return;
    };
    crate::print(&format!(
        "Database from before 0.1.0: {}, kept for rolling back.",
        format_bytes(bytes)
    ));
    match found.legacy_only {
        Some(Err(Unchecked::Unreadable)) => crate::print(
            "  Could not check for missing projects or threads. Keep the old database.",
        ),
        Some(Err(Unchecked::NewFormat)) => crate::print(
            "  It holds threads of the new format, so it is not a database from before 0.1.0. \
             Keep it.",
        ),
        Some(Ok(only)) if only != LegacyOnly::default() => crate::print(&format!(
            "  The current database is missing legacy records. {only} Keep the old database for \
             recovery."
        )),
        _ => {}
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let state = StateDir::new(base_dir.join("userdata"));
    report_settings(&state);
    let found = {
        let state = state.clone();
        blocking(move || talia_store::inspect(&state), &base_dir).await?
    };
    report(&found);
    let offers = offers(&found);
    if offers.is_empty() {
        crate::print("Nothing to repair.");
        return Ok(());
    }
    for offer in &offers {
        let recommended = if offer.recommended {
            " (recommended)"
        } else {
            ""
        };
        crate::print(&format!(
            "\n{}{recommended}\n  {}",
            offer.title, offer.description
        ));
    }
    if line.switch("dry-run") {
        crate::print("\nDry run: nothing changed.");
        return Ok(());
    }
    let fix = line.switch("fix");
    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if !fix && !interactive {
        crate::print(
            "\nRun in a terminal to choose repairs, or pass --fix for the recommended ones.",
        );
        return Ok(());
    }
    let selected: Vec<Repair> = offers
        .iter()
        .filter(|offer| if fix { offer.recommended } else { ask(offer) })
        .map(|offer| offer.repair)
        .collect();
    if selected.is_empty() {
        crate::print(if fix {
            "No recommended repairs; nothing changed."
        } else {
            "No repairs selected; nothing changed."
        });
        return Ok(());
    }
    if selected.contains(&Repair::Database) {
        let clock = &*around.env.clock;
        let started = clock.now_millis();
        crate::print("\nReclaiming database space. Each step is shown as it starts.");
        crate::print(&format!(
            "  [{}] Rewriting the database file",
            elapsed(clock, started)
        ));
        let compacted = state.clone();
        blocking(move || talia_store::compact(&compacted), &base_dir).await?;
        let after = std::fs::metadata(state.database()).map_or(0, |file| file.len());
        crate::print(&format!(
            "Done in {}: {} -> {}.",
            elapsed(clock, started),
            whole(found.size.database_bytes),
            format_bytes(after)
        ));
    }
    if selected.contains(&Repair::Legacy) {
        let removed = state.clone();
        blocking(
            move || talia_store::remove_legacy_database(&removed),
            &base_dir,
        )
        .await?;
        crate::print("\nDeleted the database from before 0.1.0.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::yes;

    #[test]
    fn an_empty_answer_takes_the_default_and_only_yes_says_yes() {
        assert!(yes("\n", true));
        assert!(!yes("\n", false));
        assert!(yes(" Y \n", false));
        assert!(!yes("no\n", true));
        assert!(!yes("sure\n", true));
    }
}
