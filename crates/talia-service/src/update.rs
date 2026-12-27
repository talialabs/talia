//! `talia service update <package>`: a package that `scripts/package.sh` made,
//! installed and run by the service. When it does not start, the version from
//! before runs again.
//!
//! Upstream's `t3 update` fetches a release, tries it on and goes back when it
//! fails (`cli/update.ts`, `cli/serviceLauncher.ts`). Here `fetch.rs` fetches it
//! and hands the folder to this. What is installed and removed is up to
//! `scripts/install`, which this program has inside.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::command::{self, APPS, Lock};
use crate::fetch::Unfit;
use crate::journal::{Begun, Journal, Status};
use crate::manager::{Manager, Ran, State, run, run_with};
use crate::{
    APP, Answer, Around, Install, LAST_MIGRATION, Refused, Service, Started, fetch, indented,
    one_line, release, server, shown,
};

const INSTALLER: &str = include_str!("../../../scripts/install");
/// A package is a few hundred megabytes, copied and then read twice.
const COPYING: Duration = Duration::from_secs(15 * 60);
/// For a program that only prints something.
pub(crate) const PRINTING: Duration = Duration::from_secs(30);
/// How often a new version is looked at, twice a second: half an hour, which is
/// what upstream gives one that changes a large database.
pub const PATIENCE: u32 = 60 * 60;
/// The same after a press: 27 minutes. Upstream's clients give an update up
/// after 32, and by then the version from before has to run again.
const PATIENCE_OF_A_CLIENT: u32 = 27 * 60 * 2;

/// What a change of a database takes by upstream's one measurement of a
/// database that is larger than the memory, for each GiB (`servicePreflight.ts`).
const SECONDS_PER_GIB: u64 = 36;
/// From this size on upstream refuses an update that somebody has to wait for.
const VERY_LARGE: u64 = 32 << 30;

/// How far an update has come, for whoever stops it.
#[derive(Default)]
pub(crate) struct Underway {
    /// Something that was there is changed from here on.
    pub(crate) begun: Cell<bool>,
    /// The folder of the version to go back to.
    pub(crate) before: RefCell<Option<PathBuf>>,
    /// The new version is installed from here on.
    pub(crate) installed: RefCell<Option<String>>,
    /// It did not start, and the one before is being put back.
    pub(crate) going_back: Cell<bool>,
    /// An update by a press: what it does is noted here, and one that was
    /// killed goes on from there.
    pub(crate) journal: Option<Journal>,
}

/// What an update that failed goes back to.
struct Back<'a> {
    options: &'a Install,
    /// The folder of the new version, and what it says it is.
    now: &'a Path,
    version: &'a str,
    before: &'a Path,
    /// The last migration before it, and the copies of the database there were.
    last: Option<u32>,
    kept: &'a [talia_store::Kept],
    /// The version before stays the installed one also when it does not start:
    /// it is tried again.
    is_final: bool,
}

/// `scripts/install`, written and ready to run.
pub(crate) struct Installer<'a> {
    around: &'a Around,
    script: tempfile::NamedTempFile,
}

fn unwritten(error: std::io::Error) -> Refused {
    Refused(format!("Could not write the installer: {error}"))
}

impl Installer<'_> {
    async fn python(
        &self,
        arguments: &[&str],
        limit: Duration,
        input: Stdio,
    ) -> Result<String, Refused> {
        match run_with(self.around, "python3", arguments, limit, input).await? {
            None => Err(Refused(
                "Installing a package needs python3, and this machine has none.".to_owned(),
            )),
            Some(ran) if !ran.ok => Err(Refused(ran.complained)),
            Some(ran) => Ok(ran.said),
        }
    }

    /// Whether it can run now.
    async fn check(&self) -> Result<(), Refused> {
        let nothing = ["-I", "-c", ""];
        let ran = self.python(&nothing, PRINTING, Stdio::null()).await;
        ran.map(drop)
    }

    /// Makes the version in `folder` the installed one. Gives what is worth
    /// telling of that. `back`: an update has changed the version already, so
    /// what this program does not know in the installed one came with it and
    /// does not stop anything.
    pub(crate) async fn take(
        &self,
        folder: &Path,
        lock: &Lock,
        back: bool,
    ) -> Result<String, Refused> {
        let text = |path: &Path| {
            path.to_str().map(str::to_owned).ok_or_else(|| {
                Refused(format!(
                    "{} has a name that is no text, which this cannot install.",
                    path.display()
                ))
            })
        };
        let home = text(&self.around.home)?;
        let (script, folder) = (text(self.script.path())?, text(folder)?);
        let mut arguments = vec!["-I", &script, &folder, "--home", &home, "--locked"];
        arguments.extend(back.then_some("--back"));
        let input = lock.shared().map_err(unwritten)?;
        let said = self.python(&arguments, COPYING, input).await?;
        let telling = |line: &&str| {
            ["Note: ", "Kept ", "Removed "]
                .iter()
                .any(|start| line.starts_with(start))
        };
        let lines = said.lines().filter(telling);
        Ok(lines.map(|line| format!("{line}\n")).collect())
    }
}

