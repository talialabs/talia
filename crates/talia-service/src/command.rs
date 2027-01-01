//! `talia install`: the command `talia` for the installed version, and `talia
//! uninstall`: everything that was installed goes, the data stays. Upstream:
//! `cli/install.ts` and `cli/uninstall.ts`.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::manager::Manager;
use crate::{APP, Answer, Around, Refused, Service, server, shown};

/// Where `scripts/install` keeps the versions, below the home.
pub(crate) const APPS: &str = ".local/share/talia-apps";
const BIN: &str = ".local/bin";
const NAME: &str = "talia";

/// A script and not a link: on a Mac a program that is started through a link
/// does not find what is beside it.
fn launcher(program: &Path) -> String {
    let program = program.display().to_string().replace('\'', "'\\''");
    format!("#!/bin/sh\nexec '{program}' \"$@\"\n")
}

/// Whether [`put`] wrote `file`, and nobody has changed it.
fn is_ours(around: &Around, file: &Path) -> bool {
    is_launcher(&around.program(), file)
}

/// Whether `file` is the script that starts `program`.
fn is_launcher(program: &Path, file: &Path) -> bool {
    // A link and what it leads to are somebody else's. The size, because a
    // program is never read whole.
    std::fs::symlink_metadata(file).is_ok_and(|about| about.is_file() && about.len() < 4096)
        && std::fs::read_to_string(file).is_ok_and(|text| text == launcher(program))
}

/// Whether `file` starts the installed talia, whoever made it.
fn starts_ours(around: &Around, file: &Path) -> bool {
    starts(&around.program(), file)
}

