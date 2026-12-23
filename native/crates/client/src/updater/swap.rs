//! SECURITY: the version that was fetched takes the place of the one that ran, and gives it back
//! when it does not start.
//!
//! The app that quits leaves a second process of itself, the watcher ([`finish`]). It waits until
//! the app is gone, looks once more at everything, writes down what it is about to do ([`Trying`]),
//! and swaps the two versions in one step. From then on the new version has one start to show its
//! window ([`runs`]); when it ends before, or does not within [`PATIENCE`], the two are swapped back
//! and the version before starts.
//!
//! At every point there is an app that starts under the app's name. If the watcher itself is gone
//! (a power failure), the next start of the app finds that out ([`starting`]): it goes on from
//! where things stand, and a new version that has already had two starts without a window goes back
//! by itself. So nothing is ever started again and again.
//!
//! Removing [`FIRST`] is how the new version says that it runs. It needs no room on a full disk.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};

use super::place::{self, Folder, exchange, failed};
use super::unpack::{Seal, seal};
use super::{Failure, Package, Ready, fetch};
use crate::releases;

/// The one argument of the watcher.
pub const WATCHER: &str = "--finish-update";
/// Prints `talia <version>` and ends, before anything of an app is made. Every later version has to
/// know it too: an update is asked with it whether it can be run here at all.
pub const RELEASE: &str = "--release-version";

const TRYING: &str = "trying.json";
const FAILED: &str = "failed.json";
/// Lies there until the new version has shown its window, under the second name from its second
/// start on.
const FIRST: &str = "first-start";
const SECOND: &str = "second-start";
/// The process of the new version.
const PROCESS: &str = "process";

/// How long a new version may take to show its window.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long the app may take to be gone, a program to say its version, and one that is told to end.
const MOMENT: Duration = Duration::from_secs(15);
const LOOK: Duration = Duration::from_millis(50);

/// Written before the swap, removed when it is settled. As upstream's `desktop-update-install.json`
/// it says all by itself: an app of `from` that finds it knows that `to` did not hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Trying {
    from: String,
    to: String,
}

/// A version that did not hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotApplied {
    pub from: String,
    pub version: String,
    /// In words for the person.
    pub why: String,
    /// The person was told.
    #[serde(default)]
    pub told: bool,
}

/// What the app tells the watcher, through a pipe and in no file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Order {
    version: String,
    seal: String,
}

/// The points the update can be cut off at, for the tests that do so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Checked,
    Noted,
    Swapped,
    Started,
    Runs,
    SwappedBack,
    Settled,
}

/// What the watcher asks of the computer it runs on.
pub trait World {
    /// Whether the app was signed by who signs talia. What this system has no signatures for is
    /// not refused.
    ///
    /// # Errors
    /// When it was not, or when that cannot be found out.
    fn verify(&self, app: &Path, version: &str) -> Result<(), Failure>;
    /// Starts the app so that it outlives the watcher. The process ends no sooner than the app.
    ///
    /// # Errors
    /// When it cannot be started.
    fn start(&self, app: &Path) -> io::Result<Child>;
    fn patience(&self) -> Duration {
        PATIENCE
    }
    fn passed(&self, _step: Step) {}
}

/// This computer.
pub struct Here(pub Package);

/// A program that has nothing to do with the terminal this one was started from.
fn alone(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Of the start before.
        .env_remove("XDG_ACTIVATION_TOKEN")
        .env_remove("DESKTOP_STARTUP_ID");
    command
}

/// A program that was just written may still be open for writing in a process that another thread
/// is about to start.
fn spawn(command: &mut Command) -> io::Result<Child> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match command.spawn() {
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy && Instant::now() < until =>
            {
                std::thread::sleep(LOOK);
            }
            done => return done,
        }
    }
}

impl World for Here {
    fn verify(&self, app: &Path, version: &str) -> Result<(), Failure> {
        super::signature::verify(app, version)
    }

