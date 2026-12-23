//! The model that tidies English dictation (`cleanup/CleanupTagger.ts`): fillers,
//! false starts and spoken corrections go, punctuation, case and numbers are
//! set, no word is rewritten. Upstream's own code runs it, under the machine's
//! Node.js (`host/build.mjs`); the model and what runs it are fetched when
//! first wanted, and until then, and whenever it is late or fails, the list of
//! filler words does (`text.rs`).

use std::ffi::OsString;
use std::io::{self, Read as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, UuidSource, clock};
use tokio_util::sync::CancellationToken;

use crate::engine::child::{self, Child, ChildError};
use crate::engine::install::{Engine, Installer};
use crate::fetch::{Digest, Fetcher, Progress, Remote};

const SCRIPT: &str = "upstream-cleanup.mjs";
/// The most a dictation waits for the model, loading it included.
const BUDGET: Duration = Duration::from_millis(1000);
/// How long after a failed download or load it is not tried again.
const AGAIN_MILLIS: i64 = 10 * 60_000;
const PIN: &str = ".pin";
/// The bundle's files, with upper bounds on their unpacked size.
const FILES: [(&str, u64); 3] = [
    ("tokenizer.json", 16 << 20),
    ("runtime.json", 1 << 20),
    ("cleanup_tagger_v3.int8.onnx", 64 << 20),
];
const MAX_ENTRIES: usize = 16;

/// Hex's cleanup tagger 3 (MIT code; weights fine-tuned from
/// `ModernBERT`-base, Apache-2.0), as upstream pins it.
pub(crate) fn model() -> Remote {
    Remote {
        url: "https://github.com/anomalyco/hex/releases/download/model-cleanup-tagger-3/\
              HexCleanupTagger-3-onnx.zip"
            .to_owned(),
        size: 26_975_342,
        digest: Digest::Sha256(
            "e8e468e3e36b45a0c62f6aab136a49ecb0de451e43690f02bffe5303140c42ce".to_owned(),
        ),
    }
}

/// Where the model is and what it is run with.
#[derive(Clone)]
pub(crate) struct Place {
    pub node: OsString,
    /// Where the host's files are written.
    pub host: PathBuf,
    /// `<state>/speech/cleanup`.
    pub directory: PathBuf,
    pub model: Remote,
    /// What runs it.
    pub runtime: Engine,
    pub fetcher: Arc<Fetcher>,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
}

impl Place {
    fn folder(&self) -> PathBuf {
        self.directory.join("tagger-3")
    }

    fn pin(&self) -> &str {
        match &self.model.digest {
            Digest::Sha256(digest) | Digest::Sha512(digest) => digest,
        }
    }

    fn installed(&self) -> bool {
        let folder = self.folder();
        self.runtime.installed()
            && std::fs::read_to_string(folder.join(PIN)).is_ok_and(|held| held == self.pin())
            && FILES.iter().all(|(name, _)| folder.join(name).is_file())
    }
}

#[derive(Default)]
struct State {
    installing: bool,
    retry_at: i64,
    /// Cancelled when the model is let go.
    release: CancellationToken,
}

#[derive(Default)]
pub(crate) struct Tagger {
    state: Mutex<State>,
    held: Arc<tokio::sync::Mutex<Option<Child>>>,
    installer: Installer,
    closing: CancellationToken,
}

/// What to tidy.
pub(crate) struct Heard {
    pub text: String,
    /// `parakeet` or `qwen3`: the model is told which wrote it.
    pub asr: &'static str,
    /// Words it must leave alone.
    pub terms: Vec<String>,
}

