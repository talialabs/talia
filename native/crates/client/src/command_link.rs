//! `talia` as a command of the terminal: a link in `~/.local/bin` to the program this app uses.
//! Only a link is ever replaced or removed, and only one of this program or of another
//! installation of talia; a file (also the launcher of `talia install`) or a link of something
//! else stays as it is.

use std::io;
use std::path::{Component, Path, PathBuf};

/// Where the command is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Nothing there: it can be installed.
    Missing,
    /// The link to this program: it can be removed.
    Installed,
    /// The program itself is there, without a link: nothing to do.
    Itself,
    /// A link to a talia that is gone: it can be replaced or removed.
    Stale,
    /// A link to another talia that is there: it can be replaced.
    Other,
    /// The script that `talia install` writes: it stays.
    Launcher,
    /// Something else has the name: nothing is touched.
    Taken,
}

/// What the About page says of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub link: PathBuf,
    pub state: State,
    /// Another `talia` that a terminal would find first.
    pub shadowed_by: Option<PathBuf>,
    /// The folder of the link is in the `PATH` this app has, which may not be a terminal's.
    pub on_path: bool,
    /// The app runs from a disk image or from macOS's passing copy of it: a link to it would soon
    /// lead nowhere.
    pub temporary: bool,
}

/// The line that puts the command's folder on the `PATH` of new terminals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathLine {
    /// To run once in a terminal: it adds itself to the file of this shell.
    Run(String),
    /// To write into the file of a shell, which file nobody can say here.
    Write(String),
    /// Nobody can say here how this shell has it written.
    Unknown,
}

/// The line for the shell of `$SHELL`, as `talia install` says it (`talia-service`'s
/// `path_command`), but that zsh itself says where its file is: an app does not know. Without a
/// `$SHELL` on a Mac it is zsh, which every new account there has.
#[must_use]
pub fn path_line(shell: Option<&str>, mac: bool) -> PathLine {
    const ZSHRC: &str = "\"${ZDOTDIR:-$HOME}/.zshrc\"";
    let name = shell.and_then(|shell| Path::new(shell).file_name()?.to_str());
    let export = "export PATH=\"$PATH:$HOME/.local/bin\"";
    let run = |file: &str| PathLine::Run(format!("printf '\\n%s\\n' '{export}' >> {file}"));
    match name {
        Some("zsh") => run(ZSHRC),
        None if mac => run(ZSHRC),
        // A Mac's bash reads one of three files.
        Some("bash") if !mac => run("~/.bashrc"),
        Some("fish") => PathLine::Run(
            "mkdir -p ~/.config/fish && printf '\\n%s\\n' 'fish_add_path --append --path \
             $HOME/.local/bin' >> ~/.config/fish/config.fish"
                .to_owned(),
        ),
        Some("bash" | "sh" | "dash" | "ksh") => PathLine::Write(export.to_owned()),
        _ => PathLine::Unknown,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("Something else is at {0}. Remove it yourself, then install.")]
    Taken(String),
    #[error("{0} is not a link of talia, so it stays.")]
    NotOurs(String),
    #[error("There is no program at {0} for a link to lead to.")]
    NoProgram(String),
    #[error(
        "talia runs from a disk image or a temporary copy. Move it to Applications and open it again."
    )]
    Temporary,
    #[error("{0}")]
    Files(#[from] io::Error),
}

/// `~/.local/bin/talia`.
#[must_use]
pub fn link_of(home: &Path) -> PathBuf {
    home.join(".local/bin/talia")
}

