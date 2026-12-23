//! SECURITY: the code that runs a model here, downloaded the first time a
//! person asks for a model (`fetch.rs` compares each archive with what is
//! written here):
//!
//! - for dictation, packages of the npm registry, at the versions and SHA-512
//!   digests of upstream's `pnpm-lock.yaml`;
//! - for reading aloud, the audio.cpp library upstream downloads itself, at the
//!   address and SHA-256 of its `packages/audio-cpp/src/runtime.ts`.
//!
//! An archive is unpacked into a folder of its own, which gets its name only
//! once all of it is there. Nothing in it may leave that folder: a package
//! holds only files and folders, and the library also the links between its
//! own version names, each to a file beside it.

use std::io::{self, Read as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use flate2::read::GzDecoder;
use talia_prims::UuidSource;

use crate::fetch::{Digest, FetchError, Fetcher, Progress, Remote};

/// The most a package may unpack to.
const UNPACKED_LIMIT: u64 = 512 << 20;
/// Written last: a folder without it is not whole.
const COMPLETE: &str = ".talia-complete";

/// What an archive may hold, and where its files go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// A package of the registry: one top folder, which is left out.
    Package,
    /// The library: folders from the top, and links between files beside each
    /// other.
    Library,
}

/// One archive to unpack.
#[derive(Clone, Debug)]
pub(crate) struct Archive {
    /// Its folder below the engine's.
    pub into: String,
    pub remote: Remote,
    pub layout: Layout,
}

/// One package of the registry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Package {
    /// Its place below `node_modules`.
    module: &'static str,
    url: &'static str,
    size: u64,
    sha512: &'static str,
}

impl From<Package> for Archive {
    fn from(package: Package) -> Self {
        Self {
            into: format!("node_modules/{}", package.module),
            remote: Remote {
                url: package.url.to_owned(),
                size: package.size,
                digest: Digest::Sha512(package.sha512.to_owned()),
            },
            layout: Layout::Package,
        }
    }
}

macro_rules! package {
    ($module:literal, $file:literal, $size:literal, $sha512:literal) => {
        Package {
            module: $module,
            url: concat!("https://registry.npmjs.org/", $module, "/-/", $file, ".tgz"),
            size: $size,
            sha512: $sha512,
        }
    };
}

/// `transcribe-cpp` 0.6.0, MIT: its JavaScript.
const BINDING: Package = package!(
    "transcribe-cpp",
    "transcribe-cpp-0.6.0",
    63_766,
    "tWm0W3i+Z6momq8xEV303TdD2tUCfg7OCeZBZ/C3X/8YmQVE7ncjYkwFtYNAuigrT7/uOQQp7NP5A76VKZn0HQ=="
);
/// `koffi` 3.3.6, MIT: calls a library from JavaScript.
const KOFFI: Package = package!(
    "koffi",
    "koffi-3.3.6",
    304_300,
    "pPqCZg8o4laLvzxySGEju/T1Fd+eCJTVnJmcH6h1u98HFRoBQ9EokNuBSj3NxIQdzkEPRxPnHKjhBVkLeB+X0g=="
);

/// What dictation needs on this machine, or nothing where it has no engine.
pub(crate) fn dictation() -> Option<Vec<Archive>> {
    let (library, koffi) = match (crate::platform::os(), crate::platform::arch()) {
        ("linux", "x64") => (
            package!(
                "@transcribe-cpp/linux-x64-cpu-vulkan",
                "linux-x64-cpu-vulkan-0.6.0",
                22_884_209,
                "e263U+LEvahKQS907B+/gKymIQf0Znl8VzkD2VpJlkzYCj1W6dIkzr7qZcoy/EmKgmEg2g0xqapTZ0OrudIbUA=="
            ),
            package!(
                "@koromix/koffi-linux-x64",
                "koffi-linux-x64-3.3.6",
                608_658,
                "RTRbVTZ1rf1GFowSsbuU2acYoRq66ZwJGh+rTgau1Cat3muv2884p0FRH6UKfwlgWkpjIHJ7N8N0liM7Oe2eAQ=="
            ),
        ),
        ("linux", "arm64") => (
            package!(
                "@transcribe-cpp/linux-arm64-cpu-vulkan",
                "linux-arm64-cpu-vulkan-0.6.0",
                18_556_425,
                "e5enhwuzJ9EdO9U/JrLCYunZ8cQm1065GCpI2g4LJ6zz7mSdTfSUegDpLlUX+ScKYUOtjNVT22boWkR8XOITdw=="
            ),
            package!(
                "@koromix/koffi-linux-arm64",
                "koffi-linux-arm64-3.3.6",
                605_117,
                "8LuJcdH74wTg7JcZjnRnb3z+qWPKcEDSv8HRPkWTVD56TFm0CXZXgl/WJ4maDbWem6ZoXxc87a8nQEA+wABzNA=="
            ),
        ),
        ("darwin", "arm64") => (
            package!(
                "@transcribe-cpp/darwin-arm64-metal",
                "darwin-arm64-metal-0.6.0",
                2_907_098,
                "T0hXEe/osxe6WVkWGEwyQbCvWy78rJrvEa+iKuvPldSvuWocBFb97kfs7BB+h888kSLovL+ElW/lKuC5UIm6Uw=="
            ),
            package!(
                "@koromix/koffi-darwin-arm64",
                "koffi-darwin-arm64-3.3.6",
                411_208,
                "++V4qscXff/Ya5cE6vOPOomcxk3T5JQu81Uc0fvoso3VVELcoHt2/dz9E0FY0EPyQNIRcWOVg7CgvsPCKId9lg=="
            ),
        ),
        ("darwin", "x64") => (
            package!(
                "@transcribe-cpp/darwin-x64-cpu",
                "darwin-x64-cpu-0.6.0",
                1_948_842,
                "iv/oGJZbllafV7P9FI6q06WHlABl9Ut3B1q1+qGOLytaD6bQSdBqQTzxv0gDhsFxDh7PMh5+JL5pKPRH0tPM5w=="
            ),
            package!(
                "@koromix/koffi-darwin-x64",
                "koffi-darwin-x64-3.3.6",
                455_879,
                "eOyit0eyfkmdXCNlOkG8cNtpQUx+dikr1QsozJdwm7/zH1u7KP5dRtmsaGUMLSUY7cVYSRTUStkwHBrHjBtuzw=="
            ),
        ),
        _ => return None,
    };
    Some([BINDING, KOFFI, library, koffi].map(Archive::from).to_vec())
}

