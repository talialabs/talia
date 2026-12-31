//! SECURITY: the download. HTTPS only, from the address built into this program and from where
//! GitHub sends it, which is a server of GitHub's; nothing that is asked, set or answered names
//! another one. The digest of `SHA256SUMS` is compared through the handle that is unpacked after.
//!
//! What this protects against: a broken or cut download, and whoever changed the file on its way or
//! where GitHub keeps it. What not: whoever can publish a release of talia. They write the file and
//! its line in `SHA256SUMS`. On a Mac the signature and Apple's notarization stand against that; on
//! Linux nothing does.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http_body_util::{BodyExt as _, Empty};
use hyper::body::{Body as _, Bytes, Incoming};
use hyper::{Request, Response, header};
use hyper_util::rt::TokioIo;
use url::Url;

use super::place::{Folder, failed};
use super::unpack::{self, LIMITS, Limits, Sum};
use super::{Failure, Package, Ready, versions};
use crate::proxy;
use crate::releases;
use crate::transport::{self, Trust};

/// A release's files are below this and its tag.
const DOWNLOADS: &str = "https://github.com/talialabs/talia/releases/download/";
pub(super) const CHECKSUMS: &str = "SHA256SUMS";
pub(super) const LARGEST_SUMS: u64 = 64 << 10;
/// Several times what a download has.
const LARGEST_DOWNLOAD: u64 = 512 << 20;
const MOST_HOPS: usize = 5;
/// For a connection with the head of its answer, and then for every piece of it.
const PATIENCE: Duration = Duration::from_secs(30);
/// When files are added to a release, `SHA256SUMS` is replaced: GitHub deletes the old one before it
/// has the new one, and for a moment there is none. It is asked for again so often, this far apart.
const AGAIN: u32 = 4;
const PAUSE: Duration = Duration::from_secs(3);

/// Where releases are fetched from: [`Source::github`] in every build for a person, and
/// [`Source::folder`] for what lies in a folder of versions.
#[derive(Clone)]
pub struct Source {
    base: Url,
    trust: Trust,
    /// Nothing is asked of the network then.
    folder: Option<PathBuf>,
    /// A test's own host beside none of GitHub's.
    #[cfg(any(test, feature = "testing"))]
    host: Option<String>,
    largest: u64,
    limits: Limits,
    patience: Duration,
    pause: Duration,
}

impl Source {
    /// # Panics
    /// Never: the address is a constant.
    #[must_use]
    pub fn github() -> Self {
        Self {
            base: Url::parse(DOWNLOADS).expect("an address"),
            // Nothing in the environment names other certificates for it.
            trust: Trust::of_the_system(),
            folder: None,
            #[cfg(any(test, feature = "testing"))]
            host: None,
            largest: LARGEST_DOWNLOAD,
            limits: LIMITS,
            patience: PATIENCE,
            pause: PAUSE,
        }
    }

    /// A folder of versions on this computer.
    #[must_use]
    pub fn folder(folder: PathBuf) -> Self {
        Self {
            folder: Some(folder),
            ..Self::github()
        }
    }

    /// A server of a test's own, with its certificate and the most a download may have.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn of_a_test(base: Url, trust: Trust, largest: u64) -> Self {
        Self {
            host: base.host_str().map(str::to_owned),
            base,
            trust,
            folder: None,
            largest,
            limits: LIMITS,
            patience: Duration::from_secs(5),
            pause: Duration::from_millis(20),
        }
    }

    /// Asked before every connection, the first and those after a redirect.
    fn allows(&self, url: &Url) -> bool {
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return false;
        }
        #[cfg(any(test, feature = "testing"))]
        if let Some(host) = &self.host {
            return url.host_str() == Some(host);
        }
        let host = url.host_str().unwrap_or_default();
        url.port_or_known_default() == Some(443)
            && (host == "github.com" || host.ends_with(".githubusercontent.com"))
    }
}

fn unreachable<E>(_: E) -> Failure {
    Failure::Unreachable
}

/// The answer to a `GET` at `url`, or where that leads. It tells nothing of whoever asks.
async fn get(source: &Source, mut url: Url) -> Result<Response<Incoming>, Failure> {
    for _ in 0..=MOST_HOPS {
        if !source.allows(&url) {
            return Err(Failure::Address);
        }
        let asked = async {
            let socket = transport::open(&url, &source.trust).await;
            let socket = socket.map_err(|error| match proxy::Fault::of(&error) {
                Some(_) => Failure::Proxy,
                None => Failure::Unreachable,
            })?;
            let made = hyper::client::conn::http1::handshake(TokioIo::new(socket)).await;
            let (mut sender, connection) = made.map_err(unreachable)?;
            tokio::spawn(connection);
            let request = Request::builder()
                .uri(&url[url::Position::BeforePath..url::Position::AfterQuery])
                .header(header::HOST, url.authority())
                .header(header::USER_AGENT, "talia")
                .header(header::ACCEPT, "application/octet-stream")
                .body(Empty::<Bytes>::new())
                .map_err(unreachable)?;
            sender.send_request(request).await.map_err(unreachable)
        };
        let answer = tokio::time::timeout(source.patience, asked).await;
        let answer = answer.map_err(|_| match source.trust.gave_up(&url) {
            Some(_) => Failure::Proxy,
            None => Failure::Silent,
        })??;
        let status = answer.status();
        if status.is_success() {
            return Ok(answer);
        }
        let refusal = Failure::Status(status.as_u16());
        if !status.is_redirection() {
            return Err(refusal);
        }
        let to = answer.headers().get(header::LOCATION);
        let to = to.and_then(|to| to.to_str().ok());
        url = to.and_then(|to| url.join(to).ok()).ok_or(refusal)?;
    }
    Err(Failure::Address)
}