/// Whether a link to `target` is one that an installation of talia made: a program named `talia`
/// of a package (`talia-app`, `talia-apps/…`), of a Mac app (`talia.app/Contents/MacOS`) or of the
/// Linux app (`talia-desktop-linux-x64`), also of one that was renamed: it has the app's own program
/// beside it.
fn of_talia(target: &Path) -> bool {
    let parts: Vec<&str> = (target.components())
        .filter_map(|part| match part {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    let in_package = parts
        .iter()
        .any(|part| *part == "talia-app" || *part == "talia-apps");
    let in_bundle = parts
        .windows(3)
        .any(|three| three == ["talia.app", "Contents", "MacOS"]);
    // The folder in the download, as `linux-app.yml` packs it.
    let in_linux_app = (parts.iter().rev().nth(1))
        .is_some_and(|folder| folder.starts_with("talia-desktop-linux-"));
    let beside = |app: &str| target.with_file_name(app).is_file();
    let renamed = beside("talia-desktop")
        || (target.ends_with("Contents/MacOS/talia") && beside("talia-native"));
    parts.last() == Some(&"talia") && (in_package || in_bundle || in_linux_app || renamed)
}

/// The program that is meant. An app that runs from the folder of the command finds the command
/// itself beside it, and a link is then followed one step: a link to itself would lead nowhere.
#[must_use]
pub fn behind(link: &Path, program: &Path) -> PathBuf {
    if program != link {
        return program.to_owned();
    }
    match std::fs::read_link(link) {
        Ok(to) => link
            .parent()
            .map_or_else(|| to.clone(), |folder| folder.join(&to)),
        Err(_) => program.to_owned(),
    }
}

/// `read_only`: whether the disk of a program cannot be written to. A disk image is such a one, and
/// macOS has it below `/Volumes`; another disk that is there may well hold the person's apps.
fn temporary(program: &Path, read_only: impl Fn(&Path) -> bool) -> bool {
    (program.components()).any(|part| part.as_os_str() == "AppTranslocation")
        || (program.starts_with("/Volumes") && read_only(program))
}

#[cfg(unix)]
fn on_read_only_disk(program: &Path) -> bool {
    use rustix::fs::{StatVfsMountFlags, statvfs};
    statvfs(program).is_ok_and(|disk| disk.f_flag.contains(StatVfsMountFlags::RDONLY))
}

#[cfg(not(unix))]
fn on_read_only_disk(_: &Path) -> bool {
    false
}

/// Whether `file` is what `talia install` writes (`talia-service`'s `launcher`).
fn launcher(file: &Path) -> bool {
    // The size, because a program is never read whole.
    file.symlink_metadata()
        .is_ok_and(|at| at.is_file() && at.len() < 4096)
        && std::fs::read_to_string(file).is_ok_and(|text| {
            (text.strip_prefix("#!/bin/sh\nexec '"))
                .and_then(|rest| rest.strip_suffix("' \"$@\"\n"))
                .is_some_and(|program| program.ends_with("/talia"))
        })
}

fn state(link: &Path, program: &Path) -> State {
    let program = &behind(link, program);
    let Ok(at) = link.symlink_metadata() else {
        return State::Missing;
    };
    if !at.is_symlink() {
        return match link == program {
            true => State::Itself,
            false if launcher(link) => State::Launcher,
            false => State::Taken,
        };
    }
    let Ok(target) = std::fs::read_link(link) else {
        return State::Taken;
    };
    // Where the two lead, so that a link by way of another link is this program's too.
    let leads = std::fs::canonicalize(link).ok();
    if target == *program || (leads.is_some() && leads == std::fs::canonicalize(program).ok()) {
        State::Installed
    } else if of_talia(&target) {
        match link.exists() {
            true => State::Other,
            false => State::Stale,
        }
    } else {
        State::Taken
    }
}

/// How things stand. `path` is the `PATH` of the app.
#[must_use]
pub fn status(home: &Path, program: &Path, path: Option<&str>) -> Status {
    let link = link_of(home);
    let folder = link.parent();
    let mut on_path = false;
    let mut shadowed_by = None;
    for one in std::env::split_paths(path.unwrap_or_default()) {
        if Some(one.as_path()) == folder {
            on_path = true;
            break;
        }
        let other = one.join("talia");
        let same = std::fs::canonicalize(&other).ok() == std::fs::canonicalize(program).ok();
        if shadowed_by.is_none() && other.is_file() && !same {
            shadowed_by = Some(other);
        }
    }
    Status {
        state: state(&link, program),
        link,
        shadowed_by,
        on_path,
        temporary: temporary(program, on_read_only_disk),
    }
}

/// Makes the link, over one of another talia only.
#[cfg(unix)]
pub fn install(home: &Path, program: &Path) -> Result<(), CommandError> {
    let link = link_of(home);
    let program = &behind(&link, program);
    let replaces = match state(&link, program) {
        State::Installed | State::Itself => return Ok(()),
        State::Stale | State::Other => true,
        State::Launcher | State::Taken => {
            return Err(CommandError::Taken(link.display().to_string()));
        }
        State::Missing => false,
    };
    if temporary(program, on_read_only_disk) {
        return Err(CommandError::Temporary);
    }
    if *program == link || !program.is_file() {
        return Err(CommandError::NoProgram(program.display().to_string()));
    }
    if let Some(folder) = link.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if !replaces {
        // Fails where something came in between: it is never written over.
        std::os::unix::fs::symlink(program, &link)?;
        return Ok(());
    }
    // The new link is made beside the old one and takes its place in one step.
    let new = link.with_file_name(format!(".talia-new-{}", std::process::id()));
    let _ = std::fs::remove_file(&new);
    std::os::unix::fs::symlink(program, &new)?;
    if let Err(why) = std::fs::rename(&new, &link) {
        let _ = std::fs::remove_file(&new);
        return Err(why.into());
    }
    Ok(())
}

/// Removes a link of talia. What it leads to stays.
#[cfg(unix)]
pub fn remove(home: &Path, program: &Path) -> Result<(), CommandError> {
    let link = link_of(home);
    match state(&link, program) {
        State::Installed | State::Stale => Ok(std::fs::remove_file(&link)?),
        State::Missing => Ok(()),
        State::Itself | State::Other | State::Launcher | State::Taken => {
            Err(CommandError::NotOurs(link.display().to_string()))
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn made(home: &Path, at: &str) -> PathBuf {
        let program = home.join(at);
        fs::create_dir_all(program.parent().expect("a folder")).expect("made");
        fs::write(&program, "talia").expect("written");
        program
    }

    #[test]
    fn a_link_is_made_and_removed_and_the_program_stays() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        assert_eq!(status(home, &program, None).state, State::Missing);
        install(home, &program).expect("installed");
        install(home, &program).expect("a second time changes nothing");
        assert_eq!(status(home, &program, None).state, State::Installed);
        assert_eq!(fs::read_link(link_of(home)).expect("a link"), program);
        remove(home, &program).expect("removed");
        assert_eq!(status(home, &program, None).state, State::Missing);
        assert!(program.is_file());
    }

    #[test]
    fn what_is_not_talias_is_never_touched() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        let other = made(home, ".local/bin/talia");
        assert_eq!(status(home, &program, None).state, State::Taken);
        assert!(install(home, &program).is_err());
        assert!(remove(home, &program).is_err());
        assert_eq!(fs::read_to_string(&other).expect("still there"), "talia");
        fs::remove_file(&other).expect("gone");
        let elsewhere = made(home, "tools/talia");
        symlink(&elsewhere, link_of(home)).expect("linked");
        assert!(install(home, &program).is_err());
        assert!(remove(home, &program).is_err());
        assert_eq!(fs::read_link(link_of(home)).expect("still"), elsewhere);
    }

    #[test]
    fn a_link_to_an_older_talia_is_replaced() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        symlink("/gone/talia.app/Contents/MacOS/talia", link_of(home)).expect("linked");
        assert_eq!(status(home, &program, None).state, State::Stale);
        install(home, &program).expect("replaced");
        assert_eq!(status(home, &program, None).state, State::Installed);
    }

    #[test]
    fn a_link_to_another_talia_that_is_there_is_replaced_and_not_removed() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        let other = made(home, ".local/share/talia-apps/1/talia");
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        symlink(&other, link_of(home)).expect("linked");
        assert_eq!(status(home, &program, None).state, State::Other);
        assert!(remove(home, &program).is_err());
        install(home, &program).expect("replaced");
        assert_eq!(fs::read_link(link_of(home)).expect("a link"), program);
        assert!(other.is_file());
    }

    #[test]
    fn a_link_by_way_of_another_is_this_programs() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let version = made(home, ".local/share/talia-apps/1/talia");
        let current = home.join(".local/share/talia-app");
        symlink(home.join(".local/share/talia-apps/1"), &current).expect("linked");
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        symlink(current.join("talia"), link_of(home)).expect("linked");
        assert_eq!(status(home, &version, None).state, State::Installed);
    }

    /// An app in `~/.local/bin` finds the command beside it and is given that as its program.
    #[test]
    fn the_command_is_never_made_a_link_to_itself() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        let link = link_of(home);
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        symlink(&program, &link).expect("linked");
        let app = made(home, ".local/bin/talia-desktop");
        assert_eq!(
            crate::first_run::program(Some(&app), home),
            Some(program.clone())
        );
        assert_eq!(status(home, &link, None).state, State::Installed);
        install(home, &link).expect("nothing to do");
        assert_eq!(fs::read_link(&link).expect("as it was"), program);
        remove(home, &link).expect("removed");
        assert!(install(home, &link).is_err());
        assert!(link.symlink_metadata().is_err());
    }

    #[test]
    fn what_talia_install_wrote_is_said_so_and_stays() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        let script = format!("#!/bin/sh\nexec '{}' \"$@\"\n", program.display());
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        fs::write(link_of(home), &script).expect("written");
        assert_eq!(status(home, &program, None).state, State::Launcher);
        assert!(install(home, &program).is_err());
        assert!(remove(home, &program).is_err());
        assert_eq!(fs::read_to_string(link_of(home)).expect("still"), script);
    }

    #[test]
    fn a_passing_copy_of_the_app_is_not_linked_to() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, "AppTranslocation/1/talia.app/Contents/MacOS/talia");
        assert!(status(home, &program, None).temporary);
        assert!(matches!(
            install(home, &program),
            Err(CommandError::Temporary)
        ));
        assert!(link_of(home).symlink_metadata().is_err());
    }

    #[test]
    fn an_app_on_a_disk_image_is_not_linked_to_and_one_on_another_disk_is() {
        let program = Path::new("/Volumes/talia/talia.app/Contents/MacOS/talia");
        assert!(temporary(program, |_| true));
        assert!(!temporary(program, |_| false));
        let program = Path::new("/Applications/talia.app/Contents/MacOS/talia");
        assert!(!temporary(program, |_| true));
    }

    #[test]
    fn an_app_that_was_moved_gets_its_link_again() {
        for (app, inside) in [
            ("talia.app", "Contents/MacOS/talia"),
            ("talia-desktop-linux-x64", "talia"),
        ] {
            let home = tempfile::tempdir().expect("a home");
            let home = home.path();
            let before = made(home, &format!("Downloads/{app}/{inside}"));
            install(home, &before).expect("installed");
            let moved = home.join("Applications");
            fs::create_dir_all(&moved).expect("made");
            fs::rename(home.join("Downloads").join(app), moved.join(app)).expect("moved");
            let program = moved.join(app).join(inside);
            assert_eq!(status(home, &program, None).state, State::Stale, "{app}");
            install(home, &program).expect("replaced");
            assert_eq!(fs::read_link(link_of(home)).expect("a link"), program);
            // An update puts another program at the same place.
            fs::remove_file(&program).expect("gone");
            fs::write(&program, "the next talia").expect("written");
            assert_eq!(status(home, &program, None).state, State::Installed);
        }
    }

    #[test]
    fn a_renamed_app_is_talias_and_another_app_is_not() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, "Applications/talia.app/Contents/MacOS/talia");
        let other = made(home, "Applications/old.app/Contents/MacOS/talia");
        fs::create_dir_all(home.join(".local/bin")).expect("made");
        symlink(&other, link_of(home)).expect("linked");
        assert_eq!(status(home, &program, None).state, State::Taken);
        made(home, "Applications/old.app/Contents/MacOS/talia-native");
        assert_eq!(status(home, &program, None).state, State::Other);
        // The Linux app, in a folder of another name.
        let other = made(home, "apps/work/talia");
        fs::remove_file(link_of(home)).expect("gone");
        symlink(&other, link_of(home)).expect("linked");
        assert_eq!(status(home, &program, None).state, State::Taken);
        made(home, "apps/work/talia-desktop");
        assert_eq!(status(home, &program, None).state, State::Other);
    }

    /// The lines do what they say. Zsh's is run by `sh`, which reads all of it the same way.
    #[test]
    fn the_line_for_the_path_works_in_a_shell() {
        let folder = tempfile::tempdir().expect("a folder");
        for (shell, elsewhere, file) in [
            ("bash", None, ".bashrc"),
            ("zsh", None, ".zshrc"),
            ("zsh", Some("my 'zsh'"), "my 'zsh'/.zshrc"),
        ] {
            let PathLine::Run(line) = path_line(Some(shell), false) else {
                panic!("a line to run");
            };
            let home = tempfile::tempdir_in(&folder).expect("a home");
            let home = &home.path().join("it's a \"home\"");
            let program = made(home, ".local/share/talia-app/talia");
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("a program");
            install(home, &program).expect("installed");
            let other_folder = elsewhere.map(|name| home.join(name));
            if let Some(other) = &other_folder {
                fs::create_dir_all(other).expect("made");
            }
            let sh = |words: &str| {
                std::process::Command::new("/bin/sh")
                    .args(["-c", words])
                    .env_clear()
                    .env("HOME", home)
                    .env("PATH", "/usr/bin:/bin")
                    .envs(other_folder.iter().map(|other| ("ZDOTDIR", other)))
                    .output()
                    .expect("ran")
            };
            assert!(sh(&line).status.success(), "{line}");
            let file = home.join(file);
            let written = fs::read_to_string(&file).expect("the shell's file");
            assert_eq!(written, "\nexport PATH=\"$PATH:$HOME/.local/bin\"\n");
            let said = sh(&format!("{written}\ncommand -v talia"));
            let link = format!("{}\n", link_of(home).display());
            assert_eq!(String::from_utf8_lossy(&said.stdout), link);
        }
    }

    #[test]
    fn the_line_for_the_path_is_the_shells() {
        let zsh = path_line(Some("/bin/zsh"), true);
        assert!(matches!(&zsh, PathLine::Run(line) if line.contains(".zshrc")));
        assert_eq!(path_line(None, true), zsh);
        for (shell, mac) in [("/bin/bash", true), ("/bin/sh", false), ("/bin/ksh", true)] {
            let line = path_line(Some(shell), mac);
            assert!(matches!(line, PathLine::Write(_)), "{shell}");
        }
        for shell in ["nu", "tcsh", "elvish", "xonsh", "pwsh"] {
            let shell = format!("/usr/bin/{shell}");
            assert_eq!(path_line(Some(&shell), true), PathLine::Unknown, "{shell}");
        }
        assert_eq!(path_line(None, false), PathLine::Unknown);
        // As `talia install` says it.
        let fish = "mkdir -p ~/.config/fish && printf '\\n%s\\n' 'fish_add_path --append --path \
            $HOME/.local/bin' >> ~/.config/fish/config.fish";
        let line = path_line(Some("/usr/bin/fish"), false);
        assert_eq!(line, PathLine::Run(fish.to_owned()));
    }

    #[test]
    fn the_path_says_whether_a_terminal_finds_it_and_what_comes_first() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let program = made(home, ".local/share/talia-app/talia");
        let other = made(home, "first/talia");
        let bin = home.join(".local/bin");
        let both = format!("{}:{}", home.join("first").display(), bin.display());
        let found = status(home, &program, Some(&both));
        assert!(found.on_path);
        assert_eq!(found.shadowed_by, Some(other));
        let after = format!("{}:{}", bin.display(), home.join("first").display());
        assert_eq!(status(home, &program, Some(&after)).shadowed_by, None);
        assert!(!status(home, &program, Some("/usr/bin")).on_path);
    }
}