/// The release of `github.com/pingdotgg/audio.cpp` upstream pins.
pub(crate) const AUDIO_VERSION: &str = "t3-2026.11.30";

/// The audio.cpp library of this machine, for reading aloud.
pub(crate) struct Library {
    pub archive: Archive,
    /// The library in it.
    pub path: &'static str,
}

/// The library built for `os` and `arch`, in Node's names for them.
pub(crate) fn library(os: &str, arch: &str) -> Option<Library> {
    let (name, size, sha256, path) = match (os, arch) {
        ("darwin", "arm64") => (
            "macos-arm64-metal",
            16_899_419,
            "0951913d94916b74bae1d192bfd1a5abf88cff6bf28eec00fd20116c1e26ae08",
            "libs/libaudiocpp.0.1.0.dylib",
        ),
        ("darwin", "x64") => (
            "macos-x64-cpu",
            18_015_764,
            "90a2ce0cbd12fc5beeaf418a020b6a7aa97165f780c4052484b10a139c0f43f3",
            "libs/libaudiocpp.0.1.0.dylib",
        ),
        ("linux", "x64") => (
            "linux-x64-vulkan",
            49_079_881,
            "9d692b5b190dc7da6cb7fbc01bbe9dea1c874e288751a91d392aebb11e3d109a",
            "libs/libaudiocpp.so.0.1.0",
        ),
        ("linux", "arm64") => (
            "linux-arm64-vulkan",
            42_474_999,
            "0abd626817ef0bfed1496f27d0544053427e9168dc531d1d6a6813112fafa12c",
            "libs/libaudiocpp.so.0.1.0",
        ),
        _ => return None,
    };
    let url = format!(
        "https://github.com/pingdotgg/audio.cpp/releases/download/{AUDIO_VERSION}/\
         audio-{AUDIO_VERSION}-lib-{name}.tar.gz"
    );
    Some(Library {
        archive: Archive {
            into: String::new(),
            remote: Remote {
                url,
                size,
                digest: Digest::Sha256(sha256.to_owned()),
            },
            layout: Layout::Library,
        },
        path,
    })
}

/// Sees that one engine is installed at a time.
#[derive(Default)]
pub(crate) struct Installer(tokio::sync::Mutex<()>);

impl Installer {
    /// Installs `engine` if it is not there.
    pub(crate) async fn install(
        &self,
        engine: &Engine,
        fetcher: &Fetcher,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        let _one = self.0.lock().await;
        engine.install(fetcher, progress).await
    }
}

/// A set of packages that are installed together, in one folder.
#[derive(Clone)]
pub(crate) struct Engine {
    /// `<state>/speech/engine`.
    directory: PathBuf,
    /// The folder's name, which says the version and the machine.
    name: String,
    archives: Vec<Archive>,
    ids: Arc<dyn UuidSource>,
}

impl Engine {
    pub(crate) fn new(
        state_dir: &Path,
        name: String,
        archives: Vec<Archive>,
        ids: Arc<dyn UuidSource>,
    ) -> Self {
        Self {
            directory: state_dir.join("speech").join("engine"),
            name,
            archives,
            ids,
        }
    }

    /// The folder it is unpacked into.
    pub(crate) fn root(&self) -> PathBuf {
        self.directory.join(&self.name)
    }

