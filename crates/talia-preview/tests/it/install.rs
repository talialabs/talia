//! The browser is downloaded at its first use, and nothing that is not the
//! pinned archive is ever unpacked. The archives here are made up; upstream's
//! pins and words are in `fixtures/release.json`.

use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_preview::chrome::VERSION;
use talia_preview::chrome::install::{Archives, Download, Installer, Release};
use talia_prims::{SeededRandom, SystemClock, Uuids};
use tokio::sync::Semaphore;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../fixtures/release.json")).unwrap_or_default()
}

fn words(name: &str) -> String {
    recorded()[name].as_str().unwrap_or_default().to_owned()
}

/// A zip of `name`, `unix mode` and contents; every other entry is deflated.
fn zip(entries: &[(&str, u32, &[u8])]) -> anyhow::Result<Vec<u8>> {
    let mut archive = Vec::new();
    let mut directory = Vec::new();
    for (index, (name, mode, contents)) in entries.iter().enumerate() {
        let method: u16 = if index % 2 == 0 { 0 } else { 8 };
        let packed = if method == 0 {
            contents.to_vec()
        } else {
            let level = flate2::Compression::default();
            let mut deflate = flate2::write::DeflateEncoder::new(Vec::new(), level);
            deflate.write_all(contents)?;
            deflate.finish()?
        };
        let offset = u32::try_from(archive.len())?;
        let sizes = [
            u32::try_from(packed.len())?.to_le_bytes(),
            u32::try_from(contents.len())?.to_le_bytes(),
        ]
        .concat();
        let name_length = u16::try_from(name.len())?.to_le_bytes();
        archive.extend_from_slice(b"PK\x03\x04\x14\0\0\0");
        archive.extend_from_slice(&method.to_le_bytes());
        archive.extend_from_slice(&[0; 8]);
        archive.extend_from_slice(&sizes);
        archive.extend_from_slice(&name_length);
        archive.extend_from_slice(&[0; 2]);
        archive.extend_from_slice(name.as_bytes());
        archive.extend_from_slice(&packed);

        directory.extend_from_slice(b"PK\x01\x02\x14\x03\x14\0\0\0");
        directory.extend_from_slice(&method.to_le_bytes());
        directory.extend_from_slice(&[0; 8]);
        directory.extend_from_slice(&sizes);
        directory.extend_from_slice(&name_length);
        directory.extend_from_slice(&[0; 8]);
        directory.extend_from_slice(&(mode << 16).to_le_bytes());
        directory.extend_from_slice(&offset.to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
    }
    let count = u16::try_from(entries.len())?.to_le_bytes();
    let start = u32::try_from(archive.len())?;
    let size = u32::try_from(directory.len())?;
    archive.extend_from_slice(&directory);
    archive.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    archive.extend_from_slice(&count);
    archive.extend_from_slice(&count);
    archive.extend_from_slice(&size.to_le_bytes());
    archive.extend_from_slice(&start.to_le_bytes());
    archive.extend_from_slice(&[0; 2]);
    Ok(archive)
}

/// Serves one archive, in two halves.
struct Served {
    body: Mutex<Vec<u8>>,
    asked: AtomicUsize,
    /// The second half waits for a permit.
    gate: Arc<Semaphore>,
}

#[async_trait]
impl Archives for Served {
    async fn get(&self, _url: &str) -> Result<Download, String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let mut first = self.body.lock().map_err(|_| "poisoned")?.clone();
        let second = first.split_off(first.len() / 2);
        let gate = Arc::clone(&self.gate);
        let rest = futures_util::stream::once(async move {
            gate.acquire()
                .await
                .map_err(|_| "closed".to_owned())?
                .forget();
            Ok(second.into())
        });
        Ok(Download {
            length: None,
            chunks: futures_util::stream::iter([Ok(first.into())])
                .chain(rest)
                .boxed(),
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An installer under `home` whose pinned archive is `pinned`, served `body`.
fn installer(
    home: &Path,
    pinned: &[u8],
    body: Vec<u8>,
    permits: usize,
) -> (Installer, Arc<Served>) {
    let served = Arc::new(Served {
        body: Mutex::new(body),
        asked: AtomicUsize::new(0),
        gate: Arc::new(Semaphore::new(permits)),
    });
    let release = Release {
        platform: "linux64",
        url: "https://example.invalid/shell.zip".to_owned(),
        bytes: pinned.len() as u64,
        sha256: hex(pinned),
    };
    let clock = Arc::new(SystemClock::new());
    let random = Arc::new(SeededRandom::from_text("install"));
    let installer = Installer::new(
        home.to_owned(),
        Some(release),
        served.clone(),
        clock.clone(),
        Arc::new(Uuids::new(random, clock)),
    );
    (installer, served)
}

fn shell() -> anyhow::Result<Vec<u8>> {
    zip(&[
        (
            "chrome-headless-shell-linux64/chrome-headless-shell",
            0o100_755,
            b"#!/bin/sh\n",
        ),
        (
            "chrome-headless-shell-linux64/locales/en.pak",
            0o100_644,
            &[7; 4096],
        ),
    ])
}

const LONG: Duration = Duration::from_secs(30);

#[test]
fn the_pins_are_upstreams() {
    let recorded = recorded();
    assert_eq!(recorded["version"], VERSION);
    for platform in ["linux64", "linux-arm64", "mac-arm64", "mac-x64"] {
        let pinned = Release::pinned(platform);
        let pinned = pinned.map(|release| (release.bytes, release.sha256));
        let upstream = &recorded["releases"][platform];
        assert_eq!(
            pinned,
            upstream["bytes"]
                .as_u64()
                .zip(upstream["sha256"].as_str().map(str::to_owned)),
            "{platform}"
        );
    }
}

#[tokio::test]
async fn the_first_use_installs_and_the_next_finds_it() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir()?;
    let archive = shell()?;
    let (installer, served) = installer(home.path(), &archive, archive.clone(), 1);
    let program = installer.executable(LONG).await?;
    let root = home.path().join("tools/chrome-headless-shell/linux64");
    assert_eq!(program, root.join(VERSION).join("chrome-headless-shell"));
    assert_eq!(std::fs::read(&program)?, b"#!/bin/sh\n");
    assert_eq!(
        std::fs::metadata(&program)?.permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        std::fs::read(root.join(VERSION).join("locales/en.pak"))?,
        [7; 4096]
    );
    // Nothing of the download is left.
    assert_eq!(std::fs::read_dir(&root)?.count(), 1);
    assert_eq!(installer.executable(LONG).await?, program);
    assert_eq!(served.asked.load(Ordering::SeqCst), 1);
    Ok(())
}

#[tokio::test]
async fn a_caller_is_told_how_far_a_slow_download_is() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let archive = shell()?;
    let (installer, served) = installer(home.path(), &archive, archive.clone(), 0);
    let early = installer.executable(Duration::ZERO).await;
    let early = early.err().map(|error| error.to_string());
    assert!(
        early.as_deref().is_some_and(|said| {
            said.starts_with("T3 is installing its headless browser (0 of 0 MB downloaded)")
        }),
        "{early:?}"
    );
    served.gate.add_permits(1);
    installer.executable(LONG).await?;
    assert_eq!(served.asked.load(Ordering::SeqCst), 1);
    Ok(())
}

async fn refused(body: Vec<u8>, pinned: &[u8]) -> anyhow::Result<String> {
    let home = tempfile::tempdir()?;
    let (installer, served) = installer(home.path(), pinned, body, 2);
    let refused = installer.executable(LONG).await;
    let root = home.path().join("tools/chrome-headless-shell/linux64");
    anyhow::ensure!(std::fs::read_dir(&root)?.count() == 0, "something was left");
    // The next caller tries again.
    anyhow::ensure!(installer.executable(LONG).await.is_err(), "it installed");
    anyhow::ensure!(served.asked.load(Ordering::SeqCst) == 2, "it did not retry");
    refused
        .err()
        .map(|error| error.to_string())
        .ok_or_else(|| anyhow::anyhow!("it installed"))
}

#[tokio::test]
async fn what_is_not_the_pinned_archive_is_not_installed() -> anyhow::Result<()> {
    let archive = shell()?;
    let mut other = archive.clone();
    other[40] ^= 1;
    assert_eq!(refused(other, &archive).await?, words("badHash"));
    let short = archive[..archive.len() - 1].to_vec();
    assert_eq!(refused(short, &archive).await?, words("badHash"));
    let long = [archive.as_slice(), b"x"].concat();
    assert_eq!(refused(long, &archive).await?, words("tooLarge"));
    Ok(())
}

#[tokio::test]
async fn an_entry_outside_the_browsers_folder_is_refused() -> anyhow::Result<()> {
    let program = (
        "chrome-headless-shell-linux64/chrome-headless-shell",
        0o100_755,
        b"x".as_slice(),
    );
    for (name, mode) in [
        ("chrome-headless-shell-linux64/../escaped", 0o100_644),
        ("chrome-headless-shell-linux64//etc/escaped", 0o100_644),
        ("elsewhere/file", 0o100_644),
        // A link.
        ("chrome-headless-shell-linux64/link", 0o120_777),
    ] {
        let archive = zip(&[program, (name, mode, b"/etc/passwd")])?;
        let said = refused(archive.clone(), &archive).await?;
        assert_eq!(said, words("unsafeEntry"), "{name}");
    }
    let empty = zip(&[("chrome-headless-shell-linux64/other", 0o100_644, b"x")])?;
    assert_eq!(refused(empty.clone(), &empty).await?, words("noProgram"));
    Ok(())
}

fn root(home: &Path) -> std::path::PathBuf {
    home.join("tools/chrome-headless-shell/linux64")
}

fn left(home: &Path) -> anyhow::Result<Vec<String>> {
    let mut names = std::fs::read_dir(root(home))?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

#[tokio::test(start_paused = true)]
async fn a_download_that_stands_still_is_given_up() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let archive = shell()?;
    let (installer, _served) = installer(home.path(), &archive, archive.clone(), 0);
    let refused = installer.executable(Duration::from_secs(120)).await;
    let said = refused.err().map(|error| error.to_string());
    assert_eq!(said, Some(words("downloadFailed")));
    assert_eq!(left(home.path())?, Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn an_install_removes_all_but_the_newest_other_version() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    // The last is a download of another server's that still runs.
    for name in ["99.0.0.0", "100.0.0.2", "100.0.0.10", ".install-running"] {
        std::fs::create_dir_all(root(home.path()).join(name))?;
    }
    let archive = shell()?;
    let (installer, _served) = installer(home.path(), &archive, archive.clone(), 1);
    installer.executable(LONG).await?;
    assert_eq!(
        left(home.path())?,
        [".install-running", "100.0.0.10", VERSION]
    );
    Ok(())
}

#[tokio::test]
async fn a_browser_installed_meanwhile_is_left_alone() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir()?;
    let archive = shell()?;
    let (installer, served) = installer(home.path(), &archive, archive.clone(), 0);
    assert!(installer.executable(Duration::ZERO).await.is_err());
    // As another server sharing the home would.
    let folder = root(home.path()).join(VERSION);
    std::fs::create_dir_all(&folder)?;
    let theirs = folder.join("chrome-headless-shell");
    std::fs::write(&theirs, "theirs")?;
    std::fs::set_permissions(&theirs, std::fs::Permissions::from_mode(0o755))?;
    served.gate.add_permits(1);
    assert_eq!(installer.executable(LONG).await?, theirs);
    assert_eq!(std::fs::read(&theirs)?, b"theirs");
    assert_eq!(left(home.path())?, [VERSION]);
    Ok(())
}

#[test]
fn a_server_that_stops_leaves_nothing_of_its_download() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let archive = shell()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (installer, _served) = installer(home.path(), &archive, archive.clone(), 0);
    runtime.block_on(async {
        assert!(installer.executable(Duration::ZERO).await.is_err());
        // Until the archive is being written.
        while !left(home.path()).is_ok_and(|names| {
            names
                .iter()
                .any(|name| root(home.path()).join(name).join("download.zip").exists())
        }) {
            tokio::task::yield_now().await;
        }
    });
    drop(runtime);
    assert_eq!(left(home.path())?, Vec::<String>::new());
    Ok(())
}
