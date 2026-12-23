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

use crate::server;
use crate::systemd::run;
use crate::{APP, Install, Refused, Service, Started, indented, one_line, shown};

const INSTALLER: &str = include_str!("../../../scripts/install");
/// A package is a few hundred megabytes, copied and then read twice.
const COPYING: Duration = Duration::from_secs(15 * 60);
/// How often a new version is looked at, twice a second: half an hour, which is
/// what upstream gives one that changes a large database.
const PATIENCE: u32 = 60 * 60;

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

        // What runs may be older than what is installed.
        let runs = state.pid.and_then(server::program_of);
        let runs = runs.and_then(|program| program.parent()?.canonicalize().ok());
        let before = runs
            .filter(|folder| folder.join("VERSION").is_file())
            .or_else(|| self.installed_folder());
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

        let why = match self.start_within(&options, &state, PATIENCE).await? {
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
        // Not left to try again and again, whatever comes now.
        self.manager.stop().await?;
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
        told = self.take(&before).await.map_err(|error| {
            Refused(format!(
                "{failed}\nIt was stopped. Going back to {old} failed: {error}"
            ))
        })?;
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
        // Then it is not the version, or the new one has changed the database
        // and only it can go on.
        self.manager.stop().await?;
        let stays = match self.take(&now).await {
            Ok(_) => format!("{version} is the installed one"),
            Err(error) => format!("{old} is the installed one ({error})"),
        };
        Err(Refused(format!(
            "{failed}\n{old}, which ran before, does not start any more either:{}\ntalia is \
             stopped, and {stays}. When the reason is repaired: `{}`. If the second one names a \
             database migration, \"How to go back\" in docs/running.md says how to get the \
             database from before.",
            indented(&again),
            self.command("service restart")
        )))
    }

    fn back_to(&self, folder: &Path) -> String {
        let folder = shown(&self.around.home, folder);
        self.command(&format!("service update {folder}"))
    }
}
