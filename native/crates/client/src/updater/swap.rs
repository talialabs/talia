//! SECURITY: the version that was fetched takes the place of the one that ran, and gives it back
//! when it does not start.
//!
//! The app that quits leaves a second process of itself, the watcher ([`finish`]). It waits until
//! the app is gone, looks once more at everything, writes down what it is about to do ([`Trying`]),
//! and swaps the two versions in one step. From then on the new version has one start to show its
//! window ([`runs`]); when it breaks off before, or does not within [`PATIENCE`], the two are swapped
//! back and the version before starts. One that ends well without a window, because the person quit
//! it at once or another app runs already, has shown neither: everything stays as it is, and its next
//! starts decide.
//!
//! The person may start the app at any time, also while the watcher is at work. Such a start must not
//! become the app that runs: the new version would hand over to it and end, and its own files may
//! still be swapped. So the watcher holds [`WATCHED`] from before the app quits until it has decided,
//! and a start that is not the watcher's own waits for that ([`is_watched`], [`wait_for_watcher`])
//! and goes on as the version that lies under the app's name then. On a Mac it does so out of the
//! Dock's sight ([`wait_apart`]): an app that starts beside another gets a second icon there.
//!
//! Where the server is a file of its own beside the app ([`super::pair`]), it is swapped first and
//! comes back last. So between the two steps it is always the version before that lies under the
//! app's name, and its next start puts its own server back before it does anything else.
//!
//! At every point there is an app that starts under the app's name. If the watcher itself is gone
//! (a power failure), the next start of the app finds that out ([`starting`]): it goes on from
//! where things stand, and a new version that has already had two starts without a window goes back
//! by itself. So nothing is ever started again and again.
//!
//! Removing [`FIRST`] is how the new version says that it runs. It needs no room on a full disk.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, BufRead, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde::{Deserialize, Serialize};

use super::pair::{Pair, Sums, Which};
use super::place::{self, Folder, failed};
use super::unpack::{Seal, seal};
use super::{Failure, Package, Ready, fetch};
use crate::first_run::Marker;
use crate::outside::socket;
use crate::{Store, releases};

/// The one argument of the watcher.
pub const WATCHER: &str = "--finish-update";
/// Prints `talia <version>` and ends, before anything of an app is made. Every later version has to
/// know it too: an update is asked with it whether it can be run here at all.
pub const RELEASE: &str = "--release-version";

/// The first argument of an app that the watcher starts. Every later version has to know it.
pub const STARTED: &str = "--started-by-update";

/// Locked by the watcher for as long as it runs.
const WATCHED: &str = "watched";
const TRYING: &str = "trying.json";
const FAILED: &str = "failed.json";
/// Lies there until the new version has shown its window, under the second name from its second
/// start on.
const FIRST: &str = "first-start";
const SECOND: &str = "second-start";
/// The process of the new version.
const PROCESS: &str = "process";
/// The new version ended by itself and well, without having shown its window.
const LEFT: &str = "left";
/// What a download says it is. A server reads the one beside it, once, when it starts.
const VERSION: &str = "VERSION";

/// How long a new version may take to show its window.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long the app may take to be gone, a program to say its version, and one that is told to end.
const MOMENT: Duration = Duration::from_secs(15);
/// How long another start waits for the watcher: longer than all that it waits for itself.
pub const DECIDES: Duration = Duration::from_secs(180);
const LOOK: Duration = Duration::from_millis(50);
const OPEN: &str = "/usr/bin/open";
/// How long the system has to count no app before one is started. The Dock hears later than others that
/// one has ended: with 0.4 s between the two there was a second icon, with 0.5 s and more there was none.
const QUIET: Duration = Duration::from_secs(1);
/// How long that is waited for.
const LEAVES: Duration = Duration::from_secs(5);
/// Made longer by each start of the person that ends because of an update ([`Presses`]).
const PRESSED: &str = "pressed";
/// How long an app may take from its start until it has the place of the app that runs. The watcher stays
/// that long for one that it started last, and to see whether a start by the person was taken for it.
const COMES: Duration = Duration::from_secs(15);
/// In the surroundings of a start that waits for the watcher as a process of its own ([`wait_apart`]).
pub const APART: &str = "TALIA_WAITS_FOR_UPDATE";

/// Written before the swap, removed when it is settled. As upstream's `desktop-update-install.json`
/// it says all by itself: an app of `from` that finds it knows that `to` did not hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Trying {
    from: String,
    to: String,
    /// The servers of the two, where one is swapped along with the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Sums>,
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
    /// Only where the server is a file of its own.
    ServerSwapped,
    Swapped,
    Started,
    Runs,
    /// The app; its server follows.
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
    /// Returns when the app that was started last holds the place of the app that runs, has ended, or
    /// takes too long. The watcher stays until then: a start by the person that waits for it would
    /// else become the app beside the one that is just starting.
    fn until_it_runs(&self, _started: &mut Child) {}
    /// Whether that process ends as the app does. Else only [`LEFT`] says that it ended well.
    fn ends_as_the_app(&self) -> bool {
        true
    }
    fn patience(&self) -> Duration {
        PATIENCE
    }
    /// Whether nobody has touched the computer since the start. Behind a locked or sleeping screen a
    /// window gets no frame, whatever the version is like; nothing here can tell that from a person
    /// who only looks on, so what is said then ([`Failure::Unseen`]) leaves it open.
    fn is_deserted(&self) -> bool {
        false
    }
    /// Whether a server that this app did not start runs from the file `server`.
    fn is_served(&self, _server: &Path) -> bool {
        false
    }
    /// The same for going back: nor one that an app started which is gone. That one runs on, and
    /// nobody would ever end it if the app that comes back started none because of it.
    fn is_somebodys(&self, server: &Path) -> bool {
        self.is_served(server)
    }
    /// Puts each of two files in the other's place, in one step.
    ///
    /// # Errors
    /// When nothing was changed.
    fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
        place::exchange(one, other)
    }
    /// How long another updater may keep the folder, and a server that ends its program.
    fn moment(&self) -> Duration {
        MOMENT
    }
    /// The app that ran, or one that was started, has ended just now.
    fn ended(&self) {}
    fn passed(&self, _step: Step) {}
}

/// This computer.
pub struct Here {
    package: Package,
    /// How long nobody has touched it. None where that is not known.
    idle: fn() -> Option<Duration>,
    /// The process of the server that ends with the app.
    ours: Option<u32>,
    /// Where an app notes the server that it started.
    store: Option<Store>,
    /// When the last app was seen to end.
    ended: Cell<Instant>,
}

impl Here {
    #[must_use]
    pub fn new(package: Package) -> Self {
        Self {
            package,
            idle: || None,
            ours: None,
            store: None,
            ended: Cell::new(Instant::now()),
        }
    }

    #[must_use]
    pub fn ours(self, ours: Option<u32>) -> Self {
        Self { ours, ..self }
    }

    #[must_use]
    pub fn store(self, store: Store) -> Self {
        Self {
            store: Some(store),
            ..self
        }
    }

    #[must_use]
    pub fn idle(self, idle: fn() -> Option<Duration>) -> Self {
        Self { idle, ..self }
    }
}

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
        .env_remove("DESKTOP_STARTUP_ID")
        // `open` hands its surroundings on: the app would take itself for the process that waits.
        .env_remove(APART);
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