impl Tagger {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tidied text; nothing while the model is not here (which starts its
    /// download), when it does not load, or when it is late.
    pub(crate) async fn clean(self: &Arc<Self>, place: Place, heard: Heard) -> Option<String> {
        if self.closing.is_cancelled() {
            return None;
        }
        if !place.installed() {
            self.start_install(place);
            return None;
        }
        let warm = self.held.try_lock().is_ok_and(|held| held.is_some());
        let release = {
            let state = self.state();
            if !warm && place.clock.now_millis() < state.retry_at {
                return None;
            }
            state.release.clone()
        };
        let clock = Arc::clone(&place.clock);
        let this = Arc::clone(self);
        // A load goes on for the next dictation when this one stops waiting.
        let work = tokio::spawn(async move {
            tokio::select! {
                () = release.cancelled() => None,
                cleaned = this.run(&place, heard) => cleaned,
            }
        });
        clock::timeout(clock.as_ref(), BUDGET, work)
            .await?
            .ok()
            .flatten()
    }

    async fn run(&self, place: &Place, heard: Heard) -> Option<String> {
        let started = place.clock.monotonic();
        let mut held = self.held.lock().await;
        let mut budget = None;
        if !held.as_mut().is_some_and(Child::alive) {
            *held = None;
            match load(place).await {
                Ok(child) => *held = Some(child),
                Err(error) => {
                    tracing::warn!(%error, "the model that tidies dictation did not load");
                    self.state().retry_at = place.clock.now_millis() + AGAIN_MILLIS;
                    return None;
                }
            }
            // A model that had to load answers within what is left.
            let spent = place.clock.monotonic().saturating_sub(started);
            budget = Some(u64::try_from(BUDGET.saturating_sub(spent).as_millis()).unwrap_or(0));
        }
        let message = json!({
            "kind": "clean",
            "text": heard.text,
            "asr": heard.asr,
            "terms": heard.terms,
            "budget": budget,
        });
        let reply = held.as_mut()?.request(message, None).await;
        match reply {
            Ok(mut reply) => match reply.get_mut("text").map(Value::take) {
                Some(Value::String(text)) => Some(text),
                _ => None,
            },
            Err(error) => {
                tracing::debug!(%error, "the dictation was not tidied by the model");
                if matches!(error, ChildError::Stopped(_)) {
                    *held = None;
                }
                None
            }
        }
    }

    fn start_install(self: &Arc<Self>, place: Place) {
        {
            let mut state = self.state();
            if state.installing || place.clock.now_millis() < state.retry_at {
                return;
            }
            state.installing = true;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let installed = tokio::select! {
                () = this.closing.cancelled() => Ok(()),
                installed = install(&place, &this.installer) => installed,
            };
            let mut state = this.state();
            state.installing = false;
            if let Err(error) = installed {
                tracing::warn!(%error, "the model that tidies dictation could not be installed");
                state.retry_at = place.clock.now_millis() + AGAIN_MILLIS;
            }
        });
    }

    /// Lets the loaded model go; the next dictation loads it again.
    pub(crate) fn release(&self) {
        std::mem::take(&mut self.state().release).cancel();
        if let Ok(mut held) = self.held.try_lock() {
            *held = None;
            return;
        }
        let held = Arc::clone(&self.held);
        tokio::spawn(async move { *held.lock().await = None });
    }

    /// The server is ending.
    pub(crate) async fn close(&self) {
        self.closing.cancel();
        std::mem::take(&mut self.state().release).cancel();
        *self.held.lock().await = None;
    }
}

async fn load(place: &Place) -> Result<Child, ChildError> {
    let stopped = |error: io::Error| ChildError::Stopped(error.to_string());
    child::put_host(&place.host).map_err(stopped)?;
    let mut child = Child::start(&place.node, &place.host, SCRIPT, &[]).map_err(stopped)?;
    // The runtime is loaded by its place below this one, and looked for
    // nowhere else.
    let message = json!({
        "kind": "load",
        "folder": place.folder(),
        "runtime": place.runtime.root().join("package.json"),
    });
    child.request(message, None).await?;
    Ok(child)
}