fn starts(program: &Path, file: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    is_launcher(program, file) || real(file).is_some_and(|to| Some(to) == real(program))
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn is_program(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
}

pub(crate) fn search_path(around: &Around) -> OsString {
    let path = around.path.clone().or_else(|| std::env::var_os("PATH"));
    path.unwrap_or_default()
}

/// The full folders of the `PATH`.
fn folders(around: &Around) -> Vec<PathBuf> {
    std::env::split_paths(&search_path(around))
        .filter(|folder| folder.is_absolute())
        .collect()
}

/// What puts `folder` last on the `PATH` of new terminals (upstream's
/// `pathSetupCommand`). None: for this shell nobody can say.
fn path_command(around: &Around) -> Option<String> {
    let folder = format!("$HOME/{BIN}");
    let plain = |path: &Path| {
        let text = path.to_str()?;
        let safe = |c: char| c.is_ascii_alphanumeric() || "_./-".contains(c);
        (path.is_absolute() && text.chars().all(safe)).then(|| text.to_owned())
    };
    let from = |folder: Option<&PathBuf>, usual: &str| match folder {
        Some(folder) => plain(folder),
        None => Some(usual.to_owned()),
    };
    let shell = Path::new(around.shell.as_ref()?).file_name()?.to_str()?;
    let export = format!("export PATH=\"$PATH:{folder}\"");
    let (file, line) = match shell {
        "fish" => (
            from(around.config_home.as_ref(), "~/.config")? + "/fish/config.fish",
            format!("fish_add_path --append --path {folder}"),
        ),
        "zsh" => (from(around.zdotdir.as_ref(), "~")? + "/.zshrc", export),
        // A Mac's bash reads one of three files, and which is not known.
        "bash" if !around.launchd => ("~/.bashrc".to_owned(), export),
        _ => return None,
    };
    let append = format!("printf '\\n%s\\n' '{line}' >> {file}");
    Some(match file.strip_suffix("/config.fish") {
        Some(folder) => format!("mkdir -p {folder} && {append}"),
        None => append,
    })
}

/// Whether `talia` starts `program` where `path` is the `PATH`. Not with a folder
/// in it that is not a full path: what is found depends on where one is then.
pub(crate) fn finds(path: &OsStr, program: &Path) -> bool {
    let folders: Vec<PathBuf> = std::env::split_paths(path).collect();
    let mut there = folders.iter().map(|folder| folder.join(NAME));
    folders.iter().all(|folder| folder.is_absolute())
        && there
            .find(|one| is_program(one))
            .is_some_and(|one| starts(program, &one))
}

/// `talia install`.
pub(crate) fn put(around: &Around) -> Result<String, Refused> {
    let program = around.program();
    if !is_program(&program) {
        return Err(Refused(format!(
            "There is no {}, which the command would start. Install a package first \
             (`scripts/install <package>`, see docs/running.md).",
            program.display()
        )));
    }
    let folder = around.home.join(BIN);
    let file = folder.join(NAME);
    let occupied = is_there(&file);
    if occupied && !is_ours(around, &file) && starts_ours(around, &file) {
        return Ok(format!(
            "{} is there already and starts the installed talia. Nothing was changed.\n",
            file.display()
        ));
    }
    if occupied && !is_ours(around, &file) {
        return Err(Refused(format!(
            "Another {NAME} is at {}. Remove it, then run this again.",
            file.display()
        )));
    }
    let write = || {
        std::fs::create_dir_all(&folder)?;
        let mut new = tempfile::Builder::new()
            .prefix(".talia-")
            .tempfile_in(&folder)?;
        new.write_all(launcher(&program).as_bytes())?;
        let mode = std::fs::Permissions::from_mode(0o755);
        new.as_file().set_permissions(mode)?;
        // One that came since the look above is somebody else's.
        match occupied {
            true => new.persist(&file)?,
            false => new.persist_noclobber(&file)?,
        };
        Ok(())
    };
    write().map_err(|error: std::io::Error| {
        Refused(format!("Could not write {}: {error}", file.display()))
    })?;
    let mut said = format!("The command is at {}.\n", file.display());
    let on_path = folders(around);
    let mut first = on_path.iter().map(|folder| folder.join(NAME));
    match first.find(|one| is_program(one)) {
        Some(one) if starts_ours(around, &one) => {
            said.push_str("Run `talia --help` to see what it does.\n");
        }
        Some(other) => said.push_str(&format!(
            "But {} comes first on your PATH: write {} to run this one.\n",
            other.display(),
            shown(&around.home, &file)
        )),
        None => match path_command(around) {
            Some(command) => said.push_str(&format!(
                "{} is not on your PATH yet. This adds it:\n\n    {command}\n\nThen open a new \
                 terminal and run `talia --help`.\n",
                folder.display()
            )),
            None => said.push_str(&format!(
                "{} is not on your PATH yet: add it, then run `talia --help`.\n",
                folder.display()
            )),
        },
    }
    Ok(said)
}

/// How often it is looked whether anything still runs from a version once the
/// service has ended, and how many times.
const LOOK: Duration = Duration::from_millis(500);
const LOOKS: u32 = 20;

/// What a version consists of: what `scripts/package.sh` packs, the second web
/// app that docs/running.md says how to add, and what `scripts/release/assemble`
/// adds to a download. `scripts/install` has the same list. Of `scripts` only
/// the file `install` is talia's.
const PARTS: [&str; 9] = [
    "talia",
    "VERSION",
    "web",
    "web-redesign",
    "LICENSE",
    "LICENSE-upstream",
    "README.md",
    "THIRD-PARTY.txt",
    "scripts",
];

/// Whether `folder` is a version that `scripts/install` put there, whole or
/// half copied or half removed, with nothing else in it.
fn is_version(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    // What a `talia update` that was killed has left.
    if name == crate::staging::NAME {
        return other_than(&crate::staging::PARTS, folder).is_none();
    }
    if name == crate::waiting::NAME {
        return other_than(&crate::waiting::PARTS, folder).is_none();
    }
    let is_half = name.starts_with('.') && name.ends_with(".installing");
    let version = std::fs::read_to_string(folder.join("VERSION"));
    let says_so = version.is_ok_and(|text| text.starts_with("talia "));
    (is_half || says_so) && other_than(&PARTS, folder).is_none()
}

/// The first thing in `folder` that is none of `parts`, or anywhere in it a
/// database or a repository of somebody, or what cannot be read. No parts: any
/// name is good.
fn other_than(parts: &[&str], folder: &Path) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Some(folder.to_owned());
    };
    entries.into_iter().find_map(|entry| {
        let Ok(entry) = entry else {
            return Some(folder.to_owned());
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type();
        let is_folder = kind.as_ref().is_ok_and(|kind| kind.is_dir());
        // Finder leaves one wherever somebody has looked.
        let is_finders = name == ".DS_Store" && kind.is_ok_and(|kind| kind.is_file());
        let is_known = parts.is_empty() || parts.contains(&name.as_str()) || is_finders;
        let is_somebodys = name.contains(".sqlite") || name.ends_with(".db") || name == ".git";
        if !is_known || is_somebodys {
            return Some(entry.path());
        }
        if !is_folder {
            None
        } else if name == "scripts" && parts.contains(&"scripts") {
            other_than_the_installer(&entry.path())
        } else {
            other_than(&[], &entry.path())
        }
    })
}

