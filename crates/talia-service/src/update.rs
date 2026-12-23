//! `talia service update <package>`: a package that `scripts/package.sh` made,
//! installed and run by the service. When it does not start, the version from
//! before runs again.
//!
//! Upstream's `t3 update` fetches a release, tries it on and goes back when it
//! fails (`cli/update.ts`, `cli/serviceLauncher.ts`). talia has no releases to
//! fetch yet. What is installed and removed is up to `scripts/install`, which
//! this program has inside.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::manager::run;
use crate::server;
use crate::{
    APP, Answer, Install, LAST_MIGRATION, Refused, Service, Started, indented, one_line, shown,
};

const INSTALLER: &str = include_str!("../../../scripts/install");
/// A package is a few hundred megabytes, copied and then read twice.
const COPYING: Duration = Duration::from_secs(15 * 60);
/// For a program that only prints something.
const PRINTING: Duration = Duration::from_secs(30);
/// How often a new version is looked at, twice a second: half an hour, which is
/// what upstream gives one that changes a large database.
const PATIENCE: u32 = 60 * 60;

/// What a change of a database takes by upstream's one measurement of a
/// database that is larger than the memory, for each GiB (`servicePreflight.ts`).
const SECONDS_PER_GIB: u64 = 36;
/// From this size on upstream refuses an update that somebody has to wait for.
const VERY_LARGE: u64 = 32 << 30;

struct Change {
    said: String,
    /// This may stop waiting before it is done.
    may_outlast: bool,
}

/// What to know before a database of this size is changed. None: it is quick.
fn change_of(bytes: u64) -> Option<Change> {
    let minutes = (bytes.div_ceil(1 << 20) * SECONDS_PER_GIB).div_ceil(60 << 10);
    if bytes < 1 << 30 {
        return None;
    }
    let may_outlast = bytes > VERY_LARGE;
    let size = talia_store::format_bytes(bytes);
    let more = if may_outlast {
        " This waits half an hour for it. After that the change goes on by itself, but if the new \
         version then fails, nobody goes back to the one before."
    } else {
        ""
    };
    Some(Change {
        said: format!(
            "The new version changes the database before it starts. With {size} that can take \
             {minutes} minute{} or more, on a slow disk much more, and talia cannot be reached \
             meanwhile.{more}",
            if minutes == 1 { "" } else { "s" }
        ),
        may_outlast,
    })
}