    fn start(&self, app: &Path) -> io::Result<Child> {
        if cfg!(target_os = "macos") {
            // Through the system, so that it is an app like any other. It waits for the app's end.
            let mut open = alone(Path::new("/usr/bin/open"));
            open.args(["-n", "-W"]).arg(app).spawn()
        } else {
            spawn(&mut alone(&self.0.program(app)))
        }
    }
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    place::remove(&new)?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(new, path)
}

fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// What is written down in the folder.
struct Notes<'a>(&'a Path);

impl Notes<'_> {
    fn trying(&self) -> Option<Trying> {
        read(&self.0.join(TRYING))
    }

    fn begin(&self, trying: &Trying) -> io::Result<()> {
        for old in [FIRST, SECOND, PROCESS] {
            place::remove(&self.0.join(old))?;
        }
        write(&self.0.join(FIRST), b"")?;
        write(&self.0.join(TRYING), &serde_json::to_vec(trying)?)?;
        File::open(self.0)?.sync_all()
    }

    fn has_shown_itself(&self) -> bool {
        !self.0.join(FIRST).exists() && !self.0.join(SECOND).exists()
    }

    fn settle(&self) -> io::Result<()> {
        // The note last: while it is there, somebody goes on from here.
        for old in [FIRST, SECOND, PROCESS, TRYING] {
            place::remove(&self.0.join(old))?;
        }
        Ok(())
    }

    fn fail(&self, trying: &Trying, why: &Failure) {
        let failed = NotApplied {
            from: trying.from.clone(),
            version: trying.to.clone(),
            why: why.to_string(),
            told: false,
        };
        // Without room for it the update is offered again, which harms nothing.
        if let Ok(bytes) = serde_json::to_vec(&failed) {
            let _ = write(&self.0.join(FAILED), &bytes);
        }
    }
}

impl Folder {
    /// For a download: no update may be half done in it.
    ///
    /// # Errors
    /// As [`Folder::take`].
    pub fn take_idle(app: &Path) -> Result<Self, Failure> {
        let folder = Self::take(app)?;
        if Notes(folder.path()).trying().is_some() {
            return Err(Failure::Busy);
        }
        Ok(folder)
    }

    /// Where the app in the unpacked archive is.
    #[must_use]
    pub fn staged(&self, package: Package) -> PathBuf {
        self.next().join(package.top).join(package.app)
    }
}

/// The version that did not hold, as long as `this` is the one from before it.
#[must_use]
pub fn not_applied(app: &Path, this: &str) -> Option<NotApplied> {
    let failed: NotApplied = read(&Folder::of(app)?.join(FAILED))?;
    (failed.from == this && releases::offered(this, &failed.version)).then_some(failed)
}

/// The person is told of it now, and not again at every start.
pub fn told(app: &Path, failed: &NotApplied) {
    let failed = NotApplied {
        told: true,
        ..failed.clone()
    };
    if let (Some(folder), Ok(bytes)) = (Folder::of(app), serde_json::to_vec(&failed)) {
        let _ = write(&folder.join(FAILED), &bytes);
    }
}

/// Fetches `version` and looks at it as [`prepare`] will again. Takes minutes.
///
/// # Errors
/// As [`fetch::fetch`], and when it was not signed by who signs talia.
pub fn get(
    source: &fetch::Source,
    (package, app): (Package, &Path),
    (this, version): (&str, &str),
    world: &dyn World,
    given_up: &AtomicBool,
    heard: &mut dyn FnMut(f64),
) -> Result<Ready, Failure> {
    let folder = Folder::take_idle(app)?;
    let ready = fetch::fetch(source, package, &folder, (this, version), given_up, heard)?;
    if let Err(why) = world.verify(&folder.staged(package), version) {
        let _ = folder.clear();
        return Err(why);
    }
    Ok(ready)
}