    pub(crate) fn installed(&self) -> bool {
        self.root().join(COMPLETE).is_file()
    }

    /// The bytes of all its archives.
    pub(crate) fn size(&self) -> u64 {
        self.archives.iter().map(|one| one.remote.size).sum()
    }

    /// What there is to download.
    pub(crate) fn missing(&self) -> u64 {
        if self.installed() { 0 } else { self.size() }
    }

    /// Installs the packages; [`Installer`] sees that one does at a time.
    async fn install(&self, fetcher: &Fetcher, progress: &Progress) -> Result<(), FetchError> {
        if self.installed() {
            return Ok(());
        }
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)?;
        self.sweep();
        let staging = self
            .directory
            .join(format!("{}.{}.part", self.name, self.ids.v4()));
        let installed = self.fill(&staging, fetcher, progress).await;
        progress.verifying.store(false, Ordering::Relaxed);
        if installed.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        installed
    }

    async fn fill(
        &self,
        staging: &Path,
        fetcher: &Fetcher,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        let mut before = 0;
        let start = progress.before.load(Ordering::Relaxed);
        for (index, archive) in self.archives.iter().enumerate() {
            progress.before.store(start + before, Ordering::Relaxed);
            let file = self.directory.join(format!("{}-{index}.tgz", self.name));
            fetcher.download(&archive.remote, &file, progress).await?;
            let (into, layout) = (staging.join(&archive.into), archive.layout);
            let from = file.clone();
            let unpacked = tokio::task::spawn_blocking(move || unpack(&from, &into, layout));
            let unpacked = unpacked.await.map_err(io::Error::other)?;
            let _ = std::fs::remove_file(&file);
            unpacked?;
            before += archive.remote.size;
        }
        std::fs::write(staging.join(COMPLETE), &self.name)?;
        let root = self.root();
        if root.exists() {
            std::fs::remove_dir_all(&root)?;
        }
        std::fs::rename(staging, &root)?;
        self.remove_older();
        Ok(())
    }

    /// Removes it.
    pub(crate) fn remove(&self) -> io::Result<()> {
        match std::fs::remove_dir_all(self.root()) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Removes folders an unpacking that did not finish left.
    fn sweep(&self) {
        self.remove_others(|name| name.ends_with(".part") && !name.contains(".tgz"));
    }

    /// Removes the engines of earlier versions; nothing loads them again.
    fn remove_older(&self) {
        let Some((kind, _)) = self.name.split_once('-') else {
            return;
        };
        self.remove_others(|name| name.starts_with(&format!("{kind}-")) && name != self.name);
    }

    fn remove_others(&self, remove: impl Fn(&str) -> bool) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if folder && entry.file_name().to_str().is_some_and(&remove) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn refused(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("a package holds {what}"),
    )
}

/// Where the entry named `path` goes below `into`: plain parts only, without a
/// package's own top folder.
fn place(path: &Path, into: &Path, layout: Layout) -> io::Result<PathBuf> {
    let mut parts = path.components().peekable();
    while parts.next_if_eq(&Component::CurDir).is_some() {}
    if layout == Layout::Package && !matches!(parts.next(), Some(Component::Normal(_))) {
        return Err(refused("a path that starts elsewhere"));
    }
    let mut placed = into.to_owned();
    for part in parts {
        match part {
            Component::Normal(part) => placed.push(part),
            _ => return Err(refused("a path that leaves its folder")),
        }
    }
    Ok(placed)
}

/// Whether a link to `target` stays in the folder it is in: one plain name.
fn beside(target: &Path) -> bool {
    let mut parts = target.components();
    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
}

/// Unpacks a `.tar.gz` into `into`, which it makes.
fn unpack(archive: &Path, into: &Path, layout: Layout) -> io::Result<()> {
    let mut archive = tar::Archive::new(GzDecoder::new(std::fs::File::open(archive)?));
    let mut folders = std::fs::DirBuilder::new();
    folders.recursive(true).mode(0o700);
    folders.create(into)?;
    let mut total = 0_u64;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = place(&entry.path()?, into, layout)?;
        if kind.is_dir() {
            folders.create(&path)?;
            continue;
        }
        if let Some(folder) = path.parent() {
            folders.create(folder)?;
        }
        if kind.is_symlink() && layout == Layout::Library {
            let target = entry.link_name()?.filter(|target| beside(target));
            let target = target.ok_or_else(|| refused("a link that leaves its folder"))?;
            std::os::unix::fs::symlink(target, &path)?;
            continue;
        }
        if !kind.is_file() {
            return Err(refused("something that is not a file or a folder"));
        }
        let run = entry.header().mode()? & 0o111 != 0;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if run { 0o700 } else { 0o600 })
            .open(&path)?;
        let room = UNPACKED_LIMIT - total;
        total += io::copy(&mut (&mut entry).take(room + 1), &mut file)?;
        if total > UNPACKED_LIMIT {
            return Err(refused("more than a package may"));
        }
    }
    Ok(())
}