/// The first thing in the `scripts` of a version that is not its installer.
fn other_than_the_installer(scripts: &Path) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(scripts) else {
        return Some(scripts.to_owned());
    };
    entries.into_iter().find_map(|entry| {
        let Ok(entry) = entry else {
            return Some(scripts.to_owned());
        };
        let name = entry.file_name();
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        (!is_file || name != "install" && name != ".DS_Store").then(|| entry.path())
    })
}

/// How to take `path`, which may be a data folder, out of a version.
fn move_out(home: &Path, path: &Path) -> String {
    let to = shown(home, &home.join("talia-data"));
    format!(
        "Stop talia and move it out, for example with `mv {} {to}`. If it is your data, commit what is \
         in its worktrees before, because threads look for them in the old place, and start talia \
         with `--base-dir {to}` then. A service is uninstalled first and installed again with that.",
        shown(home, path)
    )
}

/// `path` with its links resolved, as far as it is there.
fn real(path: &Path) -> PathBuf {
    let mut above = path.ancestors();
    let known = above.find_map(|above| Some((above, above.canonicalize().ok()?)));
    known.map_or_else(
        || path.to_owned(),
        |(above, real)| match path.strip_prefix(above) {
            Ok(rest) if rest != Path::new("") => real.join(rest),
            _ => real,
        },
    )
}

/// Why data does not belong in `base_dir`, and what to do when it is there
/// already (`has_data`). None: it is not among talia's versions.
#[must_use]
pub fn misplaced(home: &Path, base_dir: &Path, has_data: bool) -> Option<String> {
    let folders = [home.join(APP), home.join(APPS)];
    let folder = folders
        .iter()
        .find(|folder| base_dir.starts_with(folder) || real(base_dir).starts_with(real(folder)))?;
    let what = match has_data {
        true => move_out(home, base_dir),
        false => "Name a folder elsewhere, or none for ~/.talia.".to_owned(),
    };
    Some(format!(
        "{} is in {}, where the versions of talia are: an update puts another one in its place, \
         and old ones are removed. {what}",
        shown(home, base_dir),
        shown(home, folder)
    ))
}

/// Refuses when the data of `base_dir` is in one of `folders`, which are to be
/// moved or removed. The state or the database alone can be there, too, through
/// a link.
fn check_data(home: &Path, base_dir: &Path, folders: &[PathBuf]) -> Result<(), Refused> {
    let state = server::state(base_dir);
    for data in [base_dir, state.path(), &state.database()] {
        let Ok(data) = data.canonicalize() else {
            continue;
        };
        let around_it = folders.iter().find(|folder| {
            let real = folder.canonicalize();
            real.is_ok_and(|folder| data.starts_with(folder))
        });
        if let Some(folder) = around_it {
            return Err(Refused(format!(
                "Your data is in {}, which is part of {}. Nothing was changed. Move it first. {}",
                data.display(),
                folder.display(),
                move_out(home, base_dir)
            )));
        }
    }
    Ok(())
}

/// Refuses an update when something of somebody is in the installed version:
/// it would be out of sight in the folder of an old version, and go with it.
/// `base_dir` is where the data is.
pub(crate) fn check_installed(around: &Around, base_dir: &Path) -> Result<(), Refused> {
    let (app, apps) = (around.home.join(APP), around.home.join(APPS));
    check_data(&around.home, base_dir, &[app.clone(), apps.clone()])?;
    let folder = match around.has_folder() {
        true => app,
        // Where a link leads to otherwise, nothing is ever removed.
        false => match (around.installed_folder(), apps.canonicalize()) {
            (Some(folder), Ok(apps)) if folder.starts_with(&apps) => folder,
            _ => return Ok(()),
        },
    };
    if let Some(other) = other_than(&PARTS, &folder) {
        return Err(Refused(format!(
            "{} is in the folder of the installed talia and is no part of it. An update would leave \
             it with the old version, which is removed later. Nothing was changed. {}",
            other.display(),
            move_out(&around.home, &other)
        )));
    }
    if around.has_folder() && !is_version(&folder) {
        return Err(Refused(format!(
            "{} holds something else than talia. Nothing was changed.",
            folder.display()
        )));
    }
    Ok(())
}