/// How long the servers have to tell their clients that the update goes on,
/// before the service restarts. They look at the journal four times a second.
const TELLING: Duration = Duration::from_secs(2);

/// How many bytes the files in `folder` have.
pub(crate) fn bytes_in(folder: &Path) -> u64 {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(about) if about.is_dir() => bytes_in(&entry.path()),
            Ok(about) => about.len(),
            Err(_) => 0,
        })
        .sum()
}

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

/// The database could not be read.
pub(crate) fn unseen(error: &talia_store::Error) -> Refused {
    Refused(format!(
        "Could not look into the database: {error}. Nothing was changed."
    ))
}

impl Around {
    pub(crate) fn version_in(&self, folder: &Path) -> String {
        one_line(&(self.version_of)(&folder.join("talia")))
    }

    /// The folder of the version in use, links resolved.
    pub(crate) fn installed_folder(&self) -> Option<PathBuf> {
        self.home.join(APP).canonicalize().ok()
    }

    /// The release that the version in `folder` is of.
    pub(crate) fn release_in(&self, folder: &Path) -> Option<String> {
        let version = (self.version_of)(&folder.join("talia"));
        release::of_package(&version).map(str::to_owned)
    }

    /// `talia-app` is the version itself, as in older installations and where a
    /// download was put by hand, and not a link to one.
    pub(crate) fn has_folder(&self) -> bool {
        let app = self.home.join(APP);
        app.is_dir() && !app.is_symlink()
    }

