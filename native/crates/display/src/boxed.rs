//! Whether the web engine keeps a page in a sandbox on this system. Only a trial tells: the programs can be there and the
//! system refuse them, and in some containers the engine leaves the sandbox out and says nothing. So the program runs a page
//! of ours in one and looks at the process that has it (`native/web-linux/box.c`).

use std::io::{self, BufRead as _, BufReader};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::program::{Does, start};
use crate::{Screen, Size, Tell};

/// It takes half a second. A computer that has much to do gets more.
const LONGEST: Duration = Duration::from_secs(20);
/// For the sandbox's program alone, which says its version at once.
const LONGEST_ALONE: Duration = Duration::from_secs(5);
/// What the shell and the system's loader end with where a program or a library is not there.
const NOT_THERE: i32 = 127;
/// What the engine makes a sandbox with. The packages have the same names.
const NEEDS: [&str; 2] = ["bubblewrap", "xdg-dbus-proxy"];
const PROGRAMS: [&str; 2] = ["bwrap", "xdg-dbus-proxy"];

/// Why it does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Boxless {
    /// The engine itself does not start.
    NoEngine,
    /// These packages are not installed.
    Missing(Vec<&'static str>),
    /// AppArmor lets no program make one that it has no profile for, as on Ubuntu since 24.04.
    AppArmor,
    /// The system lets no program make one.
    Refused,
    /// The system would let it. The engine was too slow or ended, or leaves the sandbox out here.
    Unknown,
}

/// Tries it. It takes a while, so not on a thread that draws.
///
/// # Errors
/// When a page of the engine's has no sandbox.
pub fn tried() -> Result<(), Boxless> {
    match runs() {
        Ok(true) => Ok(()),
        Ok(false) => Err(why(Path::new("/"), &folders(), makes_one)),
        Err(_) => Err(Boxless::NoEngine),
    }
}

/// Whether the page had one.
fn runs() -> io::Result<bool> {
    // What it shows is not looked at.
    let (screen, theirs) = Screen::open(|_| {})?;
    screen.tell(
        0,
        Tell::Size(Size {
            width: 100,
            height: 100,
            scale: 1,
        }),
    );
    let (mut child, line) = start(theirs, Does::Box)?;
    line.set_read_timeout(Some(LONGEST))?;
    let mut said = String::new();
    // It ends by itself where it has nothing to say, and else is not needed any more.
    if !matches!(BufReader::new(line).read_line(&mut said), Ok(0)) {
        let _ = child.kill();
    }
    let ended = child.wait()?;
    if ended.code() == Some(NOT_THERE) {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(said.trim_end() == "box 1")
}

fn folders() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // The engine takes those of the system.
    let mut all = vec![PathBuf::from("/usr/bin")];
    all.extend(std::env::split_paths(&path));
    all
}

/// Whether the system lets this `bwrap` shut something in, here itself: it says its version and ends. One that says
/// nothing for long is not refused either.
fn makes_one(bwrap: &Path) -> bool {
    let tries = || {
        let (line, theirs) = UnixStream::pair()?;
        line.set_read_timeout(Some(LONGEST_ALONE))?;
        let mut tries = Command::new(bwrap);
        tries.args(["--unshare-pid", "--unshare-net", "--ro-bind", "/", "/"]);
        tries.arg(bwrap).arg("--version");
        tries.stdin(Stdio::null()).stderr(Stdio::null());
        let child = tries.stdout(OwnedFd::from(theirs)).spawn()?;
        // Its end is the program's alone from here.
        drop(tries);
        io::Result::Ok((line, child))
    };
    let Ok((line, mut child)) = tries() else {
        return false;
    };
    let said = BufReader::new(line).read_line(&mut String::new());
    let _ = child.kill();
    if said.is_ok() {
        let _ = child.wait();
    }
    !matches!(said, Ok(0))
}

/// Why it failed, by what is in the system at `top`, which looks for programs in `folders`.
fn why(top: &Path, folders: &[PathBuf], makes_one: impl Fn(&Path) -> bool) -> Boxless {
    let place = |program: &str| {
        let mut all = folders.iter().map(|folder| folder.join(program));
        all.find(|place| place.is_file())
    };
    let is_there = |program: &str| place(program).is_some();
    let missing = NEEDS.into_iter().zip(PROGRAMS);
    let missing: Vec<_> = missing
        .filter(|(_, program)| !is_there(program))
        .map(|(package, _)| package)
        .collect();
    if !missing.is_empty() {
        return Boxless::Missing(missing);
    }
    if place(PROGRAMS[0]).is_some_and(|bwrap| makes_one(&bwrap)) {
        return Boxless::Unknown;
    }
    let rule = top.join("proc/sys/kernel/apparmor_restrict_unprivileged_userns");
    if std::fs::read_to_string(rule).is_ok_and(|is| is.trim() == "1") {
        return Boxless::AppArmor;
    }
    Boxless::Refused
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_is_named_and_else_what_refuses() {
        let top = std::env::temp_dir().join(format!("talia-boxed-{}", std::process::id()));
        let (bin, rules) = (top.join("bin"), top.join("proc/sys/kernel"));
        std::fs::create_dir_all(&bin).expect("a folder");
        std::fs::create_dir_all(&rules).expect("a folder");
        let folders = [bin.clone()];
        let rule = rules.join("apparmor_restrict_unprivileged_userns");
        std::fs::write(&rule, "1\n").expect("a rule");
        let both = vec!["bubblewrap", "xdg-dbus-proxy"];
        let refused = |_: &Path| false;
        assert_eq!(why(&top, &folders, refused), Boxless::Missing(both));
        std::fs::write(bin.join("bwrap"), "").expect("a program");
        let one = vec!["xdg-dbus-proxy"];
        assert_eq!(why(&top, &folders, refused), Boxless::Missing(one));
        std::fs::write(bin.join("xdg-dbus-proxy"), "").expect("a program");
        assert_eq!(why(&top, &folders, refused), Boxless::AppArmor);
        // The rule holds, and this program has its profile.
        let mine = bin.join("bwrap");
        let lets = |bwrap: &Path| bwrap == mine;
        assert_eq!(why(&top, &folders, lets), Boxless::Unknown);
        std::fs::write(&rule, "0\n").expect("a rule");
        assert_eq!(why(&top, &folders, refused), Boxless::Refused);
        std::fs::remove_dir_all(&top).expect("gone");
    }

    #[test]
    fn a_program_that_ends_without_a_word_was_refused() {
        assert!(!makes_one(Path::new("/bin/false")));
        assert!(!makes_one(Path::new("/nowhere/bwrap")));
        assert!(makes_one(Path::new("/bin/echo")));
    }
}