fn could_not(path: &Path, error: &std::io::Error) -> Refused {
    Refused(format!("Could not remove {}: {error}", path.display()))
}

/// What there is to remove.
#[derive(PartialEq, Eq)]
struct Found {
    command: Option<PathBuf>,
    /// The link `talia-app`, or the version itself, as older installations have it.
    app: Option<PathBuf>,
    versions: Vec<PathBuf>,
    /// What is beside them and stays.
    others: Vec<PathBuf>,
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink())
}

/// Whether `app` is the link to one of the versions, or a version itself.
fn is_app(around: &Around, app: &Path) -> bool {
    let apps = around.home.join(APPS);
    // A link that leads elsewhere is somebody else's.
    let of_apps = || {
        let to = app.canonicalize().ok()?;
        Some(to.starts_with(apps.canonicalize().ok()?))
    };
    match is_link(app) {
        true => of_apps().unwrap_or_else(|| {
            let to = std::fs::read_link(app).unwrap_or_default();
            app.parent().unwrap_or(app).join(to).starts_with(&apps)
        }),
        false => is_version(app),
    }
}

fn find(around: &Around) -> Found {
    let command = around.home.join(BIN).join(NAME);
    let app = around.home.join(APP);
    let apps = around.home.join(APPS);
    let is_app = is_app(around, &app);
    let mut found = Found {
        command: is_ours(around, &command).then_some(command),
        app: is_app.then(|| app.clone()),
        versions: Vec::new(),
        others: Vec::new(),
    };
    if !is_app && is_there(&app) {
        found.others.push(app);
    }
    for entry in std::fs::read_dir(apps).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == LOCK) {
            continue;
        }
        match entry.file_type().is_ok_and(|kind| kind.is_dir()) && is_version(&path) {
            true => found.versions.push(path),
            false => found.others.push(path),
        }
    }
    found.versions.sort();
    found.others.sort();
    found
}

/// What a process has open of an installed version: its program, or the web app
/// that `--static-dir` names.
pub(crate) struct User {
    pub(crate) pid: u32,
    what: PathBuf,
}

