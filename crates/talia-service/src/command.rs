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

/// Whether [`put`] wrote `file`, and nobody has changed it.
fn is_ours(around: &Around, file: &Path) -> bool {
    // A link and what it leads to are somebody else's. The size, because a
    // program is never read whole.
    std::fs::symlink_metadata(file).is_ok_and(|about| about.is_file() && about.len() < 4096)
        && std::fs::read_to_string(file).is_ok_and(|text| text == launcher(&around.program()))
}

/// Whether `file` starts the installed talia, whoever made it.
fn starts_ours(around: &Around, file: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    is_ours(around, file) || real(file).is_some_and(|to| Some(to) == real(&around.program()))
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

/// What a version consists of: what `scripts/package.sh` packs, and the second
/// web app that docs/running.md says how to add.
const PARTS: [&str; 4] = ["talia", "VERSION", "web", "web-redesign"];

/// Whether `folder` is a version that `scripts/install` put there, whole or
/// half copied or half removed, with nothing else in it.
fn is_version(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let is_half = name.starts_with('.') && name.ends_with(".installing");
    let version = std::fs::read_to_string(folder.join("VERSION"));
    let says_so = version.is_ok_and(|text| text.starts_with("talia "));
    (is_half || says_so) && is_plain(folder, &PARTS)
}

/// Whether nothing is in `folder` but `parts`, and no database anywhere in it.
fn is_plain(folder: &Path, parts: &[&str]) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    entries.into_iter().all(|entry| {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_known = parts.is_empty() || parts.contains(&name.as_str());
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        is_known && !name.contains(".sqlite") && (!is_folder || is_plain(&entry.path(), &[]))
    })
}

fn could_not(path: &Path, error: &std::io::Error) -> Refused {
    Refused(format!("Could not remove {}: {error}", path.display()))
}

/// What there is to remove.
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

fn find(around: &Around) -> Found {
    let command = around.home.join(BIN).join(NAME);
    let app = around.home.join(APP);
    let apps = around.home.join(APPS);
    // A link that leads elsewhere is somebody else's.
    let of_apps = || {
        let to = app.canonicalize().ok()?;
        Some(to.starts_with(apps.canonicalize().ok()?))
    };
    let is_app = match is_link(&app) {
        true => of_apps().unwrap_or_else(|| {
            let to = std::fs::read_link(&app).unwrap_or_default();
            app.parent().unwrap_or(&app).join(to).starts_with(&apps)
        }),
        false => is_version(&app),
    };
    let mut found = Found {
        command: is_ours(around, &command).then_some(command),
        app: is_app.then_some(app),
        versions: Vec::new(),
        others: Vec::new(),
    };
    for entry in std::fs::read_dir(apps).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".lock") {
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

/// A process that runs one of `folders`' programs.
fn runs_from(around: &Around, folders: &[PathBuf]) -> Option<(u32, PathBuf)> {
    let folders: Vec<PathBuf> = folders
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .collect();
    let own = std::process::id();
    let is_there = |(pid, program): &(u32, PathBuf)| {
        *pid != own && folders.iter().any(|folder| program.starts_with(folder))
    };
    if around.launchd {
        // It says the path that was started, which can lead through links.
        let ran = std::process::Command::new("ps")
            .args(["-axo", "pid=,comm="])
            .output();
        let said = ran.map(|ran| ran.stdout).unwrap_or_default();
        return String::from_utf8_lossy(&said)
            .lines()
            .filter_map(|line| {
                let (pid, program) = line.trim().split_once(' ')?;
                let program = Path::new(program.trim()).canonicalize().ok()?;
                Some((pid.parse().ok()?, program))
            })
            .find(is_there);
    }
    std::fs::read_dir(around.root.join("proc"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            Some((pid, std::fs::read_link(entry.path().join("exe")).ok()?))
        })
        .find(is_there)
}

fn remove(around: &Around, found: &Found) -> Result<(), Refused> {
    let apps = around.home.join(APPS);
    let lock_file = apps.join(".lock");
    let lock = std::fs::File::open(&lock_file);
    if let Ok(lock) = &lock {
        let operation = rustix::fs::FlockOperation::NonBlockingLockExclusive;
        rustix::fs::flock(lock, operation).map_err(|_| {
            Refused("A version of talia is being installed just now. Try again after it.".into())
        })?;
    }
    let all: Vec<PathBuf> = found.app.iter().chain(&found.versions).cloned().collect();
    if let Some((pid, program)) = runs_from(around, &all) {
        return Err(Refused(format!(
            "Process {pid} runs {}. Stop it first, then run this again.",
            program.display()
        )));
    }
    // Somebody can have changed any of them while the question was open.
    if let Some(file) = &found.command
        && is_ours(around, file)
    {
        std::fs::remove_file(file).map_err(|error| could_not(file, &error))?;
    }
    if let Some(app) = &found.app {
        match is_link(app) {
            true => std::fs::remove_file(app).map_err(|error| could_not(app, &error))?,
            false => remove_version(app)?,
        }
    }
    for folder in &found.versions {
        remove_version(folder)?;
    }
    if lock.is_ok() && found.others.is_empty() {
        let _ = std::fs::remove_file(&lock_file);
        let _ = std::fs::remove_dir(&apps);
    }
    Ok(())
}

fn remove_version(folder: &Path) -> Result<(), Refused> {
    if !is_version(folder) {
        return Ok(());
    }
    std::fs::remove_dir_all(folder).map_err(|error| could_not(folder, &error))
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
    if around.inside || service.as_ref().is_some_and(|service| service.inside) {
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
    let mut lines = String::from("This removes:");
    if options.is_some() {
        lines.push_str("\n  the service, which is stopped first");
    }
    let all = found.command.iter().chain(&found.app);
    for path in all.chain(&found.versions) {
        lines.push_str(&format!("\n  {}", path.display()));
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
    if let Some(service) = &service
        && options.is_some()
    {
        service.take_out().await?;
    }
    remove(around, &found)?;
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
