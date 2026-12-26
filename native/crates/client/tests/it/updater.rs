//! SECURITY: the download of a newer version, from a release server of the test's own that speaks
//! HTTPS. Each condition that is taken away in `updater/fetch.rs` makes one of these fail.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use talia_native_client::Trust;
use talia_native_client::updater::fetch::{Source, fetch};
use talia_native_client::updater::place::Folder;
use talia_native_client::updater::{Failure, LINUX, Ready};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use url::Url;

use crate::tls::certificate;

const VERSION: &str = "0.2.0";
const THIS: &str = "0.1.0";
const LARGEST: u64 = 1 << 20;

/// What the server answers to a path: the whole answer, with its head.
type Answers = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn answer(head: &str, body: &[u8]) -> Vec<u8> {
    let length = body.len();
    let head = format!("HTTP/1.1 {head}\r\ncontent-length: {length}\r\n\r\n");
    [head.as_bytes(), body].concat()
}

struct Releases {
    runtime: tokio::runtime::Runtime,
    /// `https://localhost:<port>/`.
    base: Url,
    root: Vec<u8>,
    answers: Answers,
    asked: Arc<Mutex<Vec<String>>>,
    home: tempfile::TempDir,
}

fn sum(bytes: &[u8]) -> String {
    let sum = ring::digest::digest(&ring::digest::SHA256, bytes);
    sum.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A download of `version` whose program is a script.
fn package(version: &str) -> Vec<u8> {
    let packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(packed);
    let said = format!("talia abc\nrelease {version}\n");
    for (name, mode, data) in [
        ("talia-desktop", 0o755, "#!/bin/sh\nexit 0\n"),
        ("VERSION", 0o644, &said),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(mode);
        header.set_size(data.len() as u64);
        let path = format!("{}/{name}", LINUX.top);
        tar.append_data(&mut header, path, data.as_bytes())
            .expect("an entry");
    }
    tar.into_inner()
        .and_then(|packed| packed.finish())
        .expect("an archive")
}

impl Releases {
    /// With one good release.
    fn new() -> Self {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let certificate = certificate("localhost");
        let listener = runtime
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("a port");
        let port = listener.local_addr().expect("an address").port();
        let (answers, asked) = (Answers::default(), Arc::<Mutex<Vec<String>>>::default());
        let (given, heard) = (Arc::clone(&answers), Arc::clone(&asked));
        let tls = certificate.server;
        runtime.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tls, given, heard) = (tls.clone(), Arc::clone(&given), Arc::clone(&heard));
                tokio::spawn(async move {
                    let Ok(socket) = tls.accept(socket).await else {
                        return;
                    };
                    let mut socket = BufReader::new(socket);
                    let mut first = String::new();
                    let _ = socket.read_line(&mut first).await;
                    let mut line = String::from("x");
                    while !line.trim().is_empty() {
                        line.clear();
                        let _ = socket.read_line(&mut line).await;
                    }
                    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
                    let found = given.lock().expect("answers").get(&path).cloned();
                    heard.lock().expect("a list").push(path);
                    let bytes = found.unwrap_or_else(|| answer("404 Not Found", b""));
                    // Whoever reads may stop early.
                    let _ = socket.write_all(&bytes).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        let releases = Self {
            runtime,
            base: Url::parse(&format!("https://localhost:{port}/")).expect("an address"),
            root: certificate.root,
            answers,
            asked,
            home: tempfile::tempdir().expect("a folder"),
        };
        releases.publish(&package(VERSION));
        releases
    }

    fn answer(&self, path: &str, bytes: Vec<u8>) {
        let mut answers = self.answers.lock().expect("answers");
        answers.insert(format!("/v{VERSION}/{path}"), bytes);
    }

    /// `archive` as the download of [`VERSION`], with its sum.
    fn publish(&self, archive: &[u8]) {
        let (sum, name) = (sum(archive), LINUX.archive);
        let sums = format!(
            "{}  talia-linux-x64.tar.gz\n{sum}  {name}\n",
            "0".repeat(64)
        );
        self.answer("SHA256SUMS", answer("200 OK", sums.as_bytes()));
        self.answer(name, answer("200 OK", archive));
    }

    fn app(&self) -> PathBuf {
        self.home.path().join("talia-desktop")
    }

    fn source(&self) -> Source {
        Source::of_a_test(self.base.clone(), Trust::also(self.root.clone()), LARGEST)
    }

    fn fetch_from(&self, source: &Source, version: &str) -> Result<Ready, Failure> {
        let folder = Folder::take(&self.app())?;
        let (never, mut heard) = (AtomicBool::new(false), Vec::new());
        let versions = (THIS, version);
        let done = fetch(source, LINUX, &folder, versions, &never, &mut |percent| {
            heard.push(percent);
        });
        assert_eq!(folder.next().exists(), done.is_ok());
        assert_eq!(folder.download().exists(), done.is_ok());
        if done.is_ok() {
            assert!(heard.is_empty() || heard.last() == Some(&100.0));
        }
        done
    }

    fn fetch(&self) -> Result<Ready, Failure> {
        self.fetch_from(&self.source(), VERSION)
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().expect("a list"))
    }
}

#[test]
fn a_newer_version_is_fetched_checked_and_lies_ready() {
    let releases = Releases::new();
    let ready = releases.fetch().expect("an update");
    assert_eq!(ready.version, VERSION);
    let folder = Folder::take(&releases.app()).expect("the folder");
    let program = folder.next().join(LINUX.top).join(LINUX.app);
    assert!(
        std::fs::read_to_string(program)
            .expect("a program")
            .starts_with("#!/bin/sh")
    );
    drop(folder);
    assert_eq!(releases.asked().len(), 2);
    // What is there already is compared again and not fetched again.
    assert_eq!(releases.fetch(), Ok(ready.clone()));
    assert_eq!(releases.asked(), [format!("/v{VERSION}/SHA256SUMS")]);
    // Unless it is not the same any more.
    let folder = Folder::take(&releases.app()).expect("the folder");
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(folder.download());
    file.as_mut()
        .expect("the download")
        .write_all(b"more")
        .expect("written");
    drop(folder);
    assert_eq!(releases.fetch(), Ok(ready));
    assert_eq!(releases.asked().len(), 2);
}

#[test]
fn the_download_has_to_be_the_one_line_of_the_sums() {
    let name = LINUX.archive;
    let releases = Releases::new();
    let good = sum(&package(VERSION));
    for (sums, why) in [
        (format!("{good}  other.tar.gz\n"), Failure::Sums(name)),
        (
            format!("{good}  {name}\n{good}  {name}\n"),
            Failure::Sums(name),
        ),
        (format!("{}  {name}\n", sum(b"other")), Failure::Sum),
        (String::new(), Failure::Sums(name)),
    ] {
        releases.answer("SHA256SUMS", answer("200 OK", sums.as_bytes()));
        assert_eq!(releases.fetch(), Err(why), "{sums}");
    }
    releases.answer("SHA256SUMS", answer("404 Not Found", b""));
    assert_eq!(releases.fetch(), Err(Failure::Status(404)));
}

/// While the files of the servers are added to a release, GitHub has no `SHA256SUMS` for a moment.
#[test]
fn sums_that_are_being_replaced_are_asked_for_again() {
    let releases = Releases::new();
    let path = format!("/v{VERSION}/SHA256SUMS");
    let good = { releases.answers.lock().expect("answers") }.remove(&path);
    let (answers, asked) = (Arc::clone(&releases.answers), Arc::clone(&releases.asked));
    let publisher = std::thread::spawn(move || {
        while asked.lock().expect("a list").is_empty() {
            std::thread::yield_now();
        }
        let good = good.expect("the sums");
        answers.lock().expect("answers").insert(path, good);
    });
    assert!(releases.fetch().is_ok());
    publisher.join().expect("published");
    assert!(releases.asked().len() > 2);
}

#[test]
fn a_cut_a_too_large_and_an_endless_download_are_deleted() {
    let releases = Releases::new();
    let mut cut = answer("200 OK", &package(VERSION));
    cut.truncate(cut.len() - 1);
    releases.answer(LINUX.archive, cut);
    assert_eq!(releases.fetch(), Err(Failure::Cut));

    let large = vec![0; usize::try_from(LARGEST).expect("a size") + 1];
    releases.publish(&large);
    assert_eq!(releases.fetch(), Err(Failure::TooLarge));
    // The same without saying so before.
    let head = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_vec();
    releases.answer(LINUX.archive, [head, large].concat());
    assert_eq!(releases.fetch(), Err(Failure::TooLarge));
    // The sums have a limit of their own.
    let sums = vec![b'\n'; 65 << 10];
    releases.answer("SHA256SUMS", answer("200 OK", &sums));
    assert_eq!(releases.fetch(), Err(Failure::TooLarge));
}

#[test]
fn a_redirect_is_followed_over_https_only_and_to_allowed_servers_only() {
    let releases = Releases::new();
    let name = LINUX.archive;
    let to = |place: &str| answer(&format!("302 Found\r\nlocation: {place}"), b"");
    releases.answer("elsewhere", answer("200 OK", &package(VERSION)));
    releases.answer(name, to("elsewhere"));
    assert!(releases.fetch().is_ok());
    let folder = Folder::take(&releases.app()).expect("the folder");
    folder.clear().expect("cleared");
    drop(folder);

    // A plain server that would give the right file, in the same name.
    let plain = releases.runtime.block_on(TcpListener::bind("127.0.0.1:0"));
    let plain = plain.expect("a port");
    let port = plain.local_addr().expect("an address").port();
    let called = Arc::new(AtomicBool::new(false));
    let noted = Arc::clone(&called);
    releases.runtime.spawn(async move {
        while let Ok((mut socket, _)) = plain.accept().await {
            noted.store(true, Ordering::SeqCst);
            let _ = socket.write_all(&answer("200 OK", &package(VERSION))).await;
        }
    });
    let port_here = releases.base.port().expect("a port");
    for place in [
        format!("http://localhost:{port}/x"),
        format!("https://127.0.0.1:{port_here}/v{VERSION}/elsewhere"),
        "file:///etc/passwd".to_owned(),
    ] {
        releases.answer(name, to(&place));
        assert_eq!(releases.fetch(), Err(Failure::Address), "{place}");
    }
    // Nor does it begin without: neither the address nor the certificate is taken on trust.
    let plain = Url::parse(&format!("http://localhost:{port}/")).expect("an address");
    let source = Source::of_a_test(plain, Trust::default(), LARGEST);
    assert_eq!(releases.fetch_from(&source, VERSION), Err(Failure::Address));
    assert!(!called.load(Ordering::SeqCst));
    let source = Source::of_a_test(releases.base.clone(), Trust::default(), LARGEST);
    assert_eq!(
        releases.fetch_from(&source, VERSION),
        Err(Failure::Unreachable)
    );
    // Nor in a circle.
    releases.answer(name, to(name));
    assert_eq!(releases.fetch(), Err(Failure::Address));
}

#[test]
fn never_the_same_or_an_older_version_whatever_the_release_says() {
    let releases = Releases::new();
    for version in [THIS, "0.0.9", "0.1.0-rc.1", "../0.2.0", ""] {
        let refused = releases.fetch_from(&releases.source(), version);
        assert_eq!(refused, Err(Failure::NotNewer(version.to_owned())));
    }
    assert!(releases.asked().is_empty());
    // A release that holds another version than its name says.
    for inside in [THIS, "0.3.0"] {
        releases.publish(&package(inside));
        assert_eq!(releases.fetch(), Err(Failure::Version(VERSION.to_owned())));
    }
}

#[test]
fn what_is_no_archive_of_talia_is_deleted() {
    let releases = Releases::new();
    releases.publish(b"no archive");
    assert!(matches!(releases.fetch(), Err(Failure::Archive(_))));
    let packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(packed);
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    let said = b"release 0.2.0\n";
    header.set_size(said.len() as u64);
    let path = format!("{}/VERSION", LINUX.top);
    tar.append_data(&mut header, path, &said[..])
        .expect("an entry");
    let without = tar.into_inner().and_then(|packed| packed.finish());
    releases.publish(&without.expect("an archive"));
    assert!(matches!(releases.fetch(), Err(Failure::Archive(_))));
}

#[test]
fn a_download_that_is_given_up_ends_and_leaves_nothing() {
    let releases = Releases::new();
    let folder = Folder::take(&releases.app()).expect("the folder");
    let stop = AtomicBool::new(true);
    let versions = (THIS, VERSION);
    let done = fetch(
        &releases.source(),
        LINUX,
        &folder,
        versions,
        &stop,
        &mut |_| {},
    );
    assert_eq!(done, Err(Failure::Stopped));
    assert!(!folder.download().exists() && !folder.next().exists());
}

/// Runs itself once more with a certificate in the environment that signs the test's server.
#[cfg(target_os = "linux")]
#[test]
fn no_variable_names_other_certificates_for_the_download() {
    const NAME: &str = "updater::no_variable_names_other_certificates_for_the_download";
    let from = |releases: &Releases, trust| {
        let source = Source::of_a_test(releases.base.clone(), trust, LARGEST);
        releases.fetch_from(&source, VERSION)
    };
    let releases = Releases::new();
    if let Ok(file) = std::env::var("SSL_CERT_FILE")
        && file.ends_with("made-by-the-test.pem")
    {
        std::fs::write(&file, pem(&releases.root)).expect("the certificate");
        assert_eq!(
            from(&releases, Trust::of_the_system()),
            Err(Failure::Unreachable)
        );
        // Everything else of the app does take it.
        assert!(from(&releases, Trust::default()).is_ok());
        println!("both were tried");
        return;
    }
    let done = std::process::Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", NAME, "--nocapture"])
        .env(
            "SSL_CERT_FILE",
            releases.home.path().join("made-by-the-test.pem"),
        )
        .output()
        .expect("it runs");
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(
        done.status.success() && said.contains("both were tried"),
        "{said}"
    );
}

#[cfg(target_os = "linux")]
fn pem(der: &[u8]) -> String {
    use base64::Engine as _;
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
}