#[derive(Debug, thiserror::Error)]
enum InstallError {
    #[error(transparent)]
    Fetch(#[from] crate::fetch::FetchError),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("the unpacking did not end: {0}")]
    Unpacking(#[from] tokio::task::JoinError),
}

async fn install(place: &Place, installer: &Installer) -> Result<(), InstallError> {
    let progress = Progress::default();
    installer
        .install(&place.runtime, &place.fetcher, &progress)
        .await?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&place.directory)?;
    let archive = place.directory.join("tagger-3.zip");
    place
        .fetcher
        .download(&place.model, &archive, &progress)
        .await?;
    let staging = place
        .directory
        .join(format!(".install-{}", place.uuids.v4()));
    let (folder, pin) = (place.folder(), place.pin().to_owned());
    tokio::task::spawn_blocking(move || {
        let done = publish(&archive, &staging, &folder, &pin);
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&archive);
        done
    })
    .await??;
    Ok(())
}

/// Unpacks the bundle beside where it goes and moves it there in one step.
fn publish(archive: &Path, staging: &Path, folder: &Path, pin: &str) -> io::Result<()> {
    std::fs::DirBuilder::new().mode(0o700).create(staging)?;
    unzip(&std::fs::read(archive)?, staging)?;
    write_new(&staging.join(PIN), pin.as_bytes())?;
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::rename(staging, folder)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()
}

fn bad(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the model's archive {what}"),
    )
}

/// `bytes` of a little endian number at `at`.
fn number(zip: &[u8], at: usize, bytes: usize) -> io::Result<usize> {
    let part = zip.get(at..at.saturating_add(bytes));
    let part = part.ok_or_else(|| bad("is cut off"))?;
    let value = part
        .iter()
        .rev()
        .fold(0_usize, |value, &byte| (value << 8) | usize::from(byte));
    Ok(value)
}