    /// Puts such a folder beside the other versions, with the link in its
    /// place, so that it is there to go back to. What runs from it finds the
    /// same files by the same path. Refuses when something of somebody is in it;
    /// `base_dir` is where the data is.
    pub(crate) fn settle(&self, base_dir: &Path, _lock: &Lock) -> Result<(), Refused> {
        command::check_installed(self, base_dir)?;
        let (app, apps) = (self.home.join(APP), self.home.join(APPS));
        let version = std::fs::read_to_string(app.join("VERSION")).unwrap_or_default();
        let is_commit = |word: &&str| {
            (7..=40).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_hexdigit())
        };
        let name = version
            .split_whitespace()
            .nth(1)
            .filter(is_commit)
            .unwrap_or("earlier");
        let failed = |error: std::io::Error| {
            Refused(format!(
                "Could not move {} into {}: {error}. Nothing was changed.",
                app.display(),
                apps.display()
            ))
        };
        let mut free = (1..).map(|number| match number {
            1 => name.to_owned(),
            _ => format!("{name}-{number}"),
        });
        let free = free.find(|name| std::fs::symlink_metadata(apps.join(name)).is_err());
        let name = free.unwrap_or_default();
        std::fs::rename(&app, apps.join(&name)).map_err(failed)?;
        std::os::unix::fs::symlink(Path::new("talia-apps").join(&name), &app).map_err(|error| {
            let _ = std::fs::rename(apps.join(&name), &app);
            failed(error)
        })
    }

    /// Whatever stops an installation at any version is met here, while nothing
    /// is changed.
    pub(crate) async fn installer(&self) -> Result<Installer<'_>, Refused> {
        let mut script = tempfile::NamedTempFile::new().map_err(unwritten)?;
        script.write_all(INSTALLER.as_bytes()).map_err(unwritten)?;
        let installer = Installer {
            around: self,
            script,
        };
        installer.check().await?;
        Ok(installer)
    }

    /// Refuses a package whose program does not run: half copied, broken or
    /// for another processor. It prints nothing then, which is not the same as
    /// being from before services.
    pub(crate) async fn check_runs(&self, package: &Path) -> Result<(), Refused> {
        let program = package.join("talia");
        // Without a program that may run, `scripts/install` says it is no package.
        let about = std::fs::metadata(&program);
        if !about.is_ok_and(|about| about.is_file() && about.mode() & 0o111 != 0) {
            return Ok(());
        }
        let Some(words) = program.to_str() else {
            return Ok(());
        };
        let why = match run(self, words, &["--help"], PRINTING).await {
            Ok(Some(ran)) if ran.ok && !ran.said.trim().is_empty() => return Ok(()),
            Ok(Some(ran)) => ended(&ran),
            Ok(None) => "it, or something that it needs to start, is not there.".to_owned(),
            Err(error) => error.0,
        };
        Err(Refused(format!(
            "{} does not run: {why}\nNothing was changed.",
            program.display()
        )))
    }

    /// What a program of talia prints for `words`, if it knows them.
    pub(crate) async fn ask_program(&self, program: &Path, words: &[&str]) -> Option<String> {
        let ran = run(self, program.to_str()?, words, PRINTING).await;
        ran.ok()?.filter(|ran| ran.ok).map(|ran| ran.said)
    }

    /// Refuses, before anything stops, a package that cannot go on with this
    /// database, and one that has to migrate it with no room for the copy. Gives the
    /// last migration that the database has.
    pub(crate) async fn check_database(
        &self,
        base_dir: &Path,
        package: &Path,
    ) -> Result<Option<u32>, Unfit> {
        // Room comes, and a disk that did not answer once does the next time.
        let now = <Unfit as From<Refused>>::from;
        let ever = |why: String| Unfit {
            for_good: true,
            ..Unfit::from(Refused(why))
        };
        let state = server::state(base_dir);
        let last = talia_store::last_migration(&state).map_err(|error| now(unseen(&error)))?;
        let Some(has) = last else {
            return Ok(last);
        };
        let program = package.join("talia");
        let Some(program) = program.to_str() else {
            return Ok(last);
        };
        // One from before that would take these words for something else.
        let help = run(self, program, &["--help"], PRINTING).await;
        let help = help.map_err(now)?;
        if !help.is_some_and(|help| help.ok && help.said.contains("talia service")) {
            return Ok(last);
        }
        let brings = self.ask_program(program.as_ref(), &LAST_MIGRATION).await;
        let Some(brings) = brings.and_then(|said| said.trim().parse::<u32>().ok()) else {
            return Ok(last);
        };
        if brings < has {
            return Err(ever(format!(
                "{} is older than your data and cannot read it: the database is at migration \
                 {has}, and that version knows {brings}. \"How to go back\" in docs/running.md says \
                 how to get an older database. Nothing was changed.",
                self.version_in(package)
            )));
        }
        if brings > has {
            // `scripts/install` copies the package before the new version copies
            // the database.
            let device = |folder: &Path| folder.metadata().map(|about| about.dev()).ok();
            let apps = self.home.join(APPS);
            let is_there = apps
                .canonicalize()
                .is_ok_and(|apps| package.parent() == Some(&*apps));
            let database = state.database().canonicalize().unwrap_or_default();
            let first = match database.parent() {
                Some(folder) if !is_there && device(folder) == device(&apps) => bytes_in(package),
                _ => 0,
            };
            talia_store::check_room_for_copy(&state, first)
                .map_err(|error| now(Refused(error.to_string())))?;
            if let Some(change) = change_of(talia_store::database_bytes(&state)) {
                (self.progress)(&change.said);
                let ask = || (self.ask)("Update now?", true);
                match change.may_outlast.then(ask) {
                    Some(Answer::Said(false)) => {
                        return Err(ever("Nothing was changed.".to_owned()));
                    }
                    Some(Answer::Left) => {
                        return Err(ever(format!(
                            "Nothing was changed: only somebody at a terminal can say yes to that, \
                             with `{}`.",
                            self.command("update")
                        )));
                    }
                    _ => {}
                }
            }
        }
        Ok(last)
    }
}

/// How a program that should only have printed something ended instead.
fn ended(ran: &Ran) -> String {
    let how = match (ran.status.code(), ran.status.signal()) {
        (Some(0), _) => "it printed nothing".to_owned(),
        (Some(code), _) => format!("it ended with exit code {code}"),
        (None, Some(signal)) => format!("it was ended by signal {signal}"),
        (None, None) => format!("it ended: {}", ran.status),
    };
    match ran.complained.lines().next_back() {
        Some(last) => format!("{how}, and said last: {last}"),
        None => format!("{how}."),
    }
}