/// Writes what is at `url` with `to`, up to `most` bytes.
async fn download(
    source: &Source,
    url: Url,
    most: u64,
    given_up: &AtomicBool,
    mut to: impl FnMut(&[u8], Option<f64>) -> io::Result<()>,
) -> Result<(), Failure> {
    let mut answer = get(source, url).await?;
    let said = answer.body().size_hint().exact();
    if said.is_some_and(|said| said > most) {
        return Err(Failure::TooLarge);
    }
    let mut all = 0;
    loop {
        if given_up.load(Ordering::SeqCst) {
            return Err(Failure::Stopped);
        }
        let piece = tokio::time::timeout(source.patience, answer.frame()).await;
        let Some(piece) = piece.map_err(|_| Failure::Silent)? else {
            break;
        };
        let piece = piece.map_err(|_| Failure::Cut)?;
        let Some(bytes) = piece.data_ref() else {
            continue;
        };
        all += bytes.len() as u64;
        if all > most {
            return Err(Failure::TooLarge);
        }
        #[expect(clippy::cast_precision_loss, reason = "a percentage")]
        let percent = said.map(|said| all as f64 * 100.0 / said.max(1) as f64);
        to(bytes, percent).map_err(|error| failed(&error))?;
    }
    match said {
        Some(said) if said != all => Err(Failure::Cut),
        _ => Ok(()),
    }
}

/// The digest of the one line for `name`.
pub(super) fn expected(sums: &[u8], name: &'static str) -> Result<Sum, Failure> {
    let wrong = || Failure::Sums(name);
    let sums = std::str::from_utf8(sums).map_err(|_| wrong())?;
    let mut named = sums.lines().filter_map(|line| {
        let (sum, file) = line.split_once([' ', '\t'])?;
        // A star before the name says that the file was read as bytes.
        let file = file.trim();
        (file.strip_prefix('*').unwrap_or(file) == name).then_some(sum)
    });
    let (Some(sum), None) = (named.next(), named.next()) else {
        return Err(wrong());
    };
    unpack::from_hex(sum).ok_or_else(wrong)
}

/// A download that was finished before, if it is there and is the one of `SHA256SUMS`.
pub(super) fn kept(path: &Path, wanted: &Sum) -> Option<File> {
    let no_link = rustix::fs::OFlags::NOFOLLOW.bits().cast_signed();
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(no_link)
        .open(path);
    let mut file = file.ok()?;
    (unpack::sum(&mut file).ok()? == *wanted).then_some(file)
}

async fn checksums(source: &Source, at: &Url, given_up: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let mut again = AGAIN;
    loop {
        let mut sums = Vec::new();
        let keep = |bytes: &[u8], _| {
            sums.extend_from_slice(bytes);
            Ok(())
        };
        match download(source, at.clone(), LARGEST_SUMS, given_up, keep).await {
            Err(Failure::Status(404)) if again > 0 && !given_up.load(Ordering::SeqCst) => {
                again -= 1;
                tokio::time::sleep(source.pause).await;
            }
            done => return done.map(|()| sums),
        }
    }
}

async fn archive(
    source: &Source,
    package: Package,
    folder: &Folder,
    version: &str,
    given_up: &AtomicBool,
    heard: &mut dyn FnMut(f64),
) -> Result<File, Failure> {
    let release = source
        .base
        .join(&format!("v{version}/"))
        .map_err(unreachable)?;
    let at = |name: &str| release.join(name).map_err(unreachable);
    let sums = checksums(source, &at(CHECKSUMS)?, given_up).await?;
    let wanted = expected(&sums, package.archive)?;

    let path = folder.download();
    if let Some(file) = kept(&path, &wanted) {
        return Ok(file);
    }
    super::place::remove(&path).map_err(|error| failed(&error))?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| failed(&error))?;
    let write = |bytes: &[u8], percent: Option<f64>| {
        file.write_all(bytes)?;
        percent.into_iter().for_each(&mut *heard);
        Ok(())
    };
    let from = at(package.archive)?;
    download(source, from, source.largest, given_up, write).await?;
    if unpack::sum(&mut file).map_err(|error| failed(&error))? != wanted {
        return Err(Failure::Sum);
    }
    Ok(file)
}