impl Service<'_> {
    fn version_in(&self, folder: &Path) -> String {
        one_line(&(self.around.version_of)(&folder.join("talia")))
    }

    /// The folder of the version in use, links resolved.
    fn installed_folder(&self) -> Option<PathBuf> {
        self.around.home.join(APP).canonicalize().ok()
    }

    /// Makes the version in `folder` the installed one. Gives what is worth
    /// telling of that.
    async fn take(&self, folder: &Path) -> Result<String, Refused> {
        let failed =
            |error: std::io::Error| Refused(format!("Could not write the installer: {error}"));
        let mut script = tempfile::NamedTempFile::new().map_err(failed)?;
        script.write_all(INSTALLER.as_bytes()).map_err(failed)?;
        let text = |path: &Path| {
            path.to_str().map(str::to_owned).ok_or_else(|| {
                Refused(format!(
                    "{} has a name that is no text, which this cannot install.",
                    path.display()
                ))
            })
        };
        let (script, folder, home) = (
            text(script.path())?,
            text(folder)?,
            text(&self.around.home)?,
        );
        let arguments = ["-I", &script, &folder, "--home", &home];
        let Some(ran) = run(self.around, "python3", &arguments, COPYING).await? else {
            return Err(Refused(
                "Installing a package needs python3, and this machine has none.".to_owned(),
            ));
        };
        if !ran.ok {
            return Err(Refused(ran.complained));
        }
        let telling = |line: &&str| {
            ["Note: ", "Kept ", "Removed "]
                .iter()
                .any(|start| line.starts_with(start))
        };
        let lines = ran.said.lines().filter(telling);
        Ok(lines.map(|line| format!("{line}\n")).collect())
    }

    /// Refuses a package without the web app that the service serves: the
    /// package is made without the redesigned one.
    fn check_web_app(&self, options: &Install, package: &Path) -> Result<(), Refused> {
        let app = self.around.home.join(APP);
        let Some(folder) = &options.static_dir else {
            return Ok(());
        };
        let Ok(inside) = folder.strip_prefix(&app) else {
            return Ok(());
        };
        if package.join(inside).join("index.html").is_file() {
            return Ok(());
        }
        let home = &self.around.home;
        Err(Refused(format!(
            "The service serves the web app in {}, and this package has no {}. To keep the one you \
             have, copy it into the package, then run this again:\n\n    cp -R {} {}\n\nNothing \
             was changed.",
            folder.display(),
            inside.display(),
            shown(home, folder),
            shown(home, &package.join(inside))
        )))
    }

    /// Refuses, before anything stops, a package that cannot go on with this
    /// database, and one that has to migrate it with no room for the copy.
    async fn check_database(
        &self,
        options: &Install,
        package: &Path,
        has: Option<u32>,
    ) -> Result<(), Refused> {
        let Some(has) = has else {
            return Ok(());
        };
        let program = package.join("talia");
        let Some(program) = program.to_str() else {
            return Ok(());
        };
        // One from before that would take these words for something else.
        let help = run(self.around, program, &["--help"], PRINTING).await?;
        if !help.is_some_and(|help| help.ok && help.said.contains("talia service")) {
            return Ok(());
        }
        let ran = run(self.around, program, &LAST_MIGRATION, PRINTING).await?;
        let brings = ran.filter(|ran| ran.ok);
        let Some(brings) = brings.and_then(|ran| ran.said.trim().parse::<u32>().ok()) else {
            return Ok(());
        };
        if brings < has {
            return Err(Refused(format!(
                "{} is older than your data and cannot read it: the database is at migration \
                 {has}, and that version knows {brings}. \"How to go back\" in docs/running.md says \
                 how to get an older database. Nothing was changed.",
                self.version_in(package)
            )));
        }
        if brings > has {
            let state = server::state(&options.base_dir);
            talia_store::check_room_for_copy(&state).map_err(|error| Refused(error.to_string()))?;
            if let Some(change) = change_of(talia_store::database_bytes(&state)) {
                (self.around.progress)(&change.said);
                let ask = || (self.around.ask)("Update now?", true);
                if change.may_outlast && matches!(ask(), Answer::Said(false) | Answer::Left) {
                    return Err(Refused("Nothing was changed.".to_owned()));
                }
            }
        }
        Ok(())
    }

    /// After a new version that failed, with the service stopped: the database
    /// from before it, if it has migrated that. `last` is the migration it was at
    /// before that version started, and `kept` the copies there were. Gives what
    /// to tell.
    fn database_back(
        &self,
        options: &Install,
        last: Option<u32>,
        kept: &[talia_store::Kept],
    ) -> Result<Option<String>, talia_store::Error> {
        let Some(last) = last else {
            return Ok(None);
        };
        let state = server::state(&options.base_dir);
        let made: Vec<_> = talia_store::kept(&state)?
            .into_iter()
            .filter(|one| one.before.is_some() && !kept.contains(one))
            .collect();
        let Some(aside) = talia_store::put_back(&state, &made, last)? else {
            return Ok(None);
        };
        Ok(Some(format!(
            "The new version had changed the database, so the one from before is back. The changed \
             one is kept in {}, in case something was written there; delete it when you miss \
             nothing.\n",
            shown(&self.around.home, &aside)
        )))
    }

    pub(crate) async fn update(&self, package: &Path) -> Result<String, Refused> {
        // The restart would end this, and nobody would go back.
        if self.around.inside {
            return Err(Refused(
                "This runs inside talia, and would end before it knows whether the new version \
                 starts. Run it in a terminal of your own, over SSH for example."
                    .to_owned(),
            ));
        }
        let options = self.installed()?.ok_or_else(|| self.not_installed())?;
        let package = package
            .canonicalize()
            .map_err(|error| Refused(format!("Could not open {}: {error}", package.display())))?;
        let link = self.around.home.join(APP);
        if link.is_dir() && !link.is_symlink() {
            // It would be moved, and it is what to go back to.
            return Err(Refused(format!(
                "{} is a folder, as in older installations, and not a link to a version. Once, do \
                 it by hand:\n\n    {}\n    scripts/install {}\n    {}\n\nscripts/install is in a \
                 checkout of talia. Nothing was changed.",
                link.display(),
                self.command("service stop"),
                shown(&self.around.home, &package),
                self.command("service restart")
            )));
        }
        self.check_web_app(&options, &package)?;
        let state = self.manager.state().await?;
        self.check_free(&options, &state, state.is_up().then_some(&options))?;

        let database = server::state(&options.base_dir);
        let unseen = |error: talia_store::Error| {
            Refused(format!(
                "Could not look into the database: {error}. Nothing was changed."
            ))
        };
        let last = talia_store::last_migration(&database).map_err(unseen)?;
        self.check_database(&options, &package, last).await?;
        let kept = talia_store::kept(&database).map_err(unseen)?;

        // What runs may be older than what is installed.
        let runs = state.pid.and_then(server::program_of);
        let runs = runs.and_then(|program| program.parent()?.canonicalize().ok());
        let before = runs
            .filter(|folder| folder.join("VERSION").is_file())
            .or_else(|| self.installed_folder());
        // From here on the manager starts the new version when the old one ends.
        let last_ready = server::last_ready(&options.base_dir);
        (self.around.progress)("Installing the package ...");
        let mut told = self.take(&package).await?;
        let Some(now) = self.installed_folder() else {
            return Err(Refused(
                "The package was installed and is not there any more. Try again.".to_owned(),
            ));
        };
        let version = self.version_in(&now);
        if before.as_ref() == Some(&now) && state.is_up() {
            return Ok(format!(
                "{version} runs already. Nothing was restarted.\n{told}"
            ));
        }
        let before = before.filter(|before| *before != now);

        let started = self.start_within(&options, &state, PATIENCE).await;
        let started = started.map_err(|error| {
            let back = before.as_ref().map_or_else(String::new, |before| {
                format!(" To go back: `{}`.", self.back_to(before))
            });
            Refused(format!(
                "{error}\n{version} is installed, and may be starting. This does not look after it \
                 any more, and nothing goes back by itself: `{}` says how it is.{back}",
                self.command("service status")
            ))
        })?;
        let why = match started {
            Started::Ready(running) => {
                let mut said = format!(
                    "talia is updated and runs again. Reload the page.\n{}",
                    self.facts(&options, &running)
                );
                if let Some(before) = &before {
                    said.push_str(&format!(
                        "  Before:   {}\nTo go back: {}\n",
                        self.version_in(before),
                        self.back_to(before)
                    ));
                }
                said.push_str(&told);
                return Ok(said);
            }
            Started::Slow => return Ok(format!("{}\n{told}", self.slow())),
            Started::Failed(why) => why,
        };
        // Once it was ready, somebody can have used it, and going back would
        // take that away. It is the manager's then, as at any other time.
        let was_ready = || server::was_ready(&options.base_dir, &last_ready);
        let used = || {
            Refused(format!(
                "{version} was ready, and then ended:{}\nIt can have been used meanwhile, so nothing \
                 was put back, and it is started again by itself: `{}` says how it is. \"How to go \
                 back\" in docs/running.md is for the case that it does not stay up.",
                indented(&why),
                self.command("service status")
            ))
        };
        if was_ready() {
            return Err(used());
        }
        // Not left to try again and again, whatever comes now.
        self.manager.stop().await?;
        // The manager may have started it once more before that.
        if was_ready() {
            self.manager.restart().await?;
            return Err(used());
        }
        let failed = format!("{version} does not start:{}", indented(&why));
        let Some(before) = before else {
            return Err(Refused(format!(
                "{failed}\nIt was stopped, and there is no version before it to go back to. When \
                 that is repaired: `{}`.",
                self.command("service restart")
            )));
        };
        let old = self.version_in(&before);
        (self.around.progress)(&format!(
            "The new version does not start. Going back to {old} ..."
        ));
        // First the database: until the version is changed too, the new one can
        // go on with either.
        let database = self.database_back(&options, last, &kept).map_err(|error| {
            let state = server::state(&options.base_dir);
            let now = talia_store::kept(&state).unwrap_or_default();
            let copy = now
                .iter()
                .filter(|one| one.before.is_some() && !kept.contains(one))
                .min_by_key(|one| one.before)
                .map_or_else(String::new, |copy| {
                    let path = shown(&self.around.home, &copy.path);
                    format!(" The one from before is {path}.")
                });
            let error = error.to_string();
            let error = error.trim_end_matches('.');
            Refused(format!(
                "{failed}\nIt has changed the database, and the one from before could not be put \
                 back: {error}. {old} cannot read the changed one, so talia is stopped, and \
                 {version} is the installed one. Nothing is lost. When the reason is repaired: \
                 `{}`. Or go back by hand, see \"How to go back\" in docs/running.md.{copy}",
                self.command("service restart")
            ))
        })?;
        let database = database.unwrap_or_default();
        told = self.take(&before).await.map_err(|error| {
            Refused(format!(
                "{failed}\n{database}It was stopped. Going back to {old} failed: {error}"
            ))
        })?;
        told.insert_str(0, &database);
        let state = self.manager.state().await?;
        let again = match self.start_within(&options, &state, crate::PATIENCE).await? {
            Started::Ready(_) => {
                return Err(Refused(
                    format!("{failed}\n{old} runs again, as before the update.\n{told}")
                        .trim_end()
                        .to_owned(),
                ));
            }
            Started::Slow => {
                return Err(Refused(
                    format!(
                        "{failed}\n{old} is installed again. {}\n{told}",
                        self.slow()
                    )
                    .trim_end()
                    .to_owned(),
                ));
            }
            Started::Failed(again) => again,
        };
        // Then it is probably not the version.
        self.manager.stop().await?;
        let stays = match self.take(&now).await {
            Ok(_) => format!("{version} is the installed one"),
            Err(error) => format!("{old} is the installed one ({error})"),
        };
        Err(Refused(format!(
            "{failed}\n{old}, which ran before, does not start any more either:{}\n{database}talia \
             is stopped, and {stays}. When the reason is repaired: `{}`.",
            indented(&again),
            self.command("service restart")
        )))
    }

    fn back_to(&self, folder: &Path) -> String {
        let folder = shown(&self.around.home, folder);
        self.command(&format!("service update {folder}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_database_is_said_to_take_long() {
        assert!(change_of((1 << 30) - 1).is_none());
        let change = change_of(10 << 30).unwrap();
        assert!(
            change
                .said
                .contains("With 10.00 GiB that can take 6 minutes")
        );
        assert!(!change.may_outlast);
        let change = change_of(60 << 30).unwrap();
        assert!(change.may_outlast && change.said.contains("36 minutes"));
        assert!(change.said.contains("nobody goes back"));
    }
}