/// The processes that need what is in `folders`.
pub(crate) fn users_of(around: &Around, folders: &[PathBuf]) -> Vec<User> {
    let folders: Vec<PathBuf> = folders
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let used = |path: PathBuf| {
        let real = path.canonicalize().unwrap_or(path);
        let is_below = folders.iter().any(|folder| real.starts_with(folder));
        is_below.then_some(real)
    };
    let of_arguments = |arguments: &[String], cwd: &Path| {
        arguments.iter().enumerate().find_map(|(at, word)| {
            let folder = match word.strip_prefix("--static-dir")? {
                "" => arguments.get(at + 1)?,
                rest => rest.strip_prefix('=')?,
            };
            used(cwd.join(folder))
        })
    };
    let own = std::process::id();
    let mut users = Vec::new();
    if around.launchd {
        // The path that was started, which can lead through links. A folder
        // with a space or without its beginning is not seen in the arguments.
        for ask in ["pid=,comm=", "pid=,args="] {
            let ran = std::process::Command::new("ps")
                .args(["-axww", "-o", ask])
                .output();
            let said = ran.map(|ran| ran.stdout).unwrap_or_default();
            for line in String::from_utf8_lossy(&said).lines() {
                let Some((pid, rest)) = line.trim().split_once(' ') else {
                    continue;
                };
                let what = match ask {
                    "pid=,comm=" => used(PathBuf::from(rest.trim())),
                    _ => {
                        let words: Vec<String> = rest.split(' ').map(str::to_owned).collect();
                        of_arguments(&words, Path::new("/"))
                    }
                };
                if let (Ok(pid), Some(what)) = (pid.parse(), what) {
                    users.push(User { pid, what });
                }
            }
        }
    } else {
        for entry in std::fs::read_dir(around.root.join("proc"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let Some(pid) = entry.file_name().to_str().and_then(|pid| pid.parse().ok()) else {
                continue;
            };
            let program = std::fs::read_link(entry.path().join("exe"));
            let cwd = std::fs::read_link(entry.path().join("cwd")).unwrap_or_default();
            let arguments = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            let arguments: Vec<String> = arguments
                .split(|byte| *byte == 0)
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect();
            let what = program.ok().and_then(used);
            if let Some(what) = what.or_else(|| of_arguments(&arguments, &cwd)) {
                users.push(User { pid, what });
            }
        }
    }
    users.retain(|user| user.pid != own);
    users
}

pub(crate) fn in_use(user: &User) -> Refused {
    Refused(format!(
        "Process {} uses {}. Stop it first, then run this again.",
        user.pid,
        user.what.display()
    ))
}

/// The one lock of whoever installs, updates or removes talia: `talia update`,
/// `talia service update`, `talia uninstall` and `scripts/install`.
pub(crate) struct Lock {
    file: File,
    apps: PathBuf,
    /// Somebody has it too, who keeps it when this one is done.
    is_shared: AtomicBool,
}

const LOCK: &str = ".lock";

/// Takes it, or refuses.
pub(crate) fn lock(around: &Around) -> Result<Lock, Refused> {
    lock_in(around.home.join(APPS))
}

fn lock_in(apps: PathBuf) -> Result<Lock, Refused> {
    let path = apps.join(LOCK);
    let failed = |error: std::io::Error| {
        Refused(format!(
            "Could not lock {}: {error}. Nothing was changed.",
            path.display()
        ))
    };
    let busy = || {
        Refused(
            "Another install, update or uninstall of talia is at work. Try again after it."
                .to_owned(),
        )
    };
    std::fs::create_dir_all(&apps).map_err(failed)?;
    // For writing: NFS locks no other.
    let mut file = std::fs::OpenOptions::new();
    let file = file.append(true).create(true).open(&path).map_err(failed)?;
    let operation = rustix::fs::FlockOperation::NonBlockingLockExclusive;
    match rustix::fs::flock(&file, operation) {
        Err(rustix::io::Errno::WOULDBLOCK) => return Err(busy()),
        locked => locked.map_err(|error| failed(error.into()))?,
    }
    // Whoever had it before can have removed the file: that lock is nobody's.
    let mine = file.metadata().map_err(failed)?;
    let is_there = path
        .metadata()
        .is_ok_and(|there| (there.dev(), there.ino()) == (mine.dev(), mine.ino()));
    if !is_there {
        return Err(busy());
    }
    Ok(Lock {
        file,
        apps,
        is_shared: AtomicBool::new(false),
    })
}

impl Lock {
    /// For the standard input of `scripts/install --locked`, which then has it
    /// too, and keeps it when this program is killed.
    pub(crate) fn shared(&self) -> std::io::Result<Stdio> {
        self.is_shared.store(true, Ordering::Relaxed);
        self.file.try_clone().map(Stdio::from)
    }
}

/// When there is no version, `talia-apps` was made for the lock alone, or is
/// left over.
impl Drop for Lock {
    fn drop(&mut self) {
        let entries = std::fs::read_dir(&self.apps).into_iter().flatten();
        if entries
            .into_iter()
            .all(|entry| entry.is_ok_and(|entry| entry.file_name() == LOCK))
        {
            let _ = std::fs::remove_file(self.apps.join(LOCK));
            let _ = std::fs::remove_dir(&self.apps);
        }
        // By hand: a program that is started just now has a copy of the file for a
        // moment, and with it the lock. The next one would be told that another
        // update is at work.
        if !*self.is_shared.get_mut() {
            let _ = rustix::fs::flock(&self.file, rustix::fs::FlockOperation::Unlock);
        }
    }
}

/// Looks at each once more: to stop the service can have taken minutes.
fn remove(around: &Around, found: &Found) -> Result<(), Refused> {
    let changed = |path: &Path| {
        Refused(format!(
            "{} has changed meanwhile, so it stays. Look at it, then run this again.",
            path.display()
        ))
    };
    // Without the versions it leads nowhere, and cannot be told any more.
    let leads = |app: &PathBuf| std::fs::read_link(app).ok();
    let led = found.app.as_ref().and_then(leads);
    if let Some(app) = &found.app
        && !is_app(around, app)
    {
        return Err(changed(app));
    }
    for folder in &found.versions {
        if !is_version(folder) {
            return Err(changed(folder));
        }
        remove_version(around, folder)?;
    }
    // Last, so that all of it is found again when something above fails.
    if let Some(app) = &found.app {
        if leads(app) != led || (led.is_none() && !is_version(app)) {
            return Err(changed(app));
        }
        match is_link(app) {
            true => std::fs::remove_file(app).map_err(|error| could_not(app, &error))?,
            false => remove_version(around, app)?,
        }
    }
    if let Some(file) = &found.command {
        if !is_ours(around, file) {
            return Err(changed(file));
        }
        std::fs::remove_file(file).map_err(|error| could_not(file, &error))?;
    }
    Ok(())
}

/// Under the name of half a version in `talia-apps` first, as `scripts/install`
/// does: what is left after a failure is then known for what it is.
fn remove_version(around: &Around, folder: &Path) -> Result<(), Refused> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let apps = around.home.join(APPS);
    let remove = || {
        if name.starts_with('.') {
            return std::fs::remove_dir_all(folder);
        }
        std::fs::create_dir_all(&apps)?;
        let free = |half: &PathBuf| std::fs::symlink_metadata(half).is_err();
        let mut halves = (1..).map(|number| match number {
            1 => apps.join(format!(".{name}.installing")),
            _ => apps.join(format!(".{name}-{number}.installing")),
        });
        let half = halves.find(free).unwrap_or_default();
        std::fs::rename(folder, &half)?;
        std::fs::remove_dir_all(half)
    };
    remove().map_err(|error| could_not(folder, &error))
}