/// Takes the bundle's files out of the zip `zip` into `into`: only the known
/// names, flat or under one folder, once each, within their limits.
fn unzip(zip: &[u8], into: &Path) -> io::Result<()> {
    // The directory's end, which a comment of up to 64 KiB may follow.
    let from = zip.len().saturating_sub(22 + 0xffff);
    let end = (from..=zip.len().saturating_sub(22))
        .rev()
        .find(|&at| zip.get(at..at + 4) == Some(b"PK\x05\x06"))
        .ok_or_else(|| bad("has no directory"))?;
    let entries = number(zip, end + 10, 2)?;
    if entries > MAX_ENTRIES {
        return Err(bad("holds too much"));
    }
    let mut at = number(zip, end + 16, 4)?;
    let mut found = Vec::new();
    for _ in 0..entries {
        if zip.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err(bad("has a broken directory"));
        }
        let flags = number(zip, at + 8, 2)?;
        let method = number(zip, at + 10, 2)?;
        let packed = number(zip, at + 20, 4)?;
        let size = number(zip, at + 24, 4)?;
        let name_length = number(zip, at + 28, 2)?;
        let extra = number(zip, at + 30, 2)? + number(zip, at + 32, 2)?;
        let local = number(zip, at + 42, 4)?;
        let name = zip.get(at + 46..at + 46 + name_length);
        let name = name.and_then(|name| std::str::from_utf8(name).ok());
        let name = name.ok_or_else(|| bad("has a name that is no text"))?;
        at += 46 + name_length + extra;
        if name.ends_with('/') {
            continue;
        }
        let parts = name.split('/').collect::<Vec<_>>();
        let base = parts.last().copied().unwrap_or_default();
        let known = FILES.iter().find(|(known, _)| *known == base);
        let Some(&(known, limit)) = known else {
            return Err(bad("holds a file that is not of the model"));
        };
        let fits = u64::try_from(size).is_ok_and(|size| size <= limit);
        if parts.len() > 2 || found.contains(&known) || !fits || flags & 1 != 0 {
            return Err(bad("holds a file that cannot be taken"));
        }
        found.push(known);
        if zip.get(local..local + 4) != Some(b"PK\x03\x04") {
            return Err(bad("has a file that is not there"));
        }
        let skip = number(zip, local + 26, 2)? + number(zip, local + 28, 2)?;
        let start = local + 30 + skip;
        let data = zip.get(start..start.saturating_add(packed));
        let data = data.ok_or_else(|| bad("is cut off"))?;
        let bytes = match method {
            0 => data.to_vec(),
            8 => {
                let mut bytes = Vec::new();
                let room = u64::try_from(size).unwrap_or(0) + 1;
                flate2::read::DeflateDecoder::new(data)
                    .take(room)
                    .read_to_end(&mut bytes)?;
                bytes
            }
            _ => return Err(bad("is packed in a way that is not read")),
        };
        if bytes.len() != size {
            return Err(bad("has a file of another size than it says"));
        }
        write_new(&into.join(known), &bytes)?;
    }
    if found.len() == FILES.len() {
        Ok(())
    } else {
        Err(bad("lacks a file"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip of stored files.
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let short = |n: usize| u16::try_from(n).unwrap().to_le_bytes();
        let long = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
        let (mut zip, mut directory) = (Vec::new(), Vec::new());
        for (name, bytes) in files {
            let local = zip.len();
            zip.extend_from_slice(b"PK\x03\x04");
            zip.extend_from_slice(&[0; 14]);
            zip.extend_from_slice(&long(bytes.len()));
            zip.extend_from_slice(&long(bytes.len()));
            zip.extend_from_slice(&short(name.len()));
            zip.extend_from_slice(&short(0));
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(bytes);
            directory.extend_from_slice(b"PK\x01\x02");
            directory.extend_from_slice(&[0; 16]);
            directory.extend_from_slice(&long(bytes.len()));
            directory.extend_from_slice(&long(bytes.len()));
            directory.extend_from_slice(&short(name.len()));
            directory.extend_from_slice(&[0; 12]);
            directory.extend_from_slice(&long(local));
            directory.extend_from_slice(name.as_bytes());
        }
        let start = zip.len();
        zip.extend_from_slice(&directory);
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&[0; 4]);
        zip.extend_from_slice(&short(files.len()));
        zip.extend_from_slice(&short(files.len()));
        zip.extend_from_slice(&long(directory.len()));
        zip.extend_from_slice(&long(start));
        zip.extend_from_slice(&short(0));
        zip
    }

    #[test]
    fn only_the_models_own_files_come_out_of_its_archive() {
        let [a, b, c] = FILES.map(|(name, _)| name);
        let nested = format!("bundle/{c}");
        let good = zip(&[(a, b"1"), (b, b"2"), (&nested, b"3")]);
        let folder = tempfile::tempdir().unwrap();
        unzip(&good, folder.path()).unwrap();
        assert_eq!(std::fs::read(folder.path().join(c)).unwrap(), b"3");

        let outside = format!("../{a}");
        let deep = format!("x/y/{a}");
        let large = vec![0; (1 << 20) + 1];
        let refused: [&[(&str, &[u8])]; 6] = [
            &[(a, b"1"), (b, b"2")],
            &[(a, b"1"), (a, b"1"), (b, b"2"), (c, b"3")],
            &[("extra", b"1"), (a, b"1"), (b, b"2"), (c, b"3")],
            &[(&outside, b"1"), (b, b"2"), (c, b"3")],
            &[(&deep, b"1"), (b, b"2"), (c, b"3")],
            &[(a, b"1"), (b, &large), (c, b"3")],
        ];
        for files in refused {
            let folder = tempfile::tempdir().unwrap();
            let into = folder.path().join("in");
            std::fs::create_dir(&into).unwrap();
            let failed = unzip(&zip(files), &into);
            // A path that leaves lands on its own name inside.
            let left = folder.path().join(a).exists();
            assert!(
                !left && (failed.is_err() || files[0].0 == outside),
                "{files:?}"
            );
        }
        assert!(unzip(b"PK not a zip", folder.path()).is_err());
    }
}