/// Whether what lies ready is what was checked, all of it still true.
fn check(
    package: Package,
    app: &Path,
    folder: &Folder,
    (this, ready): (&str, &Ready),
    world: &dyn World,
) -> Result<(), Failure> {
    if !releases::offered(this, &ready.version) {
        return Err(Failure::NotNewer(ready.version.clone()));
    }
    place::may_replace(app)?;
    if seal(&folder.next()).ok().as_ref() != Some(&ready.seal) {
        return Err(Failure::Changed);
    }
    let staged = folder.staged(package);
    if fetch::version_of(&folder.next().join(package.top)).as_deref() != Some(&ready.version) {
        return Err(Failure::Version(ready.version.clone()));
    }
    world.verify(&staged, &ready.version)?;
    // It is asked only now that it is known to be talia's.
    match says(&package.program(&staged)) {
        Some(said) if said == format!("talia {}", ready.version) => Ok(()),
        Some(_) => Err(Failure::Version(ready.version.clone())),
        None => Err(Failure::DoesNotStart(ready.version.clone())),
    }
}

/// What a program answers to [`RELEASE`]. None when it does not run here.
fn says(program: &Path) -> Option<String> {
    let mut asked = alone(program);
    let mut child = spawn(asked.arg(RELEASE).stdout(Stdio::piped())).ok()?;
    let ended = ends_within(&mut child, MOMENT);
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    ended.filter(|succeeded| *succeeded)?;
    let mut said = String::new();
    child
        .stdout
        .take()?
        .take(1_024)
        .read_to_string(&mut said)
        .ok()?;
    Some(said.trim_end().to_owned())
}

/// Whether it succeeded, or none while it still runs.
fn ends_within(child: &mut Child, patience: Duration) -> Option<bool> {
    let until = Instant::now() + patience;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.success()),
            Err(_) => return Some(false),
            Ok(None) if Instant::now() >= until => return None,
            Ok(None) => std::thread::sleep(LOOK),
        }
    }
}

/// The watcher, once it was started and while the app has not quit yet. Dropped before
/// [`Watcher::go`], it ends without having done anything.
#[derive(Debug)]
pub struct Watcher(ChildStdin);

/// Looks at what lies ready and starts the watcher. The app goes on as before until it quits.
///
/// # Errors
/// When it cannot be installed.
pub fn prepare(
    package: Package,
    app: &Path,
    this: &str,
    ready: &Ready,
    world: &dyn World,
) -> Result<Watcher, Failure> {
    let folder = Folder::take_idle(app)?;
    check(package, app, &folder, (this, ready), world)?;
    drop(folder);
    let mut watcher = alone(&package.program(app));
    let mut child = watcher
        .arg(WATCHER)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|error| failed(&error))?;
    let pipe = child.stdin.take();
    pipe.map(Watcher)
        .ok_or_else(|| Failure::Folder("no pipe".to_owned()))
}

impl Watcher {
    /// The app quits now: the watcher goes on as soon as this process has ended.
    ///
    /// # Errors
    /// When the watcher is not there any more.
    pub fn go(mut self, ready: &Ready) -> io::Result<()> {
        let order = Order {
            version: ready.version.clone(),
            seal: ready.seal.to_hex(),
        };
        let mut line = serde_json::to_vec(&order)?;
        line.push(b'\n');
        self.0.write_all(&line)?;
        // Closed by the end of the process and not before.
        std::mem::forget(self.0);
        Ok(())
    }
}

/// How an update ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The app quit without one.
    Left,
    Runs,
    /// The version before is in its place, and was started.
    Before(Failure),
}

/// What the watcher does. `from`: the pipe from the app, which ends with it.
pub fn finish(
    package: Package,
    app: &Path,
    this: &str,
    from: impl io::Read,
    world: &dyn World,
) -> Outcome {
    let mut from = io::BufReader::new(from);
    let mut line = String::new();
    // Until the app is gone, whatever it has said.
    let whole = from.by_ref().take(4_096).read_line(&mut line).is_ok() && line.ends_with('\n');
    let _ = io::copy(&mut from, &mut io::sink());
    let order: Option<Order> = whole.then(|| serde_json::from_str(&line).ok()).flatten();
    let ready = order.and_then(|order| {
        Some(Ready {
            seal: Seal::from_hex(&order.seal)?,
            version: order.version,
        })
    });
    let Some(ready) = ready else {
        return Outcome::Left;
    };
    let outcome = install(package, app, (this, &ready), world);
    match outcome {
        Ok(()) => Outcome::Runs,
        Err(why) => {
            let _ = world.start(app);
            Outcome::Before(why)
        }
    }
}