/// Whether macOS counts talia among the apps that run. Not when that cannot be found out.
fn is_counted() -> bool {
    let mut ask = alone(Path::new("/usr/bin/lsappinfo"));
    ask.args(["find", "bundleID=dev.talialabs.talia.native"]);
    let Ok(mut child) = ask.stdout(Stdio::piped()).spawn() else {
        return false;
    };
    if ends_within(&mut child, MOMENT / 15) != Some(true) {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    let said = child.stdout.take().and_then(short);
    said.is_some_and(|said| !said.trim().is_empty())
}

/// How an app is started on a Mac: beside no other. One that starts while another is still counted, or
/// went only just before, gets an icon of its own in the Dock, and the one that is kept there stays
/// without its dot.
struct Opener<'a> {
    /// The system's `open`.
    open: &'a Path,
    is_counted: &'a dyn Fn() -> bool,
    /// Whether an app runs that has the place of the app.
    runs: &'a dyn Fn() -> bool,
    /// How long none was there before one is started.
    quiet: Duration,
    /// How long that is waited for.
    patience: Duration,
    /// When the last one is known to have ended.
    ended: Instant,
}

impl Opener<'_> {
    /// The presses until then, once no app was there for that long. None when one stays.
    fn until_alone(&self, app: &Path) -> Option<Presses> {
        let until = Instant::now() + self.patience;
        let mut last = self.ended;
        let mut known = Presses::until_now(app);
        // One of just before. After this only whether there are more is asked, not when they came.
        if let Some(pressed) = known.ago().and_then(|ago| Instant::now().checked_sub(ago)) {
            last = last.max(pressed);
        }
        loop {
            // Read before the clock is: what comes later is not among them, and counts for the start.
            let presses = Presses::until_now(app);
            if (self.is_counted)() || presses.has_more_than(&known) {
                last = Instant::now();
            }
            known = presses;
            if last.elapsed() >= self.quiet {
                return Some(known);
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(LOOK);
        }
    }

    fn opens(&self, options: &[&str], app: &Path, given: &[OsString]) -> io::Result<Child> {
        let mut open = alone(self.open);
        open.args(options).arg(app);
        if !given.is_empty() {
            open.arg("--args").args(given);
        }
        spawn(&mut open)
    }

    /// Starts `app`. The process ends no sooner than it.
    ///
    /// A press may still come between the last look and the start. So the system is not told to start
    /// one beside another (`-n`): it then takes the start by the press for the app, which ends at once
    /// and leaves its mark ([`wait_apart`]), and the app is started once more. In the end, and where
    /// another app stays, it is started all the same: a second icon is better than no app.
    fn start(&self, app: &Path, given: &[OsString]) -> io::Result<Child> {
        for _ in 0..3 {
            let Some(before) = self.until_alone(app) else {
                break;
            };
            let mut child = self.opens(&["-W"], app, given)?;
            let goes_on = || matches!(child.try_wait(), Ok(None));
            // One that has the place of the app is no start by a press, and one that made way has ended.
            until_runs(self.runs, goes_on, COMES);
            let is_taken = Presses::until_now(app).has_more_than(&before);
            if !is_taken || matches!(child.try_wait(), Ok(None)) {
                return Ok(child);
            }
        }
        self.opens(&["-n", "-W"], app, given)
    }
}

/// The starts of the person that ended because of an update, as their mark has them: a letter for
/// each. Whether there was another is never asked of a clock: the time of a file may lie behind the
/// one that the start took, and the computer's clock can be set.
#[derive(Debug, PartialEq, Eq)]
struct Presses(Option<(u64, Option<SystemTime>)>);

impl Presses {
    fn until_now(app: &Path) -> Self {
        let mark = Folder::seen(app).map(|folder| folder.join(PRESSED));
        let about = mark.and_then(|mark| std::fs::symlink_metadata(mark).ok());
        Self(about.map(|about| (about.len(), about.modified().ok())))
    }

    /// Any change is one: the folder may have been emptied between, and a version from before writes
    /// the same letter again. A mark that is gone is none.
    fn has_more_than(&self, before: &Self) -> bool {
        self.0.is_some() && self != before
    }

    /// How long ago the last one was. One from the future, where the clock was set back, was just now.
    fn ago(&self) -> Option<Duration> {
        let (_, when) = self.0?;
        Some(when?.elapsed().unwrap_or_default())
    }
}

/// Has macOS start the app, so that it is one like any other: its window comes to the front, and what
/// the person allowed talia holds for it. Where one starts already, that one comes forward.
#[must_use]
pub fn open(app: &Path, given: &[OsString]) -> bool {
    let opener = Opener {
        open: Path::new(OPEN),
        is_counted: &is_counted,
        runs: &|| false,
        quiet: QUIET,
        patience: LEAVES,
        ended: Instant::now(),
    };
    opener.until_alone(app);
    let opened = opener.opens(&[], app, given);
    opened.is_ok_and(|mut open| {
        let ended = ends_within(&mut open, MOMENT);
        if ended.is_none() {
            let _ = open.kill();
            let _ = open.wait();
        }
        ended == Some(true)
    })
}

/// Whether this user still sits at the Mac: its console is given back at a sign-out. A plain process
/// is not ended by that, and must not wait on.
#[must_use]
pub fn is_signed_in() -> bool {
    use std::os::unix::fs::MetadataExt as _;

    let console = std::fs::metadata("/dev/console");
    console.is_ok_and(|console| console.uid() == rustix::process::geteuid().as_raw())
}

/// Whether `runs` said so three times in a row, before `limit` and while `goes_on`. A start that only
/// looks holds the place of the app for a moment.
fn until_runs(runs: impl Fn() -> bool, mut goes_on: impl FnMut() -> bool, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    let mut held = 0;
    while Instant::now() < until && goes_on() {
        held = if runs() { held + 1 } else { 0 };
        if held == 3 {
            return true;
        }
        std::thread::sleep(LOOK);
    }
    false
}

/// One more press. Where its letter cannot be written, as on a full disk, the mark has another time at
/// least, which is a change as well.
fn leave_mark(folder: &Path, letter: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut mark = { OpenOptions::new() }
        .create(true)
        .append(true)
        .open(folder.join(PRESSED))?;
    letter(&mut mark).or_else(|_| mark.set_modified(SystemTime::now()))
}

/// Has another process of the app wait for the watcher, with what this start was given, so that this
/// one can end. The system does not count that one, and it never becomes the app: it hands over what
/// it was given to the one that runs, or has the system start one ([`open`]).
///
/// # Errors
/// When it cannot be started.
pub fn wait_apart(app: &Path, program: &Path, given: &[OsString]) -> io::Result<()> {
    // The updater can do without it.
    if let Some(folder) = Folder::seen(app) {
        let _ = leave_mark(&folder, |mark| mark.write_all(b"1"));
    }
    spawn(alone(program).args(given).env(APART, "1")).map(drop)
}

impl World for Here {
    fn verify(&self, app: &Path, version: &str) -> Result<(), Failure> {
        super::signature::verify(app, version)
    }

    fn start(&self, app: &Path) -> io::Result<Child> {
        if cfg!(target_os = "macos") {
            // Through the system, so that it is an app like any other. It waits for the app's end.
            let given = [OsString::from(STARTED)];
            let runs = || self.store.as_ref().is_some_and(socket::is_running);
            let opener = Opener {
                open: Path::new(OPEN),
                is_counted: &is_counted,
                runs: &runs,
                quiet: QUIET,
                patience: LEAVES,
                ended: self.ended.get(),
            };
            opener.start(app, &given)
        } else {
            spawn(alone(&self.package.program(app)).arg(STARTED))
        }
    }

    fn ended(&self) {
        self.ended.set(Instant::now());
    }

    fn until_it_runs(&self, started: &mut Child) {
        // Elsewhere there is no harm in it: whichever comes second hands over and ends.
        if let Some(store) = self.store.as_ref().filter(|_| cfg!(target_os = "macos")) {
            let goes_on = || matches!(started.try_wait(), Ok(None));
            until_runs(|| socket::is_running(store), goes_on, COMES);
        }
    }

