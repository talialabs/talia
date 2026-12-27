//! Another machine with two releases of talia, for an update of it without a network: both are the
//! server of this checkout, which says what its package says.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::server_program;

pub const OLD: &str = "0.1.0-rehearsal.36";
pub const NEW: &str = "0.1.0-rehearsal.40";

const FOLDERS: [(&str, &str); 2] = [("1111111", OLD), ("2222222", NEW)];

/// All but `update` is the server's own. That installs the newer release, as the real one leaves
/// it, or does what a file in the home folder says.
const PROGRAM: &str = r#"#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd -P)
case $1 in
update)
  echo "$*" >>"$HOME/updates"
  while [ -e "$HOME/slow" ]; do sleep 0.05; done
  if [ -e "$HOME/no-network" ]; then
    echo "Could not reach the list of releases." >&2
    exit 1
  fi
  [ -e "$HOME/no-news" ] || ln -sfn talia-apps/2222222 "$HOME/.local/share/talia-app"
  exit 0
  ;;
serve)
  while [ -e "$HOME/stuck" ] && [ "${here##*/}" = 2222222 ]; do sleep 0.05; done
  if [ -e "$here/broken" ]; then
    echo "This version does not start." >&2
    exit 1
  fi
  if [ -e "$here/cannot-be-asked" ]; then
    # Such a server never replaces itself, and says so in the words of the older ones.
    export T3CODE_DEV_ALLOWED_ORIGINS=http://127.0.0.1:9
  fi
  ;;
esac
exec "$here/server" "$@"
"#;

/// Whether the process is there and has not ended.
#[must_use]
pub fn lives(pid: u32) -> bool {
    let asked = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    let said = asked.map(|asked| asked.stdout).unwrap_or_default();
    let state = String::from_utf8_lossy(&said).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

/// The home folder of that machine. The older release is installed.
pub struct TwoReleases(PathBuf);

impl TwoReleases {
    /// # Panics
    /// When the folder cannot be written.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        let share = home.join(".local/share");
        for (commit, release) in FOLDERS {
            let folder = share.join("talia-apps").join(commit);
            std::fs::create_dir_all(folder.join("web")).expect("a folder");
            std::fs::write(folder.join("web/index.html"), commit).expect("a page");
            let version = format!("talia {commit}\nweb app 1234567\nrelease {release}\n");
            std::fs::write(folder.join("VERSION"), version).expect("a version");
            let server = folder.join("server");
            if std::fs::hard_link(server_program(), &server).is_err() {
                std::fs::copy(server_program(), &server).expect("the server");
            }
            let program = folder.join("talia");
            std::fs::write(&program, PROGRAM).expect("a program");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(program, mode).expect("a program");
        }
        let app = share.join("talia-app");
        let _ = std::fs::remove_dir_all(&app);
        symlink("talia-apps/1111111", app).expect("a link");
        Self(home.to_owned())
    }

    /// Somebody installs the newer release in a terminal there, which restarts nothing.
    ///
    /// # Panics
    /// When the link cannot be made.
    pub fn install_the_new_one(&self) {
        let app = self.0.join(".local/share/talia-app");
        std::fs::remove_file(&app).expect("no link");
        symlink("talia-apps/2222222", app).expect("a link");
    }

    fn noted(&self, file: &str) -> Option<u32> {
        let noted = std::fs::read_to_string(self.0.join(".talia").join(file)).ok()?;
        noted.trim().parse().ok().filter(|pid| lives(*pid))
    }

    /// The program that puts another version in the server's place, while it is at it.
    #[must_use]
    pub fn updater(&self) -> Option<u32> {
        self.noted("userdata/self-update.pid")
    }

    /// The process that this app has noted as its server, while it lives.
    #[must_use]
    pub fn noted_server(&self, app: &str) -> Option<u32> {
        self.noted(&format!("ssh-launch/{app}/server.pid"))
    }

    /// Whether somebody has the lock of an update.
    ///
    /// # Panics
    /// When there is no such file.
    #[must_use]
    pub fn update_is_locked(&self) -> bool {
        let file = self.0.join(".talia/userdata/self-update.lock");
        let file = std::fs::File::open(file).expect("the lock");
        file.try_lock().is_err()
    }

    /// A file in the home folder that `talia update` looks for: `slow`, `no-network`, `no-news`.
    /// With `stuck` the server of the newer release has been started and does nothing yet.
    ///
    /// # Panics
    /// When it cannot be written or removed.
    pub fn set(&self, what: &str, on: bool) {
        Self::put(&self.0.join(what), on);
    }

    /// Whether the server of the newer release starts.
    ///
    /// # Panics
    /// When that cannot be written.
    pub fn new_one_starts(&self, starts: bool) {
        let broken = self.0.join(".local/share/talia-apps/2222222/broken");
        Self::put(&broken, !starts);
    }

    /// From its next start on, the server of the older release says that it was started by hand and
    /// cannot be updated from outside, as the servers did that could not be asked yet.
    ///
    /// # Panics
    /// When that cannot be written.
    pub fn old_one_cannot_be_asked(&self) {
        let file = self
            .0
            .join(".local/share/talia-apps/1111111/cannot-be-asked");
        Self::put(&file, true);
    }

    fn put(file: &Path, on: bool) {
        if on {
            std::fs::write(file, "").expect("a file");
        } else {
            std::fs::remove_file(file).expect("no file");
        }
    }

    /// Each time `talia update` was run.
    #[must_use]
    pub fn updates(&self) -> Vec<String> {
        let ran = std::fs::read_to_string(self.0.join("updates")).unwrap_or_default();
        ran.lines().map(str::to_owned).collect()
    }

    /// The release that the link leads to.
    #[must_use]
    pub fn installed(&self) -> Option<&'static str> {
        Self::release(&std::fs::read_link(self.0.join(".local/share/talia-app")).ok()?)
    }

    /// The server on record: its process and its release, while it runs.
    #[must_use]
    pub fn serving(&self) -> Option<(u32, &'static str)> {
        let record = self.0.join(".talia/userdata/server-runtime.json");
        let record: Value = talia_json::parse(&std::fs::read_to_string(record).ok()?).ok()?;
        let pid = u32::try_from(record["pid"].as_u64()?).ok()?;
        let command = std::process::Command::new("ps")
            .args(["-ww", "-o", "command=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let command = String::from_utf8(command.stdout).ok()?;
        let program = Path::new(command.split_whitespace().next()?);
        Some((pid, Self::release(program.parent()?)?))
    }

    fn release(folder: &Path) -> Option<&'static str> {
        let of =
            |(name, release): &(&str, &'static str)| folder.ends_with(name).then_some(*release);
        FOLDERS.iter().find_map(of)
    }
}