/// `talia uninstall`.
pub(crate) async fn uninstall(around: &Around, yes: bool) -> Result<String, Refused> {
    let service = match Manager::reach(around).await {
        Ok(manager) => Some(Service::new(around, manager).await),
        Err(why) if why.has_manager && crate::manager::usual_unit(around).exists() => {
            return Err(why.why);
        }
        Err(_) => None,
    };
    let other = service.as_ref().and_then(Service::of_another_home);
    let service = service.filter(|_| other.is_none());
    if service
        .as_ref()
        .map_or(around.inside, |service| service.inside)
    {
        return Err(Refused(
            "This runs inside talia, and would end before it is done. Run it in a terminal of \
             your own, over SSH for example."
                .to_owned(),
        ));
    }
    if service.as_ref().is_some_and(Service::is_protected) {
        return Err(Refused(format!(
            "The settings of `service protect` are still there, and only talia removes them. Run \
             `{}` first, then this again.",
            around.command("service protect --undo")
        )));
    }
    let options = match &service {
        Some(service) => service.installed()?,
        None => None,
    };
    if let (Some(service), Some(options)) = (&service, &options) {
        service.check_update(options).await?;
    }
    if options.is_none()
        && let Some(service) = &service
        && service.manager.is_without_file().await
    {
        return Err(Refused(format!(
            "talia runs as a service whose file is gone. Run `{}` first, then this again.",
            around.command("service uninstall")
        )));
    }
    let found = find(around);
    let nothing = found.command.is_none() && found.app.is_none() && found.versions.is_empty();
    if options.is_none() && nothing {
        return Ok("talia is not installed. Nothing was changed.\n".to_owned());
    }
    let usual = around.home.join(".talia");
    let data = options.as_ref().map_or(&usual, |options| &options.base_dir);
    if options.is_none()
        && let Some(running) = server::running(data)?
    {
        return Err(Refused(format!(
            "{}Stop it first, then run this again.",
            running.by_hand()
        )));
    }
    let folders: Vec<PathBuf> = found.app.iter().chain(&found.versions).cloned().collect();
    check_data(&around.home, data, &folders)?;
    let mut lines = String::from("This removes:");
    if options.is_some() {
        lines.push_str("\n  the service, which is stopped first");
    }
    let all = found.command.iter().chain(&found.app);
    for path in all.chain(&found.versions) {
        let with = match path.join("web-redesign").exists() && !is_link(path) {
            true => ", with its web-redesign",
            false => "",
        };
        lines.push_str(&format!("\n  {}{with}", path.display()));
    }
    lines.push_str(&format!(
        "\nYour projects, threads and settings stay in {}.",
        data.display()
    ));
    for path in &found.others {
        lines.push_str(&format!(
            "\n{} stays too: it is no version of talia, or has something else in it.",
            path.display()
        ));
    }
    if let Some(program) = &other {
        lines.push_str(&format!(
            "\nThe talia service of this user stays: it is of another home, and runs {}.",
            program.display()
        ));
    }
    (around.progress)(&lines);
    if !yes {
        match (around.ask)("Remove talia from this machine?", false) {
            Answer::Said(true) => {}
            Answer::Said(false) | Answer::Left => {
                return Ok("Nothing was changed.\n".to_owned());
            }
            Answer::Nobody => {
                return Err(Refused(
                    "There is no terminal to ask in, so nothing was removed. With --yes it does \
                     not ask."
                        .to_owned(),
                ));
            }
        }
    }
    // From here on no version is installed, and all of it is as it was shown.
    let _lock = lock(around)?;
    let now = match &service {
        Some(service) => service.installed()?,
        None => None,
    };
    if now != options || find(around) != found {
        return Err(Refused(
            "What is installed has changed meanwhile. Nothing was changed: run this again."
                .to_owned(),
        ));
    }
    // Before the service goes, because it says where the data is.
    for user in users_of(around, &folders) {
        let is_service = match (&service, &options) {
            (Some(service), Some(_)) => service.has(user.pid).await,
            _ => false,
        };
        if !is_service {
            return Err(in_use(&user));
        }
    }
    if let (Some(service), Some(options)) = (&service, &options) {
        service.take_out(options).await?;
    }
    let rest = |why: Refused| match options {
        Some(_) => Refused(format!(
            "The service is removed, and your data stays in {}. The rest is not removed yet: {why}",
            data.display()
        )),
        None => why,
    };
    // Helpers of agents that ended with the service can need a moment.
    let mut looks = 0;
    while let Some(user) = users_of(around, &folders).first() {
        looks += 1;
        if looks > LOOKS {
            return Err(rest(in_use(user)));
        }
        around.clock.sleep(LOOK).await;
    }
    remove(around, &found).map_err(rest)?;
    let command = around.home.join(BIN).join(NAME);
    let left = match is_link(&command) && !command.exists() {
        true => format!(
            "{} is a link that somebody made, and leads nowhere now.\n",
            command.display()
        ),
        false => String::new(),
    };
    Ok(format!(
        "talia is removed. Your data stays in {}.\n{left}",
        data.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_who_shares_the_lock_keeps_it_when_it_is_let_go() {
        let home = tempfile::tempdir().unwrap();
        let apps = home.path().join(APPS);
        // A version: else the lock's file goes with the lock.
        std::fs::create_dir_all(apps.join("version")).unwrap();
        let lock = || lock_in(apps.clone());

        let held = lock().unwrap();
        // As a program has it that is started meanwhile.
        let copy = held.file.try_clone().unwrap();
        assert!(lock().is_err());
        drop(held);
        let held = lock().unwrap();

        // The installer may still be at work.
        let installer = held.shared().unwrap();
        drop(held);
        assert!(lock().is_err());
        // This one is let go by closing: a program that another test starts just now
        // can have a copy for a moment.
        drop(installer);
        let begun = std::time::Instant::now();
        while let Err(why) = lock() {
            assert!(begun.elapsed() < Duration::from_secs(60), "{}", why.0);
            std::thread::yield_now();
        }
        drop(copy);
    }

    #[test]
    fn the_installer_knows_the_same_parts() {
        let installer = include_str!("../../../scripts/install");
        let names = super::PARTS.map(|name| format!("\"{name}\"")).join(", ");
        assert!(installer.contains(&format!("\nPARTS = ({names})\n")));
    }
}