impl Service<'_> {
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

    /// Refuses to move the folder of the installed version while somebody else
    /// than the service runs from it, who would then get the new one's files.
    pub(crate) async fn check_folder(&self) -> Result<(), Refused> {
        for user in command::users_of(self.around, &[self.around.home.join(APP)]) {
            if !self.has(user.pid).await {
                return Err(command::in_use(&user));
            }
        }
        Ok(())
    }

    /// The options of the service, if an update can be begun here.
    pub(crate) fn may_update(&self) -> Result<Install, Refused> {
        // The restart would end this, and nobody would go back.
        if self.inside {
            return Err(Refused(
                "This runs inside talia, and would end before it knows whether the new version \
                 starts. Run it in a terminal of your own, over SSH for example."
                    .to_owned(),
            ));
        }
        self.installed()?.ok_or_else(|| self.not_installed())
    }

    /// The folder of the version that the service runs, if it is a package.
    pub(crate) fn running_folder(state: &State) -> Option<PathBuf> {
        let program = state.pid.and_then(server::program_of)?;
        let folder = program.parent()?.canonicalize().ok()?;
        folder.join("VERSION").is_file().then_some(folder)
    }

    pub(crate) async fn update(&self, package: &Path) -> Result<String, Refused> {
        self.may_update()?;
        let lock = command::lock(self.around)?;
        let underway = Underway::default();
        // Ctrl+C would end this without a word, the way back with it.
        let interrupted = (self.around.interrupted)();
        tokio::select! {
            biased;
            done = self.update_under(&lock, package, &underway) => done,
            () = interrupted => Err(Refused(self.stopped(&underway))),
        }
    }

    /// What to say when an update was stopped, with the command that goes back.
    pub(crate) fn stopped(&self, underway: &Underway) -> String {
        let before = underway.before.borrow();
        let back = before.as_ref().map_or_else(String::new, |before| {
            format!("\nTo go back: {}", self.back_to(before))
        });
        let status = self.command("service status");
        if underway.going_back.get() {
            return format!(
                "Stopped while the version before was being put back. `{status}` says how talia \
                 is.{back}"
            );
        }
        if let Some(version) = underway.installed.borrow().as_ref() {
            return format!(
                "Stopped waiting. {version} stays installed, and nothing goes back by itself. \
                 `{status}` says how it is, `{}` starts it.{back}",
                self.command("service restart")
            );
        }
        if underway.begun.get() {
            return format!(
                "Stopped while the package was being installed. `{}` says what is installed \
                 now.{back}",
                self.command("--version")
            );
        }
        "Stopped. Nothing was changed.".to_owned()
    }

    pub(crate) async fn update_under(
        &self,
        lock: &Lock,
        package: &Path,
        underway: &Underway,
    ) -> Result<String, Refused> {
        let options = self.may_update()?;
        // As it was before a program that did this first and was killed.
        let earlier = underway.journal.as_ref().and_then(Journal::begun);
        // After that the installed one can be newer than this program.
        if earlier.is_none() {
            command::check_installed(self.around, &options.base_dir)?;
        }
        let package = package
            .canonicalize()
            .map_err(|error| Refused(format!("Could not open {}: {error}", package.display())))?;
        self.around.check_runs(&package).await?;
        self.check_web_app(&options, &package)?;
        let state = self.manager.state().await?;
        self.check_free(&options, &state, state.is_up().then_some(&options))?;

        let database = server::state(&options.base_dir);
        let mut last = self
            .around
            .check_database(&options.base_dir, &package)
            .await?;
        let mut kept = talia_store::kept(&database).map_err(|error| unseen(&error))?;
        if let Some(earlier) = &earlier {
            last = earlier.migration;
            kept.retain(|copy| earlier.copies.contains(&copy.path));
        }

        let installer = self.around.installer().await?;
        if self.around.has_folder() {
            self.check_folder().await?;
            underway.begun.set(true);
            self.around.settle(&options.base_dir, lock)?;
        }
        // What runs may be older than what is installed.
        let before = match &earlier {
            Some(earlier) => Some(earlier.before.clone()),
            None => Self::running_folder(&state).or_else(|| self.around.installed_folder()),
        };
        let last_ready = match &earlier {
            Some(earlier) => earlier.last_ready.clone(),
            None => server::last_ready(&options.base_dir),
        };
        if let (Some(journal), None, Some(before)) = (&underway.journal, &earlier, &before) {
            journal.begin(Begun {
                before: before.clone(),
                migration: last,
                copies: kept.iter().map(|copy| copy.path.clone()).collect(),
                last_ready: last_ready.clone(),
            })?;
        }
        underway.begun.set(true);
        underway.before.replace(before.clone());
        // From here on the manager starts the new version when the old one ends.
        (self.around.progress)("Installing the package ...");
        // One that was killed can have done it.
        let told = match self.around.installed_folder() == Some(package.clone()) {
            true if earlier.is_some() => String::new(),
            _ => installer.take(&package, lock, earlier.is_some()).await?,
        };
        let Some(now) = self.around.installed_folder() else {
            return Err(Refused(
                "The package was installed and is not there any more. Try again.".to_owned(),
            ));
        };
        let version = self.around.version_in(&now);
        if before.as_ref() == Some(&now) && state.is_up() {
            return Ok(format!(
                "{version} runs already. Nothing was restarted.\n{told}"
            ));
        }
        let before = before.filter(|before| *before != now);
        underway.before.replace(before.clone());
        underway.installed.replace(Some(version.clone()));
        let note = |status, reason| {
            if let Some(journal) = &underway.journal {
                journal.note(status, reason);
            }
        };

        let mut patience = self.around.patience;
        if underway.journal.is_some() {
            patience = patience.min(PATIENCE_OF_A_CLIENT);
        }
        let mut started =
            if earlier.is_some() && Self::running_folder(&state).as_ref() == Some(&now) {
                // Started by the one that was killed. It may be changing the database.
                self.look_after(&options, None, patience).await
            } else {
                note(Status::Installed, None);
                if underway.journal.is_some() {
                    self.around.clock.sleep(TELLING).await;
                }
                self.start_within(&options, &state, patience).await
            };
        // Nobody reads that after a press: a version that cannot be started is
        // one that does not start.
        if let (Some(journal), Err(why), Some(before)) = (&underway.journal, &started, &before) {
            let after = self.manager.state().await?;
            if Self::running_folder(&after).as_ref() != Some(&now) {
                let is_untouched = after.pid.is_some() && after.pid == state.pid;
                if is_untouched && after.active == "active" {
                    let why = Refused(format!("{version} was not started: {why}"));
                    journal.note(Status::GoingBack, Some(why.0.clone()));
                    installer.take(before, lock, true).await?;
                    journal.note(Status::RolledBack, Some(why.0.clone()));
                    return Err(why);
                }
                started = Ok(Started::Failed(vec![one_line(&why.0)]));
            }
        }
        let started = started.map_err(|error| {
            let back = before.as_ref().map_or_else(String::new, |before| {
                format!(" To go back: `{}`.", self.back_to(before))
            });
            Refused(format!(
                "{error}\n{version} is installed, and may be starting. This does not look after it \
                 any more, and nothing goes back by itself: `{}` says how it is.{back}",
                self.status_command()
            ))
        })?;
        let why = match started {
            Started::Ready(running) => {
                note(Status::Committed, None);
                let mut said = format!(
                    "talia is updated and runs again. Reload the page.\n{}",
                    self.facts(&options, &running)
                );
                if let Some(before) = &before {
                    said.push_str(&format!(
                        "  Before:   {}\nTo go back: {}\n",
                        self.around.version_in(before),
                        self.back_to(before)
                    ));
                }
                said.push_str(&told);
                said.push_str(&self.around.web_app_note(&options, &now));
                return Ok(said);
            }
            // Upstream's launcher goes back then, too. Whoever is at a terminal
            // can look for longer.
            Started::Slow if underway.journal.is_some() => {
                vec!["It was not ready in 27 minutes.".to_owned()]
            }
            Started::Slow => return Ok(format!("{}\n{told}", self.slow())),
            Started::Failed(why) => why,
        };
        // Once it was ready, somebody can have used it, and going back would
        // take that away. It is the manager's then, as at any other time.
        let was_ready = || server::was_ready(&options.base_dir, &last_ready);
        let used = || {
            note(Status::Committed, None);
            Refused(format!(
                "{version} was ready, and then ended:{}\nIt can have been used meanwhile, so nothing \
                 was put back, and it is started again by itself: `{}` says how it is. \"How to go \
                 back\" in docs/running.md is for the case that it does not stay up.",
                indented(&why),
                self.status_command()
            ))
        };
        if was_ready() {
            // systemd and launchd do that by themselves.
            if let Manager::ByHand(detached) = &self.manager {
                detached.restart().await?;
            }
            return Err(used());
        }
        // A version that tries again and again is better than none.
        if underway.journal.is_some() {
            installer.check().await?;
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
                self.start_command()
            )));
        };
        // Before it starts, which then tells its clients.
        note(Status::GoingBack, Some(failed.clone()));
        underway.going_back.set(true);
        let back = Back {
            options: &options,
            now: &now,
            version: &version,
            before: &before,
            last,
            kept: &kept,
            is_final: underway.journal.is_some(),
        };
        let told = self.go_back(&installer, lock, &back, &failed).await?;
        note(Status::RolledBack, Some(failed));
        Err(told)
    }

    /// Goes on with the way back of an update by a press that ended on it. An
    /// error: it is not at its end.
    pub(crate) async fn back_under(&self, lock: &Lock, journal: &Journal) -> Result<(), Refused> {
        let options = self.may_update()?;
        let record = journal.record();
        let Some(begun) = &record.begun else {
            return Ok(());
        };
        let failed = record
            .reason
            .unwrap_or_else(|| format!("talia {} does not start.", record.release));
        // Before anything stops.
        let installer = self.around.installer().await?;
        let installed = self.around.installed_folder();
        let is_installed = installed.as_ref() == Some(&begun.before);
        let state = self.manager.state().await?;
        if Self::running_folder(&state).as_ref() == Some(&begun.before) {
            // It was never stopped, or is started again.
            if !is_installed {
                installer.take(&begun.before, lock, true).await?;
            }
        } else {
            self.manager.stop().await?;
            let database = server::state(&options.base_dir);
            let mut kept = talia_store::kept(&database).map_err(|error| unseen(&error))?;
            kept.retain(|copy| begun.copies.contains(&copy.path));
            let now = installed.unwrap_or_else(|| begun.before.clone());
            let back = Back {
                options: &options,
                now: &now,
                version: &self.around.version_in(&now),
                before: &begun.before,
                last: begun.migration,
                kept: &kept,
                is_final: true,
            };
            self.go_back(&installer, lock, &back, &failed).await?;
        }
        journal.note(Status::RolledBack, Some(failed));
        Ok(())
    }

    /// Makes the version from before the one that runs, with its database, after
    /// `failed`. The service is stopped. Gives what to tell, or as an error why
    /// talia does not run now.
    async fn go_back(
        &self,
        installer: &Installer<'_>,
        lock: &Lock,
        back: &Back<'_>,
        failed: &str,
    ) -> Result<Refused, Refused> {
        let Back {
            options,
            now,
            version,
            before,
            last,
            kept,
            is_final,
        } = *back;
        let old = self.around.version_in(before);
        (self.around.progress)(&format!(
            "The new version does not start. Going back to {old} ..."
        ));
        // First the database: until the version is changed too, the new one can
        // go on with either.
        let database = self.database_back(options, last, kept).map_err(|error| {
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
                self.start_command()
            ))
        })?;
        let database = database.unwrap_or_default();
        let mut told = installer.take(before, lock, true).await.map_err(|error| {
            Refused(format!(
                "{failed}\n{database}It was stopped. Going back to {old} failed: {error}"
            ))
        })?;
        told.insert_str(0, &database);
        let state = self.manager.state().await?;
        let again = match self.start_within(options, &state, crate::PATIENCE).await? {
            Started::Ready(_) => {
                return Ok(Refused(
                    format!("{failed}\n{old} runs again, as before the update.\n{told}")
                        .trim_end()
                        .to_owned(),
                ));
            }
            Started::Slow => {
                return Ok(Refused(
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
        let stays = if is_final {
            format!("{old} is the installed one")
        } else {
            match installer.take(now, lock, true).await {
                Ok(_) => format!("{version} is the installed one"),
                Err(error) => format!("{old} is the installed one ({error})"),
            }
        };
        Err(Refused(format!(
            "{failed}\n{old}, which ran before, does not start any more either:{}\n{database}talia \
             is stopped, and {stays}. When the reason is repaired: `{}`.",
            indented(&again),
            self.start_command()
        )))
    }

    pub(crate) fn back_to(&self, folder: &Path) -> String {
        if let Manager::ByHand(_) = &self.manager {
            return fetch::back_to(self.around, folder);
        }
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