fn install(
    package: Package,
    app: &Path,
    (this, ready): (&str, &Ready),
    world: &dyn World,
) -> Result<(), Failure> {
    let until = Instant::now() + MOMENT;
    let folder = loop {
        match Folder::take_idle(app) {
            Err(Failure::Busy) if Instant::now() < until => std::thread::sleep(LOOK),
            taken => break taken?,
        }
    };
    let notes = Notes(folder.path());
    let trying = Trying {
        from: this.to_owned(),
        to: ready.version.clone(),
    };
    let staged = folder.staged(package);
    let ready_to_swap = check(package, app, &folder, (this, ready), world).and_then(|()| {
        world.passed(Step::Checked);
        notes.begin(&trying).map_err(|error| failed(&error))?;
        world.passed(Step::Noted);
        exchange(&staged, app).map_err(|error| failed(&error))
    });
    if let Err(why) = ready_to_swap {
        notes.fail(&trying, &why);
        let _ = folder.clear();
        let _ = notes.settle();
        return Err(why);
    }
    world.passed(Step::Swapped);
    if starts(app, &notes, world) {
        world.passed(Step::Runs);
        keep(package, app, &folder, world);
        return Ok(());
    }
    let why = Failure::DoesNotStart(ready.version.clone());
    go_back(package, app, &folder, &trying, world)?;
    Err(why)
}

