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

use std::fmt::Write as _;
use std::io::{self, Read as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::GzDecoder;
use sha2::{Digest as _, Sha256};
use talia_prims::UuidSource;

use crate::fetch::{Digest, FetchError, Fetcher, Progress, Remote};

/// The most a package may unpack to.
const UNPACKED_LIMIT: u64 = 512 << 20;
/// Written last: a folder without it is not whole. It names the folder, and
/// then every file in it.
const COMPLETE: &str = ".talia-complete";

/// What an archive may hold, and where its files go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    /// A package of the registry: one top folder, which is left out.
    Package,
    /// A package that carries its programs for every machine below `bin`: only
    /// the ones below this folder are unpacked.
    Only(&'static str),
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

/// A test's packages: a list of `{into, url, size, sha256}`.
pub(crate) fn made_up(json: &str) -> Vec<Archive> {
    #[derive(serde::Deserialize)]
    struct Listed {
        into: String,
        url: String,
        size: u64,
        sha256: String,
    }
    let listed: Vec<Listed> = serde_json::from_str(json).unwrap_or_default();
    let archive = |one: Listed| Archive {
        into: one.into,
        remote: Remote {
            url: one.url,
            size: one.size,
            digest: Digest::Sha256(one.sha256),
        },
        layout: Layout::Package,
    };
    listed.into_iter().map(archive).collect()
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
    let (os, arch) = (crate::platform::os(), crate::platform::arch());
    let library = match (os, arch) {
        ("linux", "x64") => package!(
            "@transcribe-cpp/linux-x64-cpu-vulkan",
            "linux-x64-cpu-vulkan-0.6.0",
            22_884_209,
            "e263U+LEvahKQS907B+/gKymIQf0Znl8VzkD2VpJlkzYCj1W6dIkzr7qZcoy/EmKgmEg2g0xqapTZ0OrudIbUA=="
        ),
        ("linux", "arm64") => package!(
            "@transcribe-cpp/linux-arm64-cpu-vulkan",
            "linux-arm64-cpu-vulkan-0.6.0",
            18_556_425,
            "e5enhwuzJ9EdO9U/JrLCYunZ8cQm1065GCpI2g4LJ6zz7mSdTfSUegDpLlUX+ScKYUOtjNVT22boWkR8XOITdw=="
        ),
        ("darwin", "arm64") => package!(
            "@transcribe-cpp/darwin-arm64-metal",
            "darwin-arm64-metal-0.6.0",
            2_907_098,
            "T0hXEe/osxe6WVkWGEwyQbCvWy78rJrvEa+iKuvPldSvuWocBFb97kfs7BB+h888kSLovL+ElW/lKuC5UIm6Uw=="
        ),
        ("darwin", "x64") => package!(
            "@transcribe-cpp/darwin-x64-cpu",
            "darwin-x64-cpu-0.6.0",
            1_948_842,
            "iv/oGJZbllafV7P9FI6q06WHlABl9Ut3B1q1+qGOLytaD6bQSdBqQTzxv0gDhsFxDh7PMh5+JL5pKPRH0tPM5w=="
        ),
        _ => return None,
    };
    let koffi = koffi_binary(os, arch)?;
    Some([BINDING, KOFFI, library, koffi].map(Archive::from).to_vec())
}

/// The library of dictation below the engine's folder: the one the binding is
/// told to load.
pub(crate) fn dictation_library(packages: &[Archive]) -> Option<String> {
    let name = match crate::platform::os() {
        "darwin" => "libtranscribe.dylib",
        _ => "libtranscribe.so",
    };
    let own = packages
        .iter()
        .find(|one| one.into.starts_with("node_modules/@transcribe-cpp/"))?;
    Some(format!("{}/{name}", own.into))
}

/// `name` with a short digest of everything that is in the folder, so that a
/// new pin of any part is a new folder.
pub(crate) fn named(name: &str, archives: &[Archive]) -> String {
    let mut hash = Sha256::new();
    for archive in archives {
        match &archive.remote.digest {
            Digest::Sha256(digest) | Digest::Sha512(digest) => hash.update(digest),
        }
    }
    let mut named = format!("{name}-");
    for byte in hash.finalize().iter().take(4) {
        let _ = write!(named, "{byte:02x}");
    }
    named
}

/// `onnxruntime-common` 1.31.1, MIT.
const ONNX_COMMON: Package = package!(
    "onnxruntime-common",
    "onnxruntime-common-1.31.1",
    72_322,
    "F+nnYNiQtmNJ95V6R/isBJqiVpdANCrsMEg1OaF+Bkbl3GAtzWLR7Ng17Ld0QtYtYJyotOHPJzOQn1Y6PLZjpg=="
);
/// `onnxruntime-node` 1.31.1, MIT: its programs for every machine.
const ONNX: Package = package!(
    "onnxruntime-node",
    "onnxruntime-node-1.31.1",
    115_391_311,
    "ijnSghbDHVWaQ2nDPmVccPlCHI8kH1Mx1aJ4a/qzRP16bBcVs4E3EqZQKZCkhWnbqN1tuQWxagimFtDpbPYYQw=="
);

/// What runs the model that tidies English dictation, on the machines the
/// package has programs for: upstream ships it with its server.
pub(crate) fn onnx(os: &str, arch: &str) -> Option<Vec<Archive>> {
    let kept = match (os, arch) {
        ("linux", "x64") => "bin/napi-v6/linux/x64",
        ("linux", "arm64") => "bin/napi-v6/linux/arm64",
        ("darwin", "arm64") => "bin/napi-v6/darwin/arm64",
        _ => return None,
    };
    let runtime = Archive {
        layout: Layout::Only(kept),
        ..Archive::from(ONNX)
    };
    Some(vec![ONNX_COMMON.into(), runtime])
}

/// What says formulas in words: KaTeX, Speech Rule Engine and what that
/// loads. Upstream ships them with its server.
pub(crate) fn math() -> Vec<Archive> {
    [
        package!(
            "katex",
            "katex-0.18.10",
            1_499_173,
            "/B6p9eY9DX7aHBfpkHdpirDTZ5QH9xTwL9y837PWuzuv41O5jFdqNQwVQEQsimY0/iVNkwBY4+4hMfhQ7d4Dbw=="
        ),
        package!(
            "speech-rule-engine",
            "speech-rule-engine-4.1.5",
            848_076,
            "Nx4d44Ca0FQ4ve9WS8Ja6w2zkI9q7JvH1+3nI9zh4aU/vICXTZWzzYR4MyYRkk/5vcF7OMkwjYkX3qrfahfOgg=="
        ),
        package!(
            "commander",
            "commander-13.1.0",
            51_398,
            "/rFeCpNJQbhSZjGVwO9RFV3xPqbnERS8MmIQzCtD/zl6gpJuV/bMLuN92oG3F7d8oDEHHRrujSXNUr8fpjntKw=="
        ),
        package!(
            "@xmldom/xmldom",
            "xmldom-0.9.12",
            109_708,
            "5AXjrcMClTryPe9LgZrygpB1lj7s0S9E0+W+AHaVKAVyHanafK86iPSvG5xHVSp/jC+VH1UXu0TAEmY279xH7A=="
        ),
        package!(
            "wicked-good-xpath",
            "wicked-good-xpath-1.3.0",
            12_594,
            "Gd9+TUn5nXdwj/hFsPVx5cuHHiF5Bwuc30jZ4+ronF1qHK5O7HD0sgmXWSEgwKquT3ClLoKPVbO6qGwVwLzvAw=="
        ),
    ]
    .map(Archive::from)
    .to_vec()
}

/// The release of `github.com/pingdotgg/audio.cpp` upstream pins.
pub(crate) const AUDIO_VERSION: &str = "t3-2026.11.30";

/// What reading aloud needs on a machine: the audio.cpp library, and `koffi`
/// to call it.
pub(crate) struct Library {
    pub archives: Vec<Archive>,
    /// The library below the engine's folder.
    pub path: &'static str,
    /// The backend this build speeds up; every build also runs on the CPU.
    pub backend: &'static str,
    /// The oldest glibc it loads on.
    pub minimum_glibc: Option<&'static str>,
}

/// `koffi`'s binary for this machine.
fn koffi_binary(os: &str, arch: &str) -> Option<Package> {
    Some(match (os, arch) {
        ("linux", "x64") => package!(
            "@koromix/koffi-linux-x64",
            "koffi-linux-x64-3.3.6",
            608_658,
            "RTRbVTZ1rf1GFowSsbuU2acYoRq66ZwJGh+rTgau1Cat3muv2884p0FRH6UKfwlgWkpjIHJ7N8N0liM7Oe2eAQ=="
        ),
        ("linux", "arm64") => package!(
            "@koromix/koffi-linux-arm64",
            "koffi-linux-arm64-3.3.6",
            605_117,
            "8LuJcdH74wTg7JcZjnRnb3z+qWPKcEDSv8HRPkWTVD56TFm0CXZXgl/WJ4maDbWem6ZoXxc87a8nQEA+wABzNA=="
        ),
        ("darwin", "arm64") => package!(
            "@koromix/koffi-darwin-arm64",
            "koffi-darwin-arm64-3.3.6",
            411_208,
            "++V4qscXff/Ya5cE6vOPOomcxk3T5JQu81Uc0fvoso3VVELcoHt2/dz9E0FY0EPyQNIRcWOVg7CgvsPCKId9lg=="
        ),
        ("darwin", "x64") => package!(
            "@koromix/koffi-darwin-x64",
            "koffi-darwin-x64-3.3.6",
            455_879,
            "eOyit0eyfkmdXCNlOkG8cNtpQUx+dikr1QsozJdwm7/zH1u7KP5dRtmsaGUMLSUY7cVYSRTUStkwHBrHjBtuzw=="
        ),
        _ => return None,
    })
}

/// The library built for `os` and `arch`, in Node's names for them.
pub(crate) fn library(os: &str, arch: &str) -> Option<Library> {
    let koffi = [KOFFI, koffi_binary(os, arch)?].map(Archive::from);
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
    let library = Archive {
        into: String::new(),
        remote: Remote {
            url,
            size,
            digest: Digest::Sha256(sha256.to_owned()),
        },
        layout: Layout::Library,
    };
    let (backend, minimum_glibc) = match (os, arch) {
        ("darwin", "arm64") => ("metal", None),
        ("darwin", _) => ("cpu", None),
        _ => ("vulkan", Some("2.28")),
    };
    Some(Library {
        archives: std::iter::once(library).chain(koffi).collect(),
        path,
        backend,
        minimum_glibc,
    })
}

/// Sees that what goes by it is installed one at a time. An engine goes by the
/// same one always; others may be installed beside it.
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

    /// Whether all of it is there. One file that has gone since has the folder
    /// built again: `require` would look for a missing package in the folders
    /// above this one, and run what it finds there.
    pub(crate) fn installed(&self) -> bool {
        let root = self.root();
        let Ok(mark) = std::fs::read_to_string(root.join(COMPLETE)) else {
            return false;
        };
        let mut files = mark.lines().skip(1).peekable();
        files.peek().is_some() && files.all(|file| root.join(file).symlink_metadata().is_ok())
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
        // Also when the download is given up, which drops this.
        let staged = Staged::new(staging);
        let installed = self.fill(&staged, fetcher, progress).await;
        progress.verifying.store(false, Ordering::Relaxed);
        installed
    }

    async fn fill(
        &self,
        staged: &Staged,
        fetcher: &Fetcher,
        progress: &Progress,
    ) -> Result<(), FetchError> {
        let (mut before, mut placed) = (0, 0);
        let start = progress.before.load(Ordering::Relaxed);
        for (index, archive) in self.archives.iter().enumerate() {
            progress.before.store(start + before, Ordering::Relaxed);
            let file = self.directory.join(format!("{}-{index}.tgz", self.name));
            // The check of the archive before is over.
            progress.verifying.store(false, Ordering::Relaxed);
            fetcher.download(&archive.remote, &file, progress).await?;
            let (into, layout) = (staged.folder.join(&archive.into), archive.layout);
            let (from, folder) = (file.clone(), staged.folder.clone());
            let given_up = Arc::clone(&staged.given_up);
            let unpacked = tokio::task::spawn_blocking(move || {
                let unpacked = unpack(&from, &into, layout, &given_up);
                // Whoever gave up has removed the folder already, and this
                // thread may have made some of it again.
                if given_up.load(Ordering::SeqCst) {
                    let _ = std::fs::remove_dir_all(folder);
                }
                unpacked
            });
            let unpacked = unpacked.await.map_err(io::Error::other)?;
            let _ = std::fs::remove_file(&file);
            placed += unpacked?;
            before += archive.remote.size;
        }
        // The mark says that all is there, so all is on disk before it.
        let folder = staged.folder.clone();
        let synced = tokio::task::spawn_blocking(move || {
            let mut files = String::new();
            sync_tree(&folder, "", &mut files).map(|()| files)
        });
        let files = synced.await.map_err(io::Error::other)??;
        // Without one of them the folder would count as whole for good.
        if files.lines().count() != placed {
            return Err(
                io::Error::other("files of an engine went away while it was unpacked").into(),
            );
        }
        let mark = staged.folder.join(COMPLETE);
        std::fs::write(&mark, format!("{}\n{files}", self.name))?;
        std::fs::File::open(&mark)?.sync_all()?;
        std::fs::File::open(&staged.folder)?.sync_all()?;
        self.remove()?;
        std::fs::rename(&staged.folder, self.root())?;
        std::fs::File::open(&self.directory)?.sync_all()?;
        self.remove_older();
        Ok(())
    }

    /// Removes it. It stops counting as installed before any of it goes.
    pub(crate) fn remove(&self) -> io::Result<()> {
        let gone = self
            .directory
            .join(format!("{}.{}.part", self.name, self.ids.v4()));
        match std::fs::rename(self.root(), &gone) {
            Ok(()) => match std::fs::remove_dir_all(gone) {
                // An install that sweeps may be at the same folder.
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Removes folders an unpacking or a removal of this engine that did not
    /// finish left: another engine may be unpacked at this moment. What was
    /// downloaded of an archive stays, to go on from.
    fn sweep(&self) {
        let own = format!("{}.", self.name);
        self.remove_others(|name| name.starts_with(&own) && name.ends_with(".part"));
    }

    /// Removes the engines of earlier versions, and what was downloaded of
    /// them; nothing loads them again.
    fn remove_older(&self) {
        let Some((kind, _)) = self.name.split_once('-') else {
            return;
        };
        self.remove_others(|name| {
            name.starts_with(&format!("{kind}-")) && !name.starts_with(&self.name)
        });
    }

    fn remove_others(&self, remove: impl Fn(&str) -> bool) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        for entry in entries.flatten() {
            if !entry.file_name().to_str().is_some_and(&remove) {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let _ = std::fs::remove_dir_all(entry.path());
            } else {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// The folder an engine is unpacked into before it has its name. Dropped, it
/// takes the folder with it, if it is still there.
struct Staged {
    folder: PathBuf,
    given_up: Arc<AtomicBool>,
}

impl Staged {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            given_up: Arc::default(),
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        self.given_up.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Writes every file and folder below `folder` to disk, and adds to `files`
/// a line with the path of each file and link, which is `below` in the engine's.
fn sync_tree(folder: &Path, below: &str, files: &mut String) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name().into_string();
        let name = name.map_err(|_| refused("a name that is not text"))?;
        if kind.is_dir() {
            sync_tree(&entry.path(), &format!("{below}{name}/"), files)?;
            continue;
        }
        if kind.is_file() {
            std::fs::File::open(entry.path())?.sync_all()?;
        }
        let _ = writeln!(files, "{below}{name}");
    }
    std::fs::File::open(folder)?.sync_all()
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
    if layout != Layout::Library && !matches!(parts.next(), Some(Component::Normal(_))) {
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

/// Whether `path` is a folder on the way to `kept`.
fn kept_above(path: &Path, kept: &str) -> bool {
    Path::new(kept).starts_with(path)
}

/// Whether a link to `target` stays in the folder it is in: one plain name.
fn beside(target: &Path) -> bool {
    let mut parts = target.components();
    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
}

/// Unpacks a `.tar.gz` into `into`, which it makes, and says how many files
/// and links that were.
fn unpack(archive: &Path, into: &Path, layout: Layout, given_up: &AtomicBool) -> io::Result<usize> {
    let mut archive = tar::Archive::new(GzDecoder::new(std::fs::File::open(archive)?));
    let mut folders = std::fs::DirBuilder::new();
    folders.recursive(true).mode(0o700);
    folders.create(into)?;
    let (mut total, mut placed) = (0_u64, 0);
    for entry in archive.entries()? {
        if given_up.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = place(&entry.path()?, into, layout)?;
        if let Layout::Only(kept) = layout {
            let within = path.strip_prefix(into).unwrap_or(&path);
            if within.starts_with("bin") && !within.starts_with(kept) && !kept_above(within, kept) {
                continue;
            }
        }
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
            placed += 1;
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
        placed += 1;
    }
    Ok(placed)
}

#[cfg(test)]
mod reading_pins {
    use super::*;

    /// The library is pinned as upstream's `runtime.ts` pins it.
    #[test]
    fn the_library_is_upstreams() -> anyhow::Result<()> {
        let recorded = include_str!("../../tests/upstream/reading.json");
        let recorded: serde_json::Value = serde_json::from_str(recorded)?;
        let pins = recorded["pins"].as_array().map_or(&[][..], Vec::as_slice);
        assert_eq!(pins.len(), 4);
        for pin in pins {
            let text = |name: &str| pin[name].as_str().unwrap_or_default();
            let ours = library(text("platform"), text("arch"));
            let ours = ours.ok_or_else(|| anyhow::anyhow!("no library"))?;
            let remote = ours.archives.first().map(|archive| &archive.remote);
            let remote = remote.ok_or_else(|| anyhow::anyhow!("no archive"))?;
            assert_eq!(remote.url, text("url"));
            assert_eq!(Some(remote.size), pin["size"].as_u64());
            assert!(matches!(&remote.digest, Digest::Sha256(d) if d == text("sha256")));
            assert_eq!(ours.path, text("library"));
            assert_eq!(ours.backend, text("backend"));
            assert_eq!(ours.minimum_glibc, pin["minimumGlibc"].as_str());
        }
        Ok(())
    }
}
