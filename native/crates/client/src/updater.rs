//! SECURITY: a newer version of this app, fetched, checked and put in the place of the one that
//! runs. It runs downloaded code as the user, so the order is fixed:
//!
//! 1. a later version than this one, by the list of releases ([`crate::releases::offered`]);
//! 2. `SHA256SUMS` of that release and the download, over HTTPS from the one address built in, up
//!    to a size ([`fetch`]);
//!    or both out of a folder on this computer ([`versions`]);
//! 3. the download's SHA-256 against its line there, through the handle it is then unpacked from;
//! 4. unpacked into a private folder beside the app, files and folders only ([`unpack`]), and
//!    asked for its version;
//! 5. nothing more until a person presses, but that one out of a folder is asked what it needs,
//!    after 1 to 4 and the signature ([`versions::Needs`]);
//! 6. then the app starts itself once more as the watcher ([`swap::finish`]) and quits. The watcher
//!    looks at all of it again, swaps the two versions in one step, starts the new one and waits
//!    until that has shown its window. If it does not, the watcher swaps them back.
//!
//! Whatever fails before the swap deletes what was fetched and leaves the app as it is. The version
//! before lies in the folder beside the app until the new one has shown its window, and is deleted
//! then.
//!
//! On Linux the server is a second file beside the app. The two are swapped one after the other, so
//! what a cut between them leaves is put right by the next start ([`pair`]).

pub mod attempts;
pub mod fetch;
mod pair;
pub mod place;
pub mod signature;
pub mod states;
pub mod swap;
pub mod unpack;
pub mod versions;

use std::path::{Path, PathBuf};

#[cfg(any(test, feature = "testing"))]
pub use pair::STAND_IN;

/// What a release has for one kind of computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package {
    /// The file of the release.
    pub archive: &'static str,
    /// The one folder in it.
    pub top: &'static str,
    /// What of it takes the place of the app: a program or a Mac's bundle.
    pub app: &'static str,
    /// The program in it, or nothing where it is one itself.
    program: &'static str,
    /// The server in it, or nothing where it has none.
    server: &'static str,
    /// The server as a file beside it, or nothing where there is none ([`pair`]).
    beside: &'static str,
}

impl Package {
    /// The release's download for this computer.
    #[must_use]
    pub fn here() -> Option<Self> {
        let all = [LINUX, MAC];
        all.into_iter()
            .find(|package| Some(package.archive) == crate::releases::DOWNLOAD)
    }

    #[must_use]
    pub fn program(&self, app: &Path) -> PathBuf {
        if self.program.is_empty() {
            app.to_owned()
        } else {
            app.join(self.program)
        }
    }

    /// The server that comes with the app, where it brings one or has one of its own beside it.
    #[must_use]
    pub fn server(&self, app: &Path) -> Option<PathBuf> {
        if self.server.is_empty() {
            return pair::server(*self, app).ok().flatten();
        }
        Some(app.join(self.server))
    }

    /// The app that `program` belongs to.
    #[must_use]
    pub fn app_of(&self, program: &Path) -> Option<PathBuf> {
        let above = Path::new(self.program).components().count();
        let app = program.ancestors().nth(above)?;
        let is_one = self.program(app) == program;
        // A program may have been given another name, a Mac's bundle too.
        is_one.then(|| place::name_before_the_swap(app).unwrap_or_else(|| app.to_owned()))
    }
}

pub const LINUX: Package = Package {
    archive: "talia-desktop-linux-x64.tar.gz",
    top: "talia-desktop-linux-x64",
    app: "talia-desktop",
    program: "",
    server: "",
    beside: "talia",
};
pub const MAC: Package = Package {
    archive: "talia-mac-app-arm64.zip",
    top: "talia-mac-app-arm64",
    app: "talia.app",
    program: "Contents/MacOS/talia-native",
    server: "Contents/MacOS/talia",
    beside: "",
};

/// Why there is no update. Nothing was changed then. The words are for the person: they hold
/// nothing that was answered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("GitHub cannot be reached.")]
    Unreachable,
    #[error("GitHub did not answer in time.")]
    Silent,
    #[error("The proxy that is set on this computer does not lead to GitHub.")]
    Proxy,
    #[error("GitHub answered with {0}.")]
    Status(u16),
    #[error("GitHub sent the download to an address talia does not take one from.")]
    Address,
    #[error("The download is larger than a version of talia can be.")]
    TooLarge,
    #[error("The download broke off.")]
    Cut,
    #[error("SHA256SUMS of the release does not name {0} exactly once.")]
    Sums(&'static str),
    #[error("The download is not the file of the release: its SHA-256 is another one.")]
    Sum,
    #[error("The download cannot be used: {0}.")]
    Archive(String),
    #[error("The download is not of version {0}.")]
    Version(String),
    #[error("{0} is not newer than the version that runs.")]
    NotNewer(String),
    #[error("This copy cannot be replaced by the app: {0}.")]
    Place(&'static str),
    #[error(
        "A talia server that this app did not start runs from the program beside the app. Stop it, then install the update."
    )]
    Served,
    #[error(
        "The server beside the app is newer than the one of version {0}, which could not read your data."
    )]
    OlderServer(String),
    #[error("The folder of versions cannot be used: {0}.")]
    Versions(String),
    #[error("Another update is under way.")]
    Busy,
    #[error("The folder of the app cannot be used: {0}.")]
    Folder(String),
    #[error("What was downloaded was changed since it was checked.")]
    Changed,
    #[error("Its signature is not talia's: {0}.")]
    Signature(String),
    #[error("Version {0} does not start on this computer. The version before is back.")]
    DoesNotStart(String),
    #[error(
        "Version {0} showed no window within a minute, and the version before is back. If the screen was locked or asleep meanwhile, that is why: install it again."
    )]
    Unseen(String),
    #[error("The update to {0} was cut off, and the version before stayed.")]
    CutOff(String),
    #[error("Stopped.")]
    Stopped,
}

/// Whether the app can be replaced by itself: it is the person's own, and where there are signatures
/// it has the one that a new version has to have. Takes a moment.
///
/// # Errors
/// With the reason why not.
pub fn may_update(app: &Path, this: &str) -> Result<(), Failure> {
    may_update_if(app, |app| signature::verify(app, this))
}

fn may_update_if(app: &Path, verify: impl Fn(&Path) -> Result<(), Failure>) -> Result<(), Failure> {
    place::may_replace(app)?;
    verify(app)
        .map_err(|_| Failure::Place("it does not have the signature of talia's releases"))?;
    // Last, and only then: it writes beside the app.
    place::may_exchange(app)
}

/// A checked version that lies ready beside the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub version: String,
    /// What [`unpack`] wrote. Kept by the process that checked it, never in a file.
    pub seal: unpack::Seal,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_without_talias_signature_is_not_updated_and_nothing_is_made_beside_it() {
        let home = tempfile::tempdir().unwrap();
        let app = home.path().join("talia-desktop");
        std::fs::write(&app, "").unwrap();
        let unsigned = |_: &Path| Err(Failure::Signature("not signed".to_owned()));
        let refused = may_update_if(&app, unsigned);
        assert!(
            matches!(refused, Err(Failure::Place(why)) if why.contains("signature")),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
        assert_eq!(may_update_if(&app, |_| Ok(())), Ok(()));
    }
}