/// Starts the new version and waits until it has shown itself. When it does not, it is ended.
fn starts(app: &Path, notes: &Notes<'_>, world: &dyn World) -> bool {
    let Ok(mut child) = world.start(app) else {
        return false;
    };
    world.passed(Step::Started);
    let until = Instant::now() + world.patience();
    loop {
        if notes.has_shown_itself() {
            return true;
        }
        if child.try_wait().map_or(true, |ended| ended.is_some()) {
            // Its last act may have been to say so.
            return notes.has_shown_itself();
        }
        if Instant::now() >= until {
            break;
        }
        std::thread::sleep(LOOK);
    }
    // On a Mac the child is not the app itself.
    let named = std::fs::read_to_string(notes.0.join(PROCESS)).ok();
    let named = named.and_then(|text| text.trim().parse().ok());
    let its_own = i32::try_from(child.id()).ok();
    let process = named.or(its_own).and_then(Pid::from_raw);
    for signal in [Signal::TERM, Signal::KILL] {
        if let Some(process) = process {
            let _ = kill_process(process, signal);
        }
        if ends_within(&mut child, MOMENT / 3).is_some() {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// The version before stands again. The other one is deleted.
fn go_back(
    package: Package,
    app: &Path,
    folder: &Folder,
    trying: &Trying,
    world: &dyn World,
) -> Result<(), Failure> {
    exchange(&folder.staged(package), app).map_err(|error| failed(&error))?;
    world.passed(Step::SwappedBack);
    let notes = Notes(folder.path());
    notes.fail(trying, &Failure::DoesNotStart(trying.to.clone()));
    let _ = folder.clear();
    let _ = notes.settle();
    world.passed(Step::Settled);
    Ok(())
}

/// The new version runs: the one before is kept, and what else is in the download goes beside the
/// app where the files of an earlier one are. Nothing here can undo the update.
fn keep(package: Package, app: &Path, folder: &Folder, world: &dyn World) {
    let staged = folder.staged(package);
    let _ = beside(package, app, &folder.next().join(package.top));
    if staged.exists() && place::remove(&folder.before()).is_ok() {
        let _ = std::fs::create_dir(folder.before())
            .and_then(|()| std::fs::rename(&staged, folder.before().join(package.app)));
    }
    let _ = folder.clear();
    let _ = place::remove(&folder.path().join(FAILED));
    let _ = Notes(folder.path()).settle();
    world.passed(Step::Settled);
}

/// The licences and the README of the version that runs now, if the app lies among those of the one
/// before, as it was unpacked.
fn beside(package: Package, app: &Path, top: &Path) -> io::Result<()> {
    let Some(folder) = app.parent() else {
        return Ok(());
    };
    let theirs = std::fs::read_to_string(folder.join("VERSION")).unwrap_or_default();
    if !theirs.starts_with("talia ") {
        return Ok(());
    }
    for entry in std::fs::read_dir(top)? {
        let entry = entry?;
        if entry.file_name() == package.app || !entry.file_type()?.is_file() {
            continue;
        }
        let to = folder.join(entry.file_name());
        if !std::fs::symlink_metadata(&to).is_ok_and(|about| !about.is_file()) {
            std::fs::rename(entry.path(), to)?;
        }
    }
    Ok(())
}

/// What a start of the app finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// It goes on.
    GoOn,
    /// It goes on, and [`runs`] is to be called when its window has been shown.
    Tell,
    /// This version had its starts. The one before is back under the app's name and is to be
    /// started in place of this one.
    Before,
}

/// To be asked by every start of the app that is the only one running, before its window is made.
#[must_use]
pub fn starting(package: Package, app: &Path, this: &str) -> Start {
    let Some(path) = Folder::of(app) else {
        return Start::GoOn;
    };
    let notes = Notes(&path);
    let Some(trying) = notes.trying() else {
        return Start::GoOn;
    };
    let is_new = trying.to == this;
    let folder = match Folder::take(app) {
        Ok(folder) => folder,
        // The watcher is there and sees to it.
        Err(_) if is_new => {
            let _ = write(
                &path.join(PROCESS),
                std::process::id().to_string().as_bytes(),
            );
            return Start::Tell;
        }
        Err(_) => return Start::GoOn,
    };
    if !is_new {
        // Cut off before the swap, or after it was undone. What lies there is not this app's.
        notes.fail(&trying, &Failure::CutOff(trying.to.clone()));
        let _ = folder.clear();
        let _ = notes.settle();
        return Start::GoOn;
    }
    if notes.has_shown_itself() {
        keep(package, app, &folder, &Here(package));
        return Start::GoOn;
    }
    // The watcher is gone. This is the first start it did not see, or the second.
    let second = path.join(SECOND);
    if second.exists() {
        let world = Here(package);
        return match go_back(package, app, &folder, &trying, &world) {
            Ok(()) => Start::Before,
            // There is nothing to go back to.
            Err(_) => Start::Tell,
        };
    }
    let _ = std::fs::rename(path.join(FIRST), second);
    Start::Tell
}

/// The window of the new version has been shown.
pub fn runs(package: Package, app: &Path) {
    let Some(path) = Folder::of(app) else {
        return;
    };
    for sign in [FIRST, SECOND] {
        let _ = place::remove(&path.join(sign));
    }
    // Without a watcher the rest is this app's to do.
    if let Ok(folder) = Folder::take(app)
        && Notes(&path).trying().is_some()
    {
        keep(package, app, &folder, &Here(package));
    }
}

/// The app under its name goes on in this process, after [`Start::Before`]. So whatever this one
/// holds, such as being the only one that runs, is free for it.
pub fn become_before(package: Package, app: &Path) -> io::Error {
    Command::new(package.program(app)).exec()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::super::LINUX;
    use super::*;

    const OLD: &str = "0.1.0";
    const NEW: &str = "0.2.0";
    const GOOD: &str = "rm -f \"$folder/first-start\" \"$folder/second-start\"";
    const BROKEN: &str = "exit 1";
    const HANGS: &str = "exec sleep 60";

    /// A program of `version` that says so, and writes down each of its starts.
    fn program(version: &str, then: &str) -> String {
        format!(
            "#!/bin/sh\n[ \"$1\" = {RELEASE} ] && echo 'talia {version}' && exit\n\
             home=$(dirname \"$0\"); folder=\"$home/.talia-desktop.update\"\n\
             echo {version} >>\"$home/starts\"\n{then}\n"
        )
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(path, runs).unwrap();
    }

    struct Tried {
        home: tempfile::TempDir,
        app: PathBuf,
        ready: Ready,
    }

    impl Tried {
        fn new(new: &str) -> Self {
            let home = tempfile::tempdir().unwrap();
            let app = home.path().join(LINUX.app);
            put(&app, &program(OLD, ""));
            let folder = Folder::take(&app).unwrap();
            put(&folder.staged(LINUX), new);
            let top = folder.next().join(LINUX.top);
            std::fs::write(top.join("VERSION"), format!("talia x\nrelease {NEW}\n")).unwrap();
            std::fs::write(top.join("README.md"), "new words").unwrap();
            let ready = Ready {
                version: NEW.to_owned(),
                seal: seal(&folder.next()).unwrap(),
            };
            Self { home, app, ready }
        }

        fn order(&self) -> Vec<u8> {
            let order = Order {
                version: self.ready.version.clone(),
                seal: self.ready.seal.to_hex(),
            };
            let mut line = serde_json::to_vec(&order).unwrap();
            line.push(b'\n');
            line
        }

        fn finish(&self, world: &dyn World) -> Outcome {
            finish(LINUX, &self.app, OLD, &self.order()[..], world)
        }

        /// The version under the app's name.
        fn version(&self) -> String {
            says(&self.app)
                .unwrap()
                .strip_prefix("talia ")
                .unwrap()
                .to_owned()
        }

        fn starts(&self) -> Vec<String> {
            let starts = std::fs::read_to_string(self.home.path().join("starts"));
            starts
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn folder(&self) -> Folder {
            Folder::take_idle(&self.app).unwrap()
        }
    }

    /// Starts scripts, and is cut off where it is told to.
    #[derive(Default)]
    struct Script {
        cut_at: Option<Step>,
        refuses: bool,
    }

    impl World for Script {
        fn verify(&self, _: &Path, _: &str) -> Result<(), Failure> {
            match self.refuses {
                true => Err(Failure::Signature("another team".to_owned())),
                false => Ok(()),
            }
        }

        fn start(&self, app: &Path) -> io::Result<Child> {
            let mut child = spawn(&mut alone(app))?;
            // Its line in the list is there before anybody looks.
            if says(app).is_some_and(|said| said.ends_with(OLD)) {
                child.wait()?;
            }
            Ok(child)
        }

        fn patience(&self) -> Duration {
            Duration::from_secs(2)
        }

        fn passed(&self, step: Step) {
            assert!(self.cut_at != Some(step), "cut off");
        }
    }

    #[test]
    fn the_new_version_takes_the_place_and_the_one_before_is_kept() {
        let tried = Tried::new(&program(NEW, GOOD));
        for name in ["README.md", "VERSION"] {
            std::fs::write(tried.home.path().join(name), "talia old words\n").unwrap();
        }
        assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
        assert_eq!(
            (tried.version().as_str(), tried.starts()),
            (NEW, vec![NEW.to_owned()])
        );
        let folder = tried.folder();
        let before = says(&folder.before().join(LINUX.app));
        assert_eq!(before.as_deref(), Some("talia 0.1.0"));
        assert!(!folder.next().exists() && !folder.path().join(TRYING).exists());
        let words = std::fs::read_to_string(tried.home.path().join("README.md"));
        assert_eq!(words.unwrap(), "new words");
        drop(folder);
        assert_eq!(starting(LINUX, &tried.app, NEW), Start::GoOn);
        assert_eq!(not_applied(&tried.app, NEW), None);
    }

    #[test]
    fn files_that_are_not_talias_are_left_alone_beside_it() {
        let tried = Tried::new(&program(NEW, GOOD));
        let readme = tried.home.path().join("README.md");
        std::fs::write(&readme, "mine").unwrap();
        assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
        assert_eq!(std::fs::read_to_string(readme).unwrap(), "mine");
        assert!(!tried.home.path().join("VERSION").exists());
    }

    #[test]
    fn a_version_that_ends_or_never_shows_itself_goes_back_and_is_not_started_again() {
        for new in [BROKEN, HANGS] {
            let tried = Tried::new(&program(NEW, new));
            let why = Failure::DoesNotStart(NEW.to_owned());
            assert_eq!(tried.finish(&Script::default()), Outcome::Before(why));
            assert_eq!(tried.version(), OLD);
            assert_eq!(tried.starts(), [NEW, OLD]);
            let failed = not_applied(&tried.app, OLD).unwrap();
            assert_eq!(failed.version, NEW);
            assert!(failed.why.contains("does not start") && !failed.told);
            told(&tried.app, &failed);
            assert!(not_applied(&tried.app, OLD).unwrap().told);
            // Said as long as it is the one from before it.
            assert_eq!(not_applied(&tried.app, "0.1.1"), None);
            assert!(!tried.folder().next().exists());
            assert_eq!(starting(LINUX, &tried.app, OLD), Start::GoOn);
        }
    }

    #[test]
    fn what_was_changed_since_it_was_checked_is_not_installed() {
        let tried = Tried::new(&program(NEW, GOOD));
        put(
            &Folder::take(&tried.app).unwrap().staged(LINUX),
            &program(NEW, "exit 0"),
        );
        assert_eq!(
            tried.finish(&Script::default()),
            Outcome::Before(Failure::Changed)
        );
        assert_eq!(
            (tried.version().as_str(), tried.starts()),
            (OLD, vec![OLD.to_owned()])
        );
        assert!(!tried.folder().next().exists());
        // The app refuses it as well, before it quits.
        let tried = Tried::new(&program(NEW, GOOD));
        put(
            &Folder::take(&tried.app).unwrap().staged(LINUX),
            &program(NEW, "exit 0"),
        );
        let refused = prepare(LINUX, &tried.app, OLD, &tried.ready, &Script::default());
        assert_eq!(refused.unwrap_err(), Failure::Changed);
    }

    #[test]
    fn an_older_version_another_signature_and_a_program_that_lies_are_not_installed() {
        let install = |tried: &Tried, this: &str, world: &Script| {
            let done = finish(LINUX, &tried.app, this, &tried.order()[..], world);
            assert_eq!(tried.version(), OLD);
            done
        };
        for this in [NEW, "0.3.0"] {
            let tried = Tried::new(&program(NEW, GOOD));
            let why = Failure::NotNewer(NEW.to_owned());
            assert_eq!(
                install(&tried, this, &Script::default()),
                Outcome::Before(why)
            );
        }
        let tried = Tried::new(&program(NEW, GOOD));
        let refuses = Script {
            refuses: true,
            ..Script::default()
        };
        let done = install(&tried, OLD, &refuses);
        assert!(matches!(done, Outcome::Before(Failure::Signature(_))));
        assert_eq!(tried.starts(), [OLD]);
        // Its file says the version, it says another one itself.
        let tried = Tried::new(&program("0.0.9", GOOD));
        let why = Failure::Version(NEW.to_owned());
        assert_eq!(
            install(&tried, OLD, &Script::default()),
            Outcome::Before(why)
        );
        // It is for another computer.
        let tried = Tried::new("\u{7f}ELF nothing");
        let why = Failure::DoesNotStart(NEW.to_owned());
        assert_eq!(
            install(&tried, OLD, &Script::default()),
            Outcome::Before(why)
        );
        assert_eq!(tried.starts(), [OLD]);
    }

    #[test]
    fn an_app_that_quits_otherwise_leaves_everything_as_it_is() {
        let tried = Tried::new(&program(NEW, GOOD));
        for from in [&b""[..], b"{", b"{}\n", &tried.order()[..10]] {
            let done = finish(LINUX, &tried.app, OLD, from, &Script::default());
            assert_eq!(done, Outcome::Left);
        }
        assert!(tried.starts().is_empty());
        assert!(tried.folder().next().exists());
    }

    /// What starts of the app come to after the watcher was cut off, as a person makes them: the
    /// version that shows its window in the end, and how many starts that took.
    fn settled(tried: &Tried, new_shows_itself: bool) -> (String, usize) {
        for start in 1..6 {
            let version = tried.version();
            match starting(LINUX, &tried.app, &version) {
                // It becomes the one under the app's name now.
                Start::Before => assert_eq!(tried.version(), OLD),
                // It ends without a window.
                Start::Tell if !new_shows_itself => {}
                Start::Tell => {
                    runs(LINUX, &tried.app);
                    return (version, start);
                }
                Start::GoOn => return (version, start),
            }
        }
        panic!("no version stays");
    }

    #[test]
    fn cut_off_anywhere_there_is_an_app_that_starts() {
        let steps = [
            Step::Checked,
            Step::Noted,
            Step::Swapped,
            Step::Started,
            Step::Runs,
            Step::SwappedBack,
            Step::Settled,
        ];
        for is_good in [true, false] {
            for step in steps {
                let new = if is_good { GOOD } else { BROKEN };
                let tried = Tried::new(&program(NEW, new));
                let world = Script {
                    cut_at: Some(step),
                    ..Script::default()
                };
                let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
                let (version, starts) = settled(&tried, is_good);
                let swapped = !matches!(step, Step::Checked | Step::Noted);
                let stays = if is_good && swapped { NEW } else { OLD };
                assert_eq!(version, stays, "{step:?} {is_good}");
                assert!(starts <= 4, "{step:?} {is_good}: {starts}");
                // Nothing is half done any more, and what did not hold is known.
                assert_eq!(settled(&tried, is_good), (stays.to_owned(), 1));
                drop(tried.folder());
                let failed = not_applied(&tried.app, OLD).is_some();
                assert_eq!(failed, stays == OLD && step != Step::Checked, "{step:?}");
            }
        }
    }

    #[test]
    fn where_nothing_can_be_written_down_nothing_is_swapped() {
        let tried = Tried::new(&program(NEW, GOOD));
        // In the place of the note: as a full disk, it cannot be written.
        let note = Folder::of(&tried.app).unwrap().join(FIRST);
        std::fs::create_dir_all(note.with_extension("new").join("x")).unwrap();
        std::fs::set_permissions(
            note.with_extension("new"),
            std::fs::Permissions::from_mode(0o500),
        )
        .unwrap();
        let done = tried.finish(&Script::default());
        assert!(
            matches!(done, Outcome::Before(Failure::Folder(_))),
            "{done:?}"
        );
        assert_eq!(
            (tried.version().as_str(), tried.starts()),
            (OLD, vec![OLD.to_owned()])
        );
        std::fs::set_permissions(
            note.with_extension("new"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }

    #[test]
    fn one_update_at_a_time() {
        let tried = Tried::new(&program(NEW, GOOD));
        let _other = Folder::take(&tried.app).unwrap();
        let refused = prepare(LINUX, &tried.app, OLD, &tried.ready, &Script::default());
        assert_eq!(refused.unwrap_err(), Failure::Busy);
    }

    #[test]
    fn the_app_is_found_from_its_program() {
        let bundle = Path::new("/Applications/talia.app");
        let program = bundle.join("Contents/MacOS/talia-native");
        assert_eq!(super::super::MAC.app_of(&program).as_deref(), Some(bundle));
        assert_eq!(super::super::MAC.app_of(Path::new("/x/talia-native")), None);
        let program = Path::new("/home/x/bin/talia-desktop");
        assert_eq!(LINUX.app_of(program).as_deref(), Some(program));
    }
}
