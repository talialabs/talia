//! `talia install`: the command `talia` for the installed version, and `talia
//! uninstall`: everything that was installed goes, the data stays. Upstream:
//! `cli/install.ts` and `cli/uninstall.ts`.

use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use crate::manager::Manager;
use crate::{APP, Answer, Around, Refused, Service, server, shown};

/// Where `scripts/install` keeps the versions, below the home.
const APPS: &str = ".local/share/talia-apps";
const BIN: &str = ".local/bin";
const NAME: &str = "talia";

/// A script and not a link: on a Mac a program that is started through a link
/// does not find what is beside it.
fn launcher(program: &Path) -> String {
    let program = program.display().to_string().replace('\'', "'\\''");
    format!("#!/bin/sh\nexec '{program}' \"$@\"\n")
}

/// Whether `file` starts the installed talia, as [`put`] or somebody with a
/// link of their own made it.
fn is_ours(around: &Around, file: &Path) -> bool {
    let program = around.program();
    if std::fs::symlink_metadata(file).is_ok_and(|about| about.is_symlink()) {
        let Ok(link) = std::fs::read_link(file) else {
            return false;
        };
        let to = file.parent().unwrap_or(file).join(link);
        let apps = around.home.join(APPS);
        let real = |path: &Path| path.canonicalize().ok();
        return to == program
            || to.starts_with(&apps)
            || real(&to).is_some_and(|to| {
                Some(&to) == real(&program).as_ref()
                    || real(&apps).is_some_and(|apps| to.starts_with(apps))
            });
    }
    // The size first: a program is never read whole.
    let is_small = std::fs::metadata(file).is_ok_and(|about| about.is_file() && about.len() < 4096);
    is_small && std::fs::read_to_string(file).is_ok_and(|text| text == launcher(&program))
}

fn is_there(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

fn is_program(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|about| about.is_file() && about.permissions().mode() & 0o111 != 0)
}

/// The full folders of the `PATH`.
fn folders(around: &Around) -> Vec<PathBuf> {
    let path = around.path.clone().or_else(|| std::env::var_os("PATH"));
    std::env::split_paths(&path.unwrap_or_default())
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
        Some(one) if is_ours(around, &one) => {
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

/// What `scripts/install` calls a version that it copies or removes.
fn is_half(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with('.') && name.ends_with(".installing")
}

/// Whether `folder` is an installed version: its `VERSION` says so.
fn is_version(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join("VERSION")).is_ok_and(|text| text.starts_with("talia "))
}

fn could_not(path: &Path, error: &std::io::Error) -> Refused {
    Refused(format!("Could not remove {}: {error}", path.display()))
}

/// What there is to remove.
struct Found {
    launchers: Vec<PathBuf>,
    /// `talia-app`, if it is talia's.
    app: Option<PathBuf>,
    versions: Vec<PathBuf>,
}

fn find(around: &Around) -> Found {
    let mut launchers: Vec<PathBuf> = Vec::new();
    for folder in std::iter::once(around.home.join(BIN)).chain(folders(around)) {
        let file = folder.join(NAME);
        // The program of a version goes with it.
        if !file.starts_with(around.home.join(APPS))
            && file != around.program()
            && is_ours(around, &file)
            && !launchers.contains(&file)
        {
            launchers.push(file);
        }
    }
    let app = around.home.join(APP);
    let is_link = std::fs::symlink_metadata(&app).is_ok_and(|about| about.is_symlink());
    let to = std::fs::read_link(&app).unwrap_or_default();
    let to = app.parent().unwrap_or(&app).join(to);
    let is_app = is_version(&app) || (is_link && to.starts_with(around.home.join(APPS)));
    let entries = std::fs::read_dir(around.home.join(APPS));
    let mut versions: Vec<PathBuf> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| is_version(path) || is_half(path))
        .collect();
    versions.sort();
    Found {
        launchers,
        app: is_app.then_some(app),
        versions,
    }
}

/// Everything that is installed, as one line each.
fn lines(found: &Found, service: bool) -> String {
    let mut lines = String::new();
    if service {
        lines.push_str("\n  the service, which is stopped first");
    }
    for file in &found.launchers {
        lines.push_str(&format!("\n  the command {}", file.display()));
    }
    for folder in found.app.iter().chain(&found.versions) {
        lines.push_str(&format!("\n  {}", folder.display()));
    }
    lines
}

fn remove(around: &Around, found: &Found) -> Result<(), Refused> {
    for file in &found.launchers {
        // Somebody can have changed it while the question was open.
        if is_ours(around, file) {
            std::fs::remove_file(file).map_err(|error| could_not(file, &error))?;
        }
    }
    let apps = around.home.join(APPS);
    let lock_file = apps.join(".lock");
    let lock = std::fs::File::open(&lock_file);
    if let Ok(lock) = &lock {
        let operation = rustix::fs::FlockOperation::NonBlockingLockExclusive;
        rustix::fs::flock(lock, operation).map_err(|_| {
            Refused("A version of talia is being installed just now. Try again after it.".into())
        })?;
    }
    if let Some(app) = &found.app {
        let is_link = std::fs::symlink_metadata(app).is_ok_and(|about| about.is_symlink());
        match is_link {
            true => std::fs::remove_file(app),
            false => std::fs::remove_dir_all(app),
        }
        .map_err(|error| could_not(app, &error))?;
    }
    for folder in &found.versions {
        std::fs::remove_dir_all(folder).map_err(|error| could_not(folder, &error))?;
    }
    if lock.is_ok() {
        let _ = std::fs::remove_file(&lock_file);
    }
    // Stays when something else is in it.
    let _ = std::fs::remove_dir(&apps);
    Ok(())
}

/// `talia uninstall`.
pub(crate) async fn uninstall(around: &Around, yes: bool) -> Result<String, Refused> {
    if around.inside {
        return Err(Refused(
            "This runs inside talia, and would end before it is done. Run it in a terminal of \
             your own, over SSH for example."
                .to_owned(),
        ));
    }
    let service = match Manager::reach(around).await {
        Ok(manager) => Some(Service { around, manager }),
        Err(why) if why.has_manager && crate::manager::usual_unit(around).exists() => {
            return Err(why.why);
        }
        Err(_) => None,
    };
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
    let found = find(around);
    let nothing = found.launchers.is_empty() && found.app.is_none() && found.versions.is_empty();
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
    (around.progress)(&format!(
        "This removes:{}\nYour projects, threads and settings stay in {}.",
        lines(&found, options.is_some()),
        data.display()
    ));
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
    if let Some(service) = &service
        && options.is_some()
    {
        service.take_out().await?;
    }
    remove(around, &found)?;
    let apps = around.home.join(APPS);
    let left = match apps.exists() {
        true => format!("{} has something else in it, and stays.\n", apps.display()),
        false => String::new(),
    };
    Ok(format!(
        "talia is removed. Your data stays in {}.\n{left}",
        data.display()
    ))
}