/// The version that the unpacked folder names, once.
pub(super) fn version_of(top: &Path) -> Option<String> {
    let text = std::fs::read_to_string(top.join("VERSION")).ok()?;
    let mut named = text
        .lines()
        .filter_map(|line| line.strip_prefix("release "));
    match (named.next(), named.next()) {
        (Some(version), None) => Some(version.to_owned()),
        _ => None,
    }
}

/// Fetches `version` for a program that is `this`, checks it and unpacks it into `folder`. Takes
/// minutes: for a thread that may wait. `heard` is told the percentage. When `given_up` is set it
/// ends soon.
///
/// # Errors
/// When anything is not as it has to be. Nothing of it is kept then.
pub fn fetch(
    source: &Source,
    package: Package,
    folder: &Folder,
    (this, version): (&str, &str),
    given_up: &AtomicBool,
    heard: &mut dyn FnMut(f64),
) -> Result<Ready, Failure> {
    let fetched = fetch_into(source, package, folder, (this, version), given_up, heard);
    if fetched.is_err() {
        // What cannot be deleted is not used: every way to it checks it again.
        let _ = folder.clear();
    }
    fetched
}

fn fetch_into(
    source: &Source,
    package: Package,
    folder: &Folder,
    (this, version): (&str, &str),
    given_up: &AtomicBool,
    heard: &mut dyn FnMut(f64),
) -> Result<Ready, Failure> {
    // It is a part of the address too: nothing but the characters of a version gets there.
    if !releases::offered(this, version) {
        return Err(Failure::NotNewer(version.to_owned()));
    }
    let mut file = if let Some(from) = &source.folder {
        let largest = source.largest;
        versions::archive(from, largest, package, folder, version, given_up, heard)?
    } else {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(unreachable)?;
        let file = runtime.block_on(archive(source, package, folder, version, given_up, heard));
        // Dropping the runtime would wait for a name lookup that is still under way.
        runtime.shutdown_background();
        file?
    };

    let next = folder.next();
    super::place::remove(&next).map_err(|error| failed(&error))?;
    let unpacked = unpack::unpack(
        &mut file,
        package.archive,
        package.top,
        &next,
        source.limits,
    );
    // What the system refuses is about the folder, everything else about the archive.
    let seal = unpacked.map_err(|error| match error.raw_os_error() {
        None => Failure::Archive(error.to_string()),
        Some(_) => failed(&error),
    })?;
    let top = next.join(package.top);
    if version_of(&top).as_deref() != Some(version) {
        return Err(Failure::Version(version.to_owned()));
    }
    if !top.join(package.app).exists() {
        return Err(Failure::Archive(format!("it holds no {}", package.app)));
    }
    Ok(Ready {
        version: version.to_owned(),
        seal,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_and_only_servers_of_githubs() {
        let source = Source::github();
        assert!(source.trust.is_of_the_system());
        let allows = |url: &str| source.allows(&Url::parse(url).unwrap());
        assert!(allows(DOWNLOADS));
        assert!(allows(
            "https://release-assets.githubusercontent.com/x?sig=1"
        ));
        for other in [
            "http://github.com/talialabs/talia/releases/download/v1.0.0/x",
            "http://release-assets.githubusercontent.com/x",
            "https://github.com.example.org/x",
            "https://github.com:8443/x",
            "https://somebody@github.com/x",
            "https://examplegithubusercontent.com/x",
            "https://example.org/x",
            "file:///etc/passwd",
        ] {
            assert!(!allows(other), "{other}");
        }
    }

    /// The second is still asked when the time is over.
    #[tokio::test(start_paused = true)]
    async fn a_silent_proxy_is_not_githubs_silence() {
        let trust = proxy::Proxies::of_silent_ones(2);
        let url = Url::parse("https://downloads.example.org/x").expect("an address");
        trust.lead("downloads.example.org", &[([192, 0, 2, 7], 443).into()]);
        let source = Source::of_a_test(url.clone(), trust, 1);
        assert_eq!(get(&source, url).await.err(), Some(Failure::Proxy));
    }

    #[test]
    fn one_line_of_the_sums_names_the_download() {
        let name = "talia.tar.gz";
        let (one, two) = ("ab".repeat(32), "cd".repeat(32));
        let said = |sums: String| expected(sums.as_bytes(), name);
        assert_eq!(
            said(format!("{two}  other.zip\n{one}  {name}\n")),
            Ok([0xab; 32])
        );
        assert_eq!(said(format!("{one} *{name}\n")), Ok([0xab; 32]));
        for wrong in [
            String::new(),
            format!("{one}  other.zip\n"),
            format!("{one}  {name}\n{two}  {name}\n"),
            format!("{one}  {name}\n{one}  {name}\n"),
            format!("{}  {name}\n", &one[2..]),
            format!("{}é  {name}\n", &one[2..]),
            format!("  {name}\n"),
        ] {
            assert_eq!(said(wrong.clone()), Err(Failure::Sums(name)), "{wrong}");
        }
    }
}