    fn is_deserted(&self) -> bool {
        // The press that began the update was a touch, a moment before.
        (self.idle)().is_some_and(|idle| idle + MOMENT >= PATIENCE)
    }

    fn is_served(&self, server: &Path) -> bool {
        super::pair::is_served(server, self.ours)
    }

    fn is_somebodys(&self, server: &Path) -> bool {
        let marker = self.store.as_ref().map(Marker::read).unwrap_or_default();
        let is_gone = |app: u32| {
            let app = i32::try_from(app).ok().and_then(Pid::from_raw);
            app.is_some_and(|app| test_kill_process(app) == Err(Errno::SRCH))
        };
        let left = marker.pid.filter(|_| marker.by.is_some_and(is_gone));
        super::pair::is_served(server, left)
    }

    /// `open -W` succeeds however the app ended.
    fn ends_as_the_app(&self) -> bool {
        !cfg!(target_os = "macos")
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
        for old in [FIRST, SECOND, PROCESS, LEFT] {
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
        for old in [FIRST, SECOND, PROCESS, LEFT, TRYING] {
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
    let failed: NotApplied = read(&Folder::seen(app)?.join(FAILED))?;
    (failed.from == this && releases::offered(this, &failed.version)).then_some(failed)
}

/// The person is told of it now, and not again at every start.
pub fn told(app: &Path, failed: &NotApplied) {
    let failed = NotApplied {
        told: true,
        ..failed.clone()
    };
    if let (Some(folder), Ok(bytes)) = (Folder::seen(app), serde_json::to_vec(&failed)) {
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

/// Whether what lies ready is what was checked, all of it still true. Answers with the server that is
/// swapped along with the app, where there is one.
fn check(
    package: Package,
    app: &Path,
    folder: &Folder,
    (this, ready): (&str, &Ready),
    world: &dyn World,
) -> Result<Option<Pair>, Failure> {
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
        Some(said) if said == format!("talia {}", ready.version) => {}
        Some(_) => return Err(Failure::Version(ready.version.clone())),
        None => return Err(Failure::DoesNotStart(ready.version.clone())),
    }
    match super::pair::server(package, app) {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(None),
        Err(_) => {
            return Err(Failure::Place(
                "the server `talia` beside it cannot be read",
            ));
        }
    }
    let pair = Pair::of(package, app, &staged);
    if let Some(pair) = &pair {
        pair.check(&ready.version)?;
    }
    Ok(pair)
}

/// Whether the server beside the app is the one of `wanted`, put there if it was not.
fn follows(
    (package, app): (Package, &Path),
    folder: &Folder,
    (trying, wanted): (&Trying, Which),
    world: &dyn World,
) -> bool {
    let Some(sums) = &trying.server else {
        return true;
    };
    Pair::of(package, app, &folder.staged(package))
        .is_none_or(|pair| pair.follow(sums, wanted, world))
}

/// What a program answers to [`RELEASE`]. None when it does not run here.
fn says(program: &Path) -> Option<String> {
    answers(program, &[RELEASE]).map(|(said, _)| said)
}

/// What a program prints, and what beside that. None when it does not run here or fails.
pub(super) fn answers(program: &Path, given: &[&str]) -> Option<(String, String)> {
    let mut asked = alone(program);
    asked.args(given);
    let mut child = spawn(asked.stdout(Stdio::piped()).stderr(Stdio::piped())).ok()?;
    let ended = ends_within(&mut child, MOMENT);
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    ended.filter(|succeeded| *succeeded)?;
    let said = short(child.stdout.take()?)?;
    Some((said, short(child.stderr.take()?).unwrap_or_default()))
}

fn short(output: impl io::Read) -> Option<String> {
    let mut said = String::new();
    output.take(1_024).read_to_string(&mut said).ok()?;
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

/// The mark of the watcher in `folder`. The one before may still be about to end.
fn watched(folder: &Path) -> Result<File, Failure> {
    let mark = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(folder.join(WATCHED))
        .map_err(|error| failed(&error))?;
    let until = Instant::now() + MOMENT;
    loop {
        match mark.try_lock() {
            Ok(()) => return Ok(mark),
            Err(TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(LOOK),
            Err(TryLockError::WouldBlock) => return Err(Failure::Busy),
            Err(TryLockError::Error(error)) => return Err(failed(&error)),
        }
    }
}

/// Whether a watcher is there. While the app runs it only waits for its end; to be asked by a start
/// that found no app running.
#[must_use]
pub fn is_watched(app: &Path) -> bool {
    let mark = Folder::seen(app).and_then(|folder| File::open(folder.join(WATCHED)).ok());
    // Shared: two starts that look at once are no watcher to each other.
    mark.is_some_and(|mark| matches!(mark.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

/// Returns when the watcher is gone, or after `patience` with false.
#[must_use]
pub fn wait_for_watcher(app: &Path, patience: Duration) -> bool {
    wait_while(app, patience, || true)
}

/// The same, and with false as soon as `goes_on` says no.
#[must_use]
pub fn wait_while(app: &Path, patience: Duration, goes_on: impl Fn() -> bool) -> bool {
    let until = Instant::now() + patience;
    while is_watched(app) {
        if Instant::now() >= until || !goes_on() {
            return false;
        }
        std::thread::sleep(LOOK);
    }
    true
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
    let pair = check(package, app, &folder, (this, ready), world)?;
    if pair.is_some_and(|pair| world.is_served(&pair.installed)) {
        return Err(Failure::Served);
    }
    // It is handed over locked, as the watcher's output: so there is no moment without it, and the
    // system lets go of it however the watcher ends. What the watcher starts does not get it.
    let mark = watched(folder.path())?;
    drop(folder);
    let mut watcher = alone(&package.program(app));
    let mut child = watcher
        .arg(WATCHER)
        .stdin(Stdio::piped())
        .stdout(mark)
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
    /// The new version is in its place and ended well before it had shown its window. Its next start
    /// goes on from there.
    Undecided,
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
    world.ended();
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
        Ok(Shows::Now) => Outcome::Runs,
        Ok(Shows::AndEnded) => {
            start_last(app, world);
            Outcome::Runs
        }
        Ok(Shows::NotYet) => Outcome::Undecided,
        Err(why) => {
            start_last(app, world);
            Outcome::Before(why)
        }
    }
}

/// Nothing is decided any more by how this one goes.
fn start_last(app: &Path, world: &dyn World) {
    world.ended();
    if let Ok(mut started) = world.start(app) {
        world.until_it_runs(&mut started);
    }
}

/// A new version that stays.
enum Shows {
    /// It runs.
    Now,
    /// It has run, and was ended at that moment.
    AndEnded,
    /// It ended well before it had shown its window.
    NotYet,
}

/// Swaps the two, and back when the new version does not show itself.
fn install(
    package: Package,
    app: &Path,
    (this, ready): (&str, &Ready),
    world: &dyn World,
) -> Result<Shows, Failure> {
    let mut trying = Trying {
        from: this.to_owned(),
        to: ready.version.clone(),
        server: None,
    };
    let until = Instant::now() + world.moment();
    let folder = loop {
        match Folder::take_idle(app) {
            Err(Failure::Busy) if Instant::now() < until => std::thread::sleep(LOOK),
            Ok(folder) => break folder,
            Err(why) => {
                // For the app that comes back to say. What else is in the folder is another's.
                if let Some(path) = Folder::seen(app) {
                    Notes(&path).fail(&trying, &why);
                }
                return Err(why);
            }
        }
    };
    let notes = Notes(folder.path());
    let staged = folder.staged(package);
    let swapped = check(package, app, &folder, (this, ready), world).and_then(|pair| {
        world.passed(Step::Checked);
        if let Some(pair) = &pair {
            // The one of the app is gone with it. Another may have been started since the press.
            while world.is_served(&pair.installed) {
                if Instant::now() >= until {
                    return Err(Failure::Served);
                }
                std::thread::sleep(LOOK);
            }
            trying.server = Some(pair.sums().map_err(|error| failed(&error))?);
        }
        notes.begin(&trying).map_err(|error| failed(&error))?;
        world.passed(Step::Noted);
        if let Some(pair) = &pair {
            let swapped = world.exchange(&pair.staged, &pair.installed);
            swapped.map_err(|error| failed(&error))?;
            world.passed(Step::ServerSwapped);
        }
        let swapped = world.exchange(&staged, app);
        swapped.map_err(|error| failed(&error))
    });
    if let Err(why) = swapped {
        notes.fail(&trying, &why);
        // Else the server before still lies in the folder, and the app that comes back tries again.
        if follows((package, app), &folder, (&trying, Which::Before), world) {
            let _ = folder.clear();
            let _ = notes.settle();
        }
        return Err(why);
    }
    world.passed(Step::Swapped);
    let why = match starts(app, &notes, world) {
        Shown::Yes(shows) => {
            world.passed(Step::Runs);
            keep(package, app, &folder, &trying, world);
            return Ok(shows);
        }
        Shown::NotYet => return Ok(Shows::NotYet),
        Shown::No => Failure::DoesNotStart(ready.version.clone()),
        Shown::Unseen => Failure::Unseen(ready.version.clone()),
    };
    go_back(package, app, &folder, (&trying, &why), world)?;
    Err(why)
}

/// Whether a new version has shown itself.
enum Shown {
    Yes(Shows),
    /// It ended well before it had.
    NotYet,
    No,
    /// It ran, and nobody could have seen its window.
    Unseen,
}

/// Starts the new version and waits until it has shown itself. When it does not, it is ended.
fn starts(app: &Path, notes: &Notes<'_>, world: &dyn World) -> Shown {
    let Ok(mut child) = world.start(app) else {
        return Shown::No;
    };
    world.passed(Step::Started);
    let until = Instant::now() + world.patience();
    loop {
        let ended = child.try_wait();
        // Looked at after its end: its last act may have been to say so.
        if notes.has_shown_itself() {
            return Shown::Yes(Shows::Now);
        }
        match ended {
            Ok(None) => {}
            Ok(Some(how))
                if how.success() && (world.ends_as_the_app() || notes.0.join(LEFT).exists()) =>
            {
                return Shown::NotYet;
            }
            Ok(Some(_)) | Err(_) => return Shown::No,
        }
        if Instant::now() >= until {
            break;
        }
        std::thread::sleep(LOOK);
    }
    let deserted = world.is_deserted();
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
    // In the last moment before it was ended. Its server may have taken up the data since.
    if notes.has_shown_itself() {
        return Shown::Yes(Shows::AndEnded);
    }
    if deserted { Shown::Unseen } else { Shown::No }
}

/// The version before stands again, first the app and then its server. The other one is deleted.
fn go_back(
    package: Package,
    app: &Path,
    folder: &Folder,
    (trying, why): (&Trying, &Failure),
    world: &dyn World,
) -> Result<(), Failure> {
    let swapped = world.exchange(&folder.staged(package), app);
    swapped.map_err(|error| failed(&error))?;
    world.passed(Step::SwappedBack);
    let notes = Notes(folder.path());
    notes.fail(trying, why);
    // Else the app that is back finds the note and tries again.
    if follows((package, app), folder, (trying, Which::Before), world) {
        let _ = folder.clear();
        let _ = notes.settle();
    }
    world.passed(Step::Settled);
    Ok(())
}

/// The new version runs: the one before is deleted, and what else is in the download goes beside the
/// app where the files of an earlier one are. Nothing here can undo the update.
fn keep(package: Package, app: &Path, folder: &Folder, trying: &Trying, world: &dyn World) {
    if !follows((package, app), folder, (trying, Which::New), world) {
        return;
    }
    let versions = (trying.from.as_str(), trying.to.as_str());
    let _ = beside(package, app, &folder.next().join(package.top), versions);
    let _ = folder.clear();
    // Where an earlier updater kept it.
    let _ = place::remove(&folder.before());
    let _ = place::remove(&folder.path().join(FAILED));
    let _ = Notes(folder.path()).settle();
    world.passed(Step::Settled);
}

/// The first line of a README, which names the download it is of, without its version.
fn names(readme: &Path, version: &str) -> Option<String> {
    let text = std::fs::read_to_string(readme).ok()?;
    let line = text.lines().next()?;
    line.contains(version).then(|| line.replace(version, ""))
}

/// Whether the files in `folder`, where the app lies, are those of the version before, as it was
/// unpacked. Another download of talia may lie there too, and has files of the same names: only a
/// README of this download and of the version before says that they are the app's.
fn are_the_apps(folder: &Path, top: &Path, (from, to): (&str, &str)) -> bool {
    let theirs = names(&folder.join("README.md"), from);
    theirs.is_some() && theirs == names(&top.join("README.md"), to)
}

fn may_be_replaced(file: &Path) -> bool {
    !std::fs::symlink_metadata(file).is_ok_and(|about| !about.is_file())
}

/// The licences and the README of the version that runs now, where those of the one before are.
fn beside(package: Package, app: &Path, top: &Path, versions: (&str, &str)) -> io::Result<()> {
    let Some(folder) = app.parent() else {
        return Ok(());
    };
    if !are_the_apps(folder, top, versions) {
        return Ok(());
    }
    for entry in std::fs::read_dir(top)? {
        let entry = entry?;
        // The server there is the one before, or one that this app never had.
        let is_program = [package.app, package.beside]
            .iter()
            .any(|one| entry.file_name() == *one);
        if is_program || !entry.file_type()?.is_file() {
            continue;
        }
        let to = folder.join(entry.file_name());
        if may_be_replaced(&to) {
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
pub fn starting(package: Package, app: &Path, this: &str, world: &dyn World) -> Start {
    let Some(path) = Folder::seen(app) else {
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
        if follows((package, app), &folder, (&trying, Which::Before), world) {
            let _ = folder.clear();
            let _ = notes.settle();
        }
        return Start::GoOn;
    }
    // First: its server may have taken up the data then, and the version before never comes back.
    if notes.has_shown_itself() {
        keep(package, app, &folder, &trying, world);
        return Start::GoOn;
    }
    if !follows((package, app), &folder, (&trying, Which::New), world) {
        // Its server cannot be had: then both go back.
        let why = Failure::CutOff(trying.to.clone());
        return match go_back(package, app, &folder, (&trying, &why), world) {
            Ok(()) => Start::Before,
            Err(_) => Start::Tell,
        };
    }
    // The watcher is gone. This is the first start it did not see, or the second.
    let second = path.join(SECOND);
    let had_both = second.exists();
    // Where not even this can be written down, the version could not say that it runs either, and
    // would never start its server ([`runs`]).
    if had_both || std::fs::rename(path.join(FIRST), second).is_err() {
        let why = match had_both {
            true => Failure::DoesNotStart(trying.to.clone()),
            false => Failure::CutOff(trying.to.clone()),
        };
        return match go_back(package, app, &folder, (&trying, &why), world) {
            Ok(()) => Start::Before,
            // There is nothing to go back to.
            Err(_) => Start::Tell,
        };
    }
    Start::Tell
}

/// The `VERSION` of the new version, where the one beside the app is to become it.
fn version_beside(package: Package, app: &Path, path: &Path) -> Option<Vec<u8>> {
    let trying = Notes(path).trying()?;
    let top = place::next(path).join(package.top);
    let are_its = are_the_apps(app.parent()?, &top, (&trying.from, &trying.to));
    { std::fs::read(top.join(VERSION)).ok() }.filter(|_| are_its)
}

/// The window of the new version has been shown. False when that could not be written down for good:
/// then the version before may still come back, and no server of this one may touch the data.
#[must_use]
pub fn runs(package: Package, app: &Path) -> bool {
    let Some(path) = Folder::seen(app) else {
        return false;
    };
    // Read before it is said: from then on the watcher moves these files.
    let version = version_beside(package, app, &path);
    let is_said = [FIRST, SECOND]
        .iter()
        .try_for_each(|sign| place::remove(&path.join(sign)))
        // A loss of power would bring them back.
        .and_then(|()| File::open(&path)?.sync_all());
    if is_said.is_err() {
        return false;
    }
    // Not left to the watcher: the app starts its server now, which would read the one before.
    let beside = app.with_file_name(VERSION);
    if let Some(version) = version.filter(|_| may_be_replaced(&beside)) {
        let made = path.join(VERSION);
        let _ = write(&made, &version).and_then(|()| std::fs::rename(&made, &beside));
    }
    // Without a watcher the rest is this app's to do.
    if let Ok(folder) = Folder::take(app)
        && let Some(trying) = Notes(&path).trying()
    {
        keep(package, app, &folder, &trying, &Here::new(package));
    }
    true
}

/// Whether the server beside the app is not the one of the other version, which an update that could
/// neither be finished nor undone would leave there. Asked after [`starting`]: such a server is not
/// to be started, because it may change the data for a version that is not there.
#[must_use]
pub fn has_its_server(package: Package, app: &Path, this: &str) -> bool {
    let trying = Folder::seen(app).and_then(|folder| Notes(&folder).trying());
    let Some(trying) = trying else {
        return true;
    };
    let wanted = if trying.to == this {
        Which::New
    } else {
        Which::Before
    };
    let pair = Pair::of(package, app, app);
    let (Some(sums), Some(pair)) = (&trying.server, pair) else {
        return true;
    };
    pair.is_whole(sums, wanted)
}

/// This version ends well: the person quit it, or another app runs already and was handed what this
/// one was given. If it is a new one that has not shown its window yet, that says nothing about it.
pub fn leaves(app: &Path, this: &str) {
    if let Some(path) = Folder::seen(app)
        && Notes(&path).trying().is_some_and(|one| one.to == this)
    {
        let _ = write(&path.join(LEFT), b"");
    }
}

/// The app under its name goes on in this process, after [`Start::Before`]. So whatever this one
/// holds, such as being the only one that runs, is free for it.
pub fn become_before(package: Package, app: &Path) -> io::Error {
    Command::new(package.program(app)).exec()
}

#[cfg(test)]
pub(super) mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::super::LINUX;
    use super::*;

    pub(in crate::updater) const OLD: &str = "0.1.0";
    pub(in crate::updater) const NEW: &str = "0.2.0";
    pub(in crate::updater) const GOOD: &str =
        "rm -f \"$folder/first-start\" \"$folder/second-start\"";
    pub(in crate::updater) const BROKEN: &str = "exit 1";
    const HANGS: &str = "exec sleep 60";

    /// A program of `version` that says so, and writes down each of its starts.
    pub(in crate::updater) fn program(version: &str, then: &str) -> String {
        format!(
            "#!/bin/sh\n[ \"$1\" = {RELEASE} ] && echo 'talia {version}' && exit\n\
             home=$(dirname \"$0\"); folder=\"$home/.talia-desktop.update\"\n\
             echo {version} >>\"$home/starts\"\n{then}\n"
        )
    }

    pub(in crate::updater) fn readme(version: &str) -> String {
        format!("# talia {version} for the Linux desktop, x64\n\nWords.\n")
    }

    pub(in crate::updater) fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let runs = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(path, runs).unwrap();
    }

    pub(in crate::updater) struct Tried {
        pub(in crate::updater) home: tempfile::TempDir,
        pub(in crate::updater) app: PathBuf,
        pub(in crate::updater) ready: Ready,
    }

    impl Tried {
        pub(in crate::updater) fn new(new: &str) -> Self {
            let home = tempfile::tempdir().unwrap();
            let app = home.path().join(LINUX.app);
            put(&app, &program(OLD, ""));
            let folder = Folder::take(&app).unwrap();
            put(&folder.staged(LINUX), new);
            let top = folder.next().join(LINUX.top);
            std::fs::write(top.join("VERSION"), format!("talia x\nrelease {NEW}\n")).unwrap();
            std::fs::write(top.join("README.md"), readme(NEW)).unwrap();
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

        pub(in crate::updater) fn finish(&self, world: &dyn World) -> Outcome {
            finish(LINUX, &self.app, OLD, &self.order()[..], world)
        }

        /// The version under the app's name.
        pub(in crate::updater) fn version(&self) -> String {
            says(&self.app)
                .unwrap()
                .strip_prefix("talia ")
                .unwrap()
                .to_owned()
        }

        pub(in crate::updater) fn starts(&self) -> Vec<String> {
            let starts = std::fs::read_to_string(self.home.path().join("starts"));
            starts
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        pub(in crate::updater) fn folder(&self) -> Folder {
            Folder::take_idle(&self.app).unwrap()
        }
    }

    /// Starts scripts, and is cut off where it is told to.
    #[derive(Default)]
    pub(in crate::updater) struct Script {
        cut_at: Option<Step>,
        refuses: bool,
        deserted: bool,
        /// As on a Mac, where the process that is started does not end as the app does.
        opens: bool,
        /// How many starts through the system's `open` go to a press, which ends at once.
        taken: usize,
        /// Whether the server beside the app is somebody's after so many swaps of two files.
        served: Option<fn(usize) -> bool>,
        /// Which swaps of two files do not work, counted from 1.
        stuck: Option<fn(usize) -> bool>,
        swaps: Cell<usize>,
        /// How often an app that was started last was waited for.
        stayed: Cell<usize>,
    }

    impl Script {
        pub(in crate::updater) fn cut_at(step: Step) -> Self {
            Self {
                cut_at: Some(step),
                ..Self::default()
            }
        }

        pub(in crate::updater) fn stuck(stuck: fn(usize) -> bool) -> Self {
            Self {
                stuck: Some(stuck),
                ..Self::default()
            }
        }

        pub(in crate::updater) fn served(served: fn(usize) -> bool) -> Self {
            Self {
                served: Some(served),
                ..Self::default()
            }
        }
    }

    impl World for Script {
        fn verify(&self, _: &Path, _: &str) -> Result<(), Failure> {
            match self.refuses {
                true => Err(Failure::Signature("another team".to_owned())),
                false => Ok(()),
            }
        }

        fn start(&self, app: &Path) -> io::Result<Child> {
            let mut child = match self.taken {
                0 => spawn(&mut alone(app))?,
                taken => through_open(app, taken)?,
            };
            // Its line in the list is there before anybody looks.
            if says(app).is_some_and(|said| said.ends_with(OLD)) {
                child.wait()?;
            }
            Ok(child)
        }

        fn until_it_runs(&self, started: &mut Child) {
            assert!(started.id() > 0);
            self.stayed.set(self.stayed.get() + 1);
        }

        fn ends_as_the_app(&self) -> bool {
            !self.opens
        }

        fn patience(&self) -> Duration {
            Duration::from_secs(2)
        }

        fn is_deserted(&self) -> bool {
            self.deserted
        }

        fn moment(&self) -> Duration {
            LOOK * 2
        }

        fn is_served(&self, _: &Path) -> bool {
            self.served.is_some_and(|served| served(self.swaps.get()))
        }

        fn exchange(&self, one: &Path, other: &Path) -> io::Result<()> {
            self.swaps.set(self.swaps.get() + 1);
            if self.stuck.is_some_and(|stuck| stuck(self.swaps.get())) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            place::exchange(one, other)
        }

        fn passed(&self, step: Step) {
            assert!(self.cut_at != Some(step), "cut off");
        }
    }

    pub(in crate::updater) fn starting(package: Package, app: &Path, this: &str) -> Start {
        super::starting(package, app, this, &Here::new(package))
    }

    #[test]
    fn the_new_version_takes_the_place_and_the_one_before_goes() {
        let tried = Tried::new(&program(NEW, GOOD));
        std::fs::write(tried.home.path().join("README.md"), readme(OLD)).unwrap();
        assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
        assert_eq!(
            (tried.version().as_str(), tried.starts()),
            (NEW, vec![NEW.to_owned()])
        );
        let folder = tried.folder();
        assert!(!folder.before().exists());
        assert!(!folder.next().exists() && !folder.path().join(TRYING).exists());
        let words = std::fs::read_to_string(tried.home.path().join("README.md"));
        assert_eq!(words.unwrap(), readme(NEW));
        assert!(tried.home.path().join("VERSION").exists());
        drop(folder);
        assert_eq!(starting(LINUX, &tried.app, NEW), Start::GoOn);
        assert_eq!(not_applied(&tried.app, NEW), None);
    }

    #[test]
    fn the_version_is_there_before_the_app_starts_its_server() {
        for (words, is_replaced) in [(readme(OLD), true), ("mine".to_owned(), false)] {
            let tried = Tried::new(&program(NEW, GOOD));
            let [own_readme, own_version] =
                ["README.md", VERSION].map(|name| tried.home.path().join(name));
            std::fs::write(&own_readme, &words).unwrap();
            std::fs::write(&own_version, "before").unwrap();
            // The watcher, which has not come to its last step yet.
            let watcher = tried.folder();
            let trying = Trying {
                from: OLD.to_owned(),
                to: NEW.to_owned(),
                server: None,
            };
            Notes(watcher.path()).begin(&trying).unwrap();
            assert!(runs(LINUX, &tried.app));
            let version = std::fs::read_to_string(&own_version).unwrap();
            assert_eq!(version != "before", is_replaced);
            assert_eq!(std::fs::read_to_string(&own_readme).unwrap(), words);
            // It finds all that it moves.
            keep(LINUX, &tried.app, &watcher, &trying, &Script::default());
            assert_eq!(std::fs::read_to_string(&own_version).unwrap(), version);
            let now = std::fs::read_to_string(&own_readme).unwrap();
            assert_eq!(now == readme(NEW), is_replaced);
        }
    }

    #[test]
    fn files_that_are_not_the_apps_are_left_alone_beside_it() {
        let server = "# talia 0.1.0 for Linux, x64\n\nThe server.\n".to_owned();
        for words in ["mine".to_owned(), server, readme("0.0.9")] {
            let tried = Tried::new(&program(NEW, GOOD));
            let [own_readme, own_version] =
                ["README.md", "VERSION"].map(|name| tried.home.path().join(name));
            std::fs::write(&own_readme, &words).unwrap();
            std::fs::write(&own_version, "talia x\nrelease 0.1.0\n").unwrap();
            assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
            assert_eq!(std::fs::read_to_string(own_readme).unwrap(), words);
            let version = std::fs::read_to_string(own_version).unwrap();
            assert_eq!(version, "talia x\nrelease 0.1.0\n");
        }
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
    fn a_version_that_perhaps_nobody_could_see_goes_back_and_is_not_called_broken() {
        let deserted = || Script {
            deserted: true,
            ..Script::default()
        };
        let tried = Tried::new(&program(NEW, HANGS));
        let why = Failure::Unseen(NEW.to_owned());
        assert_eq!(tried.finish(&deserted()), Outcome::Before(why.clone()));
        assert_eq!(tried.version(), OLD);
        let failed = not_applied(&tried.app, OLD).unwrap();
        assert_eq!(failed.why, why.to_string());
        // One that ends by itself does not start, locked or not.
        let tried = Tried::new(&program(NEW, BROKEN));
        let why = Failure::DoesNotStart(NEW.to_owned());
        assert_eq!(tried.finish(&deserted()), Outcome::Before(why));
    }

    #[test]
    fn a_computer_is_deserted_when_nobody_touched_it_since_the_start() {
        let here = |idle| Here::new(LINUX).idle(idle);
        assert!(!Here::new(LINUX).is_deserted());
        assert!(!here(|| Some(Duration::from_secs(20))).is_deserted());
        assert!(here(|| Some(Duration::from_secs(58))).is_deserted());
    }

    /// It was quit at once, or handed over to an app that runs.
    #[test]
    fn a_version_that_ends_well_without_a_window_stays_and_its_next_starts_decide() {
        let leaves = "touch \"$folder/left\"; exit 0";
        for (new, opens) in [("exit 0", false), (leaves, true)] {
            let new = program(NEW, new);
            for is_good in [true, false] {
                let tried = Tried::new(&new);
                let world = Script {
                    opens,
                    ..Script::default()
                };
                assert_eq!(tried.finish(&world), Outcome::Undecided);
                assert_eq!(
                    (tried.version().as_str(), tried.starts()),
                    (NEW, vec![NEW.to_owned()])
                );
                // Nothing was deleted, and nothing is said of it.
                let next = Folder::of(&tried.app).unwrap().join("next");
                let before = says(&next.join(LINUX.top).join(LINUX.app));
                assert_eq!(before.as_deref(), Some("talia 0.1.0"));
                assert_eq!(not_applied(&tried.app, OLD), None);
                let stays = if is_good { NEW } else { OLD };
                let (version, starts) = settled(&tried, is_good);
                assert_eq!(version, stays);
                assert!(starts <= 3, "{starts}");
                assert_eq!(settled(&tried, is_good), (stays.to_owned(), 1));
            }
        }
        // Without its word nobody knows how it ended.
        let tried = Tried::new(&program(NEW, "exit 0"));
        let opens = Script {
            opens: true,
            ..Script::default()
        };
        let why = Failure::DoesNotStart(NEW.to_owned());
        assert_eq!(tried.finish(&opens), Outcome::Before(why));
    }

    #[test]
    fn only_a_new_version_leaves_word_that_it_ended_well() {
        let tried = Tried::new(&program(NEW, GOOD));
        let left = Folder::of(&tried.app).unwrap().join(LEFT);
        leaves(&tried.app, NEW);
        assert!(!left.exists());
        let trying = Trying {
            from: OLD.to_owned(),
            to: NEW.to_owned(),
            server: None,
        };
        Notes(tried.folder().path()).begin(&trying).unwrap();
        leaves(&tried.app, OLD);
        assert!(!left.exists());
        leaves(&tried.app, NEW);
        assert!(left.exists());
    }

    #[test]
    fn a_folder_that_stays_busy_is_said_by_the_app_that_comes_back() {
        let tried = Tried::new(&program(NEW, GOOD));
        let other = Folder::take(&tried.app).unwrap();
        let done = tried.finish(&Script::default());
        assert_eq!(done, Outcome::Before(Failure::Busy));
        assert_eq!(tried.starts(), [OLD]);
        let failed = not_applied(&tried.app, OLD).unwrap();
        assert_eq!(failed.why, Failure::Busy.to_string());
        // What the other one has there is left alone.
        assert!(other.next().exists());
    }

    #[test]
    fn what_others_could_have_written_down_is_not_believed() {
        let tried = Tried::new(&program(NEW, BROKEN));
        let _ = tried.finish(&Script::default());
        let failed = not_applied(&tried.app, OLD).unwrap();
        let folder = Folder::of(&tried.app).unwrap();
        let rights = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&folder, rights(0o777)).unwrap();
        assert_eq!(not_applied(&tried.app, OLD), None);
        told(&tried.app, &failed);
        std::fs::set_permissions(&folder, rights(0o700)).unwrap();
        assert!(!not_applied(&tried.app, OLD).unwrap().told);
    }

    /// `open`, which writes down what it was asked and then does `then`.
    fn opens(home: &Path, then: &str) -> PathBuf {
        let open = home.join("open");
        let text =
            format!("#!/bin/sh\nhome=$(dirname \"$0\")\necho \"$*\" >>\"$home/opened\"\n{then}\n");
        put(&open, &text);
        open
    }

    /// Starts `app` as on a Mac. So many of the starts are taken by a press.
    fn through_open(app: &Path, taken: usize) -> io::Result<Child> {
        let mark = Folder::seen(app).unwrap().join(PRESSED);
        let then = format!(
            "if [ $(wc -l <\"$home/opened\") -le {taken} ]; then printf 1 >>'{}'; exit; fi\n\
             [ \"$1\" = -n ] && shift\nexec \"$2\"",
            mark.display()
        );
        let open = opens(app.parent().unwrap(), &then);
        let opener = Opener {
            open: &open,
            is_counted: &|| false,
            runs: &|| false,
            quiet: LOOK,
            patience: DECIDES,
            ended: Instant::now(),
        };
        opener.start(app, &[])
    }

    fn opened(home: &Path) -> Vec<String> {
        let said = std::fs::read_to_string(home.join("opened")).unwrap_or_default();
        said.lines().map(str::to_owned).collect()
    }

    #[test]
    fn a_mac_starts_an_app_only_once_none_was_there_for_a_moment() {
        let tried = Tried::new(&program(NEW, GOOD));
        let home = tried.home.path();
        let quiet = LOOK * 4;
        let looks = Cell::new(0);
        let gone = Cell::new(Instant::now());
        // Gone, there again by a press, and gone for good.
        let is_counted = || {
            assert_eq!(opened(home).len(), 0, "started beside another");
            looks.set(looks.get() + 1);
            let is_there = [1, 3, 4].contains(&looks.get());
            if is_there {
                gone.set(Instant::now());
            }
            is_there
        };
        let open = opens(home, "exec sleep 60");
        let opener = Opener {
            open: &open,
            is_counted: &is_counted,
            runs: &|| true,
            quiet,
            patience: DECIDES,
            ended: Instant::now(),
        };
        let given = [OsString::from(STARTED)];
        let mut child = opener.start(&tried.app, &given).unwrap();
        assert!(gone.get().elapsed() >= quiet);
        // Not told to start one beside another.
        let once = format!("-W {} --args {STARTED}", tried.app.display());
        until_runs(|| !opened(home).is_empty(), || true, DECIDES);
        assert_eq!(opened(home), [once]);
        let _ = child.kill();
        let _ = child.wait();

        // One that made way a moment ago is waited for, whatever the system says.
        let program = tried.home.path().join("true");
        put(&program, "#!/bin/sh\n");
        let pressed_at = Instant::now();
        wait_apart(&tried.app, &program, &[]).unwrap();
        let long_ago = pressed_at.checked_sub(MOMENT).unwrap_or(pressed_at);
        let opener = Opener {
            is_counted: &|| false,
            ended: long_ago,
            ..opener
        };
        assert!(opener.until_alone(&tried.app).is_some());
        assert!(pressed_at.elapsed() + LOOK >= quiet);
    }

    /// What the system took for the app was a start by the person, which has ended.
    #[test]
    fn an_app_whose_start_went_to_a_press_is_started_again() {
        // Made at the same moment as the start, and by a clock that is far behind.
        let at_once = "printf 1 >>\"$pressed\"";
        let behind = "printf 1 >>\"$pressed\"; touch -t 202001010000 \"$pressed\"";
        for (press, starts, last) in [
            (at_once, 4, "-n -W "),
            (behind, 4, "-n -W "),
            ("", 1, "-W "),
        ] {
            let tried = Tried::new(&program(NEW, GOOD));
            let home = tried.home.path();
            let mark = Folder::seen(&tried.app).unwrap().join(PRESSED);
            let open = opens(home, &format!("pressed='{}'\n{press}", mark.display()));
            let opener = Opener {
                open: &open,
                is_counted: &|| false,
                runs: &|| false,
                quiet: LOOK,
                patience: DECIDES,
                ended: Instant::now(),
            };
            let mut child = opener.start(&tried.app, &[]).unwrap();
            assert!(child.wait().unwrap().success());
            let opened = opened(home);
            assert_eq!(opened.len(), starts, "{opened:?}");
            // Not for ever: then beside whatever is there.
            assert!(opened[starts - 1].starts_with(last), "{opened:?}");
        }
    }

    /// It comes after the last look whether anybody is there, and before the start.
    #[test]
    fn a_press_just_before_the_start_is_not_lost() {
        let tried = Tried::new(&program(NEW, GOOD));
        let home = tried.home.path();
        let open = opens(home, "");
        let is_pressed = Cell::new(false);
        let is_counted = || {
            if !is_pressed.replace(true) {
                let program = home.join("true");
                put(&program, "#!/bin/sh\n");
                wait_apart(&tried.app, &program, &[]).unwrap();
            }
            false
        };
        let opener = Opener {
            open: &open,
            is_counted: &is_counted,
            runs: &|| false,
            quiet: Duration::ZERO,
            patience: DECIDES,
            ended: Instant::now(),
        };
        let mut child = opener.start(&tried.app, &[]).unwrap();
        assert!(child.wait().unwrap().success());
        let opened = opened(home);
        assert_eq!(opened.len(), 2, "{opened:?}");
    }

    #[test]
    fn a_press_while_nobody_is_there_begins_the_quiet_moment_anew() {
        let tried = Tried::new(&program(NEW, GOOD));
        let program = tried.home.path().join("true");
        put(&program, "#!/bin/sh\n");
        // Long beside what a busy machine may take between two looks.
        let quiet = LOOK * 20;
        let looks = Cell::new(0);
        let pressed_at = Cell::new(None);
        let is_counted = || {
            looks.set(looks.get() + 1);
            if looks.get() == 2 {
                pressed_at.set(Some(Instant::now()));
                wait_apart(&tried.app, &program, &[]).unwrap();
            }
            false
        };
        let opener = Opener {
            open: Path::new("/nowhere"),
            is_counted: &is_counted,
            runs: &|| false,
            quiet,
            patience: DECIDES,
            ended: Instant::now(),
        };
        assert!(opener.until_alone(&tried.app).is_some());
        assert!(pressed_at.get().unwrap().elapsed() >= quiet);
    }

    /// The computer's clock was set back after the press.
    #[test]
    fn a_mark_from_the_future_is_just_now() {
        let tried = Tried::new(&program(NEW, GOOD));
        let folder = Folder::seen(&tried.app).unwrap();
        leave_mark(&folder, |mark| {
            mark.set_modified(SystemTime::now() + Duration::from_secs(3600))
        })
        .unwrap();
        assert_eq!(Presses::until_now(&tried.app).ago(), Some(Duration::ZERO));
        let start = Instant::now();
        let opener = Opener {
            open: Path::new("/nowhere"),
            is_counted: &|| false,
            runs: &|| false,
            quiet: LOOK * 4,
            patience: DECIDES,
            ended: start.checked_sub(MOMENT).unwrap_or(start),
        };
        assert!(opener.until_alone(&tried.app).is_some());
        assert!(start.elapsed() >= LOOK * 4);
    }

    #[test]
    fn a_press_whose_letter_cannot_be_written_is_seen_all_the_same() {
        let tried = Tried::new(&program(NEW, GOOD));
        let folder = Folder::seen(&tried.app).unwrap();
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
        leave_mark(&folder, |mark| mark.set_modified(long_ago)).unwrap();
        let before = Presses::until_now(&tried.app);
        leave_mark(&folder, |_| Err(io::ErrorKind::StorageFull.into())).unwrap();
        assert!(Presses::until_now(&tried.app).has_more_than(&before));
    }

    /// Both directions: a good version is not taken back because of a press, and one that does not
    /// start, or that never came to run, is not kept because of one.
    #[test]
    fn presses_during_an_update_decide_nothing_about_the_new_version() {
        for (new, taken, runs) in [(GOOD, 2, NEW), (BROKEN, 2, OLD), (GOOD, 99, OLD)] {
            let tried = Tried::new(&program(NEW, new));
            let world = Script {
                opens: true,
                taken,
                ..Script::default()
            };
            let done = tried.finish(&world);
            assert_eq!(tried.version(), runs, "{done:?}");
            if runs == NEW {
                assert_eq!(tried.starts(), [NEW]);
                continue;
            }
            assert_eq!(done, Outcome::Before(Failure::DoesNotStart(NEW.to_owned())));
            // One that runs and ends is not given more starts for it.
            let starts = tried.starts();
            let wanted: &[&str] = if taken == 2 { &[NEW, OLD] } else { &[] };
            assert_eq!(starts, wanted);
        }
    }

    /// Where the variable is set, which only another process can have: the test starts itself with it.
    #[test]
    fn an_app_that_the_waiting_process_opens_does_not_take_itself_for_it() {
        if std::env::var_os(APART).is_none() {
            let name = "updater::swap::tests::an_app_that_the_waiting_process_opens_does_not_take_itself_for_it";
            let ran = Command::new(std::env::current_exe().unwrap())
                .args([name, "--exact"])
                .env(APART, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout).into_owned();
            assert!(ran.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let then = format!("echo \"${{{APART}-not set}}\" >>\"$home/opened\"");
        let open = opens(home.path(), &then);
        let opener = Opener {
            open: &open,
            is_counted: &|| false,
            runs: &|| false,
            quiet: LOOK,
            patience: DECIDES,
            ended: Instant::now(),
        };
        let mut child = opener.opens(&[], Path::new("/a/talia.app"), &[]).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(opened(home.path()), ["/a/talia.app", "not set"]);
        // The process that waits has it.
        let program = home.path().join("waits");
        put(
            &program,
            &format!(
                "#!/bin/sh\necho \"${{{APART}-not set}}\" >\"$0.new\"\nmv \"$0.new\" \"$0.said\"\n"
            ),
        );
        wait_apart(Path::new("/a/talia.app"), &program, &[]).unwrap();
        let said = home.path().join("waits.said");
        assert!(until_runs(|| said.exists(), || true, DECIDES));
        assert_eq!(std::fs::read_to_string(said).unwrap(), "1\n");
    }

    /// Whoever has the console, a machine of GitHub's or a person's: what the system's own program says.
    #[cfg(target_os = "macos")]
    #[test]
    fn who_sits_at_the_mac_is_who_has_its_console() {
        let ask = |program: &str, given: &[&str]| {
            let said = Command::new(program).args(given).output().unwrap();
            String::from_utf8(said.stdout).unwrap().trim().to_owned()
        };
        let console = ask("/usr/bin/stat", &["-f", "%u", "/dev/console"]);
        assert_eq!(is_signed_in(), console == ask("/usr/bin/id", &["-u"]));
    }

    #[test]
    fn an_app_that_stays_does_not_keep_the_new_one_from_starting() {
        let home = tempfile::tempdir().unwrap();
        let open = opens(home.path(), "");
        let opener = Opener {
            open: &open,
            is_counted: &|| true,
            runs: &|| false,
            quiet: LOOK,
            patience: LOOK * 2,
            ended: Instant::now(),
        };
        let mut child = opener.start(Path::new("/a/talia.app"), &[]).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(opened(home.path()), ["-n -W /a/talia.app"]);
    }

    #[test]
    fn the_watcher_stays_until_the_app_it_started_last_runs() {
        let refuses = Script {
            refuses: true,
            ..Script::default()
        };
        // Refused, undone, and one that runs: that one has said so itself.
        for (new, world, stays) in [
            (GOOD, refuses, 1),
            (BROKEN, Script::default(), 1),
            (GOOD, Script::default(), 0),
        ] {
            let tried = Tried::new(&program(NEW, new));
            tried.finish(&world);
            assert_eq!(world.stayed.get(), stays);
        }
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path().join("own"));
        assert!(!socket::is_running(&store));
        let runs = || socket::is_running(&store);
        assert!(!until_runs(runs, || true, LOOK * 4));
        let Ok(socket::Claim::Run(app)) =
            socket::claim(&store, &crate::outside::Request::default())
        else {
            panic!("another app runs");
        };
        assert!(until_runs(runs, || true, DECIDES));
        // What it started has ended.
        assert!(!until_runs(|| false, || false, DECIDES));
        drop(app);
        let start = Instant::now();
        while socket::is_running(&store) {
            assert!(start.elapsed() < DECIDES, "the place is not let go of");
            std::thread::yield_now();
        }
        // A start that only looks holds the place for a moment.
        let looks = Cell::new(0);
        let now_and_then = || {
            looks.set(looks.get() + 1);
            looks.get() % 3 != 0
        };
        assert!(!until_runs(now_and_then, || true, LOOK * 8));
    }

    #[test]
    fn a_start_that_waits_ends_with_the_session() {
        let tried = Tried::new(&program(NEW, GOOD));
        let mark = watched(Folder::take(&tried.app).unwrap().path()).unwrap();
        let looks = Cell::new(0);
        let is_signed_in = || {
            looks.set(looks.get() + 1);
            looks.get() < 3
        };
        assert!(!wait_while(&tried.app, DECIDES, is_signed_in));
        assert_eq!(looks.get(), 3);
        drop(mark);
        // Of a watcher that is gone, whoever is signed out hears so too.
        assert!(wait_for_watcher(&tried.app, DECIDES));
        assert!(wait_while(&tried.app, DECIDES, || false));
    }

    #[test]
    fn a_start_waits_for_the_watcher_and_not_for_ever() {
        let tried = Tried::new(&program(NEW, GOOD));
        assert!(!is_watched(&tried.app));
        let mark = watched(Folder::take(&tried.app).unwrap().path()).unwrap();
        assert!(is_watched(&tried.app));
        assert!(!wait_for_watcher(&tried.app, LOOK * 2));
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| wait_for_watcher(&tried.app, DECIDES));
            std::thread::sleep(LOOK * 2);
            assert!(!waits.is_finished());
            drop(mark);
            assert!(waits.join().unwrap());
        });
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
                    assert!(runs(LINUX, &tried.app));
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
        // The files were swapped between its start and its first look.
        let moved = Path::new("/home/x/bin/.talia-desktop.update/next/top/talia-desktop");
        assert_eq!(LINUX.app_of(moved).as_deref(), Some(program));
        // Started by hand from there, the version before is an app of its own.
        let before = Path::new("/home/x/bin/.talia-desktop.update/before/talia-desktop");
        assert_eq!(LINUX.app_of(before).as_deref(), Some(before));
    }
}
