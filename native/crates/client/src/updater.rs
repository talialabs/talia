//! SECURITY: a newer version of this app, fetched, checked and put in the place of the one that
//! runs. It runs downloaded code as the user, so the order is fixed:
//!
//! 1. a later version than this one, by the list of releases ([`crate::releases::offered`]);
//! 2. `SHA256SUMS` of that release and the download, over HTTPS from the one address built in, up
//!    to a size ([`fetch`]);
//! 3. the download's SHA-256 against its line there, through the handle it is then unpacked from;
//! 4. unpacked into a private folder beside the app, files and folders only ([`unpack`]), and
//!    asked for its version;
//! 5. nothing more until a person presses.
//!
//! Whatever fails on the way deletes what was fetched and leaves the app as it is.

pub mod fetch;
pub mod place;
pub mod states;
pub mod unpack;

/// What a release has for one kind of computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package {
    /// The file of the release.
    pub archive: &'static str,
    /// The one folder in it.
    pub top: &'static str,
    /// What of it takes the place of the app: a program or a Mac's bundle.
    pub app: &'static str,
}

pub const LINUX: Package = Package {
    archive: "talia-desktop-linux-x64.tar.gz",
    top: "talia-desktop-linux-x64",
    app: "talia-desktop",
};
pub const MAC: Package = Package {
    archive: "talia-mac-app-arm64.zip",
    top: "talia-mac-app-arm64",
    app: "talia.app",
};

/// Why there is no update. Nothing was changed then. The words are for the person: they hold
/// nothing that was answered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("GitHub cannot be reached.")]
    Unreachable,
    #[error("GitHub did not answer in time.")]
    Silent,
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
    #[error("Another update is under way.")]
    Busy,
    #[error("The folder of the app cannot be used: {0}.")]
    Folder(String),
    #[error("What was downloaded was changed since it was checked.")]
    Changed,
    #[error("Stopped.")]
    Stopped,
}

/// A checked version that lies ready beside the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ready {
    pub version: String,
    /// What [`unpack`] wrote. Kept by the process that checked it, never in a file.
    pub seal: unpack::Seal,
}
