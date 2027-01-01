//! Whether talia has a newer release than this program, and the page to get it from. Nothing is
//! downloaded and nothing is started from here: whoever uses the app does that in their browser.
//! The request says nothing about them, and nothing of the answer is trusted.

use std::io::{self, Read as _};
use std::path::Path;

use hyper::{HeaderMap, StatusCode};
use serde::Deserialize;
use url::Url;

use crate::http::HttpError;
use crate::internet::Witness;
use crate::store::Store;
use crate::transport::Trust;

/// Where the releases are listed. `releases/latest` leaves out pre-releases, which every version
/// with a suffix is, so the list is read.
pub const LIST: &str = "https://api.github.com/repos/talialabs/talia/releases?per_page=30";
/// The page of one release is this and its tag. It is made here from a version that was checked:
/// no address out of an answer is ever opened.
const PAGES: &str = "https://github.com/talialabs/talia/releases/tag/";

/// The download of this app for this computer, by the name the release gives it.
pub const DOWNLOAD: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("talia-mac-app-arm64.zip")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("talia-desktop-linux-x64.tar.gz")
} else {
    None
};

/// Thirty releases with their files are about half a megabyte.
const LARGEST_LIST: usize = 4 * 1024 * 1024;
const LARGEST_NOTES: usize = 16 * 1024;
const LONGEST_VERSION: usize = 64;
const LARGEST_NAMED: u64 = 64 * 1024;

/// A release that is newer than this program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    pub version: String,
    pub page: String,
    /// What its authors say of it, in Markdown. Cut where it is very long.
    pub notes: String,
    /// The folder on this computer it lies in. Such a version has no page.
    pub folder: Option<std::path::PathBuf>,
}

/// Why it could not be looked. Holds nothing that was answered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LookError {
    #[error("GitHub cannot be reached.")]
    Unreachable,
    #[error("GitHub did not answer in time.")]
    Silent,
    #[error("The proxy that is set on this computer does not lead to GitHub.")]
    Proxy,
    #[error("GitHub answered with {0}.")]
    Status(u16),
    #[error("GitHub takes no more requests from this network for now. Try again later.")]
    TooMany(Wait),
    #[error("GitHub's answer cannot be read.")]
    Unreadable,
}

/// How long GitHub wants no more requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// So many seconds.
    For(i64),
    /// Until this second of the clock on the wall.
    Until(i64),
    Unsaid,
}

/// Whether this refuses because there were too many requests from this address, as GitHub says it:
/// <https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api>.
fn too_many(status: StatusCode, headers: &HeaderMap) -> Option<Wait> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<i64>().ok();
    let wait = number("retry-after").map(Wait::For);
    let is_used_up = number("x-ratelimit-remaining") == Some(0);
    let until = { number("x-ratelimit-reset").filter(|_| is_used_up) }.map(Wait::Until);
    let refuses = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => is_used_up || wait.is_some(),
        _ => false,
    };
    refuses.then(|| wait.or(until).unwrap_or(Wait::Unsaid))
}

#[derive(Deserialize)]
struct Listed {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

/// One dot-separated part of what follows a `-`. A number is before a word, as `SemVer` has it.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Number(u64),
    Word(&'a str),
}

/// What versions order by: the numbers, whether there is no suffix, and the suffix.
type Version<'a> = ([u64; 3], bool, Vec<Part<'a>>);

/// `X.Y.Z`, or with a `-suffix`, as something that orders: a version without suffix is after the
/// same one with it.
fn version(text: &str) -> Option<Version<'_>> {
    if text.len() > LONGEST_VERSION {
        return None;
    }
    let (numbers, suffix) = match text.split_once('-') {
        Some((numbers, suffix)) => (numbers, Some(suffix)),
        None => (text, None),
    };
    let number = |part: &str| {
        // As SemVer has it: `01` is no number.
        let digits = part.bytes().all(|byte| byte.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        digits.then(|| part.parse::<u64>().ok()).flatten()
    };
    let mut numbers = numbers.split('.').map(number);
    let core = [numbers.next()??, numbers.next()??, numbers.next()??];
    if numbers.next().is_some() {
        return None;
    }
    let parts = suffix.map_or(Some(Vec::new()), |suffix| {
        let parts = suffix.split('.').map(|part| {
            let word = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric());
            let digits = part.bytes().all(|byte| byte.is_ascii_digit());
            match number(part) {
                Some(number) => Some(Part::Number(number)),
                None => (word && !digits).then_some(Part::Word(part)),
            }
        });
        parts.collect()
    })?;
    Some((core, suffix.is_none(), parts))
}

/// Whether `text` can be the version of a release.
#[must_use]
pub fn is_version(text: &str) -> bool {
    version(text).is_some()
}

/// Whether `one` comes after `other`, both versions.
#[must_use]
pub fn is_later(one: &str, other: &str) -> bool {
    version(one).is_some_and(|one| version(other).is_some_and(|other| one > other))
}

/// `1.2.3-nightly.20261223.1`: such versions are a channel of their own, as upstream's.
fn is_nightly(version: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    version
        .split_once("-nightly.")
        .and_then(|(_, rest)| rest.split_once('.'))
        .is_some_and(|(day, number)| day.len() == 8 && digits(day) && digits(number))
}

/// Whether a program that is `this` may become `other`: a later version of the same channel, never
/// the same or an older one. A version with a suffix is offered only to a program that has one
/// itself, and a nightly only to a nightly, which is offered nothing else.
#[must_use]
pub fn offered(this: &str, other: &str) -> bool {
    let same_channel = is_nightly(this) == is_nightly(other);
    match (version(this), version(other)) {
        (Some(this), Some(other)) => same_channel && other > this && (!this.1 || other.1),
        _ => false,
    }
}

/// The newest release in `list` that is offered to `this` and has `download`.
///
/// # Errors
/// When `list` is no list of releases.
pub fn newer(this: &str, list: &[u8], download: &str) -> Result<Option<Newer>, LookError> {
    let listed: Vec<Listed> = serde_json::from_slice(list).map_err(|_| LookError::Unreadable)?;
    let found = listed
        .iter()
        .filter(|release| !release.draft)
        .filter(|release| release.assets.iter().any(|asset| asset.name == download))
        .filter_map(|release| {
            let tag = release.tag_name.strip_prefix('v')?;
            Some((version(tag)?, tag, release))
        })
        .filter(|(_, tag, _)| offered(this, tag))
        .max_by(|one, other| one.0.cmp(&other.0));
    Ok(found.map(|(_, tag, release)| {
        let notes = release.body.as_deref().unwrap_or_default();
        Newer {
            version: tag.to_owned(),
            page: format!("{PAGES}v{tag}"),
            notes: notes[..notes.floor_char_boundary(LARGEST_NOTES)].to_owned(),
            folder: None,
        }
    }))
}

/// Asks `list` once and answers what is newer than `this`. Takes a while: for a thread that may
/// wait.
///
/// # Errors
/// When there is no answer that can be read.
pub fn look(list: &str, this: &str, download: &str) -> Result<Option<Newer>, LookError> {
    let url = Url::parse(list).map_err(|_| LookError::Unreachable)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| LookError::Unreachable)?;
    let trust = Trust::default().asking(Some(Witness::Releases));
    let answer = runtime.block_on(crate::http::public(&url, &trust, "talia", LARGEST_LIST));
    // Dropping the runtime would wait for a name lookup that is still under way.
    runtime.shutdown_background();
    let answer = answer.map_err(|error| match error {
        HttpError::Silent => LookError::Silent,
        HttpError::Proxy(_) => LookError::Proxy,
        HttpError::Unreadable(_) => LookError::Unreadable,
        _ => LookError::Unreachable,
    })?;
    let status = answer.status();
    if let Some(wait) = too_many(status, answer.headers()) {
        return Err(LookError::TooMany(wait));
    }
    if !status.is_success() {
        return Err(LookError::Status(status.as_u16()));
    }
    newer(this, answer.body(), download)
}

const DISMISSED: &str = "dismissed-release";

impl Store {
    /// The version whose notice the user put away.
    #[must_use]
    pub fn dismissed_release(&self) -> Option<String> {
        std::fs::read_to_string(self.folder().join(DISMISSED)).ok()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn dismiss_release(&self, version: &str) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        self.put_file(DISMISSED, version.as_bytes())
    }
}

/// Of which commits this program was made, when its two halves are of different ones: "app
/// 1a2b3c4, server 5d6e7f8". `program` is the file that runs; what made the version wrote it
/// beside it (`VERSION`) or into the bundle around it (`Info.plist`).
#[must_use]
pub fn halves(program: &Path) -> Option<String> {
    let beside = program.parent()?;
    let read = |file: &Path| {
        let mut text = String::new();
        let file = std::fs::File::open(file).ok()?;
        let read = file.take(LARGEST_NAMED).read_to_string(&mut text);
        read.is_ok().then_some(text)
    };
    let (app, server) = if cfg!(target_os = "macos") {
        let text = read(&beside.parent()?.join("Info.plist"))?;
        (
            in_plist(&text, "TaliaCommit")?,
            in_plist(&text, "TaliaServerCommit")?,
        )
    } else {
        let text = read(&beside.join("VERSION"))?;
        (named(&text, "talia ")?, named(&text, "server ")?)
    };
    differing(&app, &server)
}

fn named(text: &str, name: &str) -> Option<String> {
    { text.lines() }.find_map(|line| Some(line.strip_prefix(name)?.trim().to_owned()))
}

fn in_plist(text: &str, key: &str) -> Option<String> {
    let (_, after) = text.split_once(&format!("<key>{key}</key>"))?;
    let (value, _) = { after.trim_start().strip_prefix("<string>")? }.split_once("</string>")?;
    Some(value.trim().to_owned())
}

fn differing(app: &str, server: &str) -> Option<String> {
    let short = |commit: &str| {
        let is = commit.len() >= 7 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
        is.then(|| commit[..7].to_owned())
    };
    let (app, server) = (short(app)?, short(server)?);
    (app != server).then(|| format!("app {app}, server {server}"))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};

    use super::*;

    const ASSET: &str = "app.zip";

    #[test]
    fn two_halves_are_named_when_they_differ() {
        let (one, other) = ("1a2b3c4d5e6f", "5d6e7f8091a2");
        let said = Some("app 1a2b3c4, server 5d6e7f8".to_owned());
        assert_eq!(differing(one, other), said);
        assert_eq!(differing(one, one), None);
        assert_eq!(differing(one, "éééééé"), None);
        let file = format!("talia {one}\nserver {other}\nrelease 0.1.0\n");
        assert_eq!(named(&file, "talia ").as_deref(), Some(one));
        assert_eq!(named(&file, "server ").as_deref(), Some(other));
        let plist = format!(
            "<dict>\n<key>TaliaCommit</key>\n\t<string>{one}</string><key>TaliaServerCommit</key>\
             <string>{other}</string></dict>"
        );
        assert_eq!(in_plist(&plist, "TaliaCommit").as_deref(), Some(one));
        assert_eq!(
            in_plist(&plist, "TaliaServerCommit").as_deref(),
            Some(other)
        );
        assert_eq!(in_plist(&plist, "Another"), None);

        let folder = tempfile::tempdir().expect("a folder");
        let bundle = folder.path().join("Contents");
        std::fs::create_dir_all(bundle.join("MacOS")).expect("a folder");
        std::fs::write(bundle.join("Info.plist"), plist).expect("written");
        std::fs::write(bundle.join("MacOS/VERSION"), file).expect("written");
        assert_eq!(halves(&bundle.join("MacOS/talia-native")), said);
        assert_eq!(halves(folder.path()), None);
    }

    #[test]
    fn a_refusal_for_too_many_requests_says_how_long() {
        let said = |status: u16, headers: &[(&'static str, &str)]| {
            let headers = headers.iter().map(|(name, value)| {
                let name = hyper::header::HeaderName::from_static(name);
                (name, value.parse().unwrap())
            });
            let status = StatusCode::from_u16(status).unwrap();
            too_many(status, &headers.collect())
        };
        let (left, reset) = ("x-ratelimit-remaining", "x-ratelimit-reset");
        let used_up = [(left, "0"), (reset, "1700")];
        assert_eq!(said(403, &used_up), Some(Wait::Until(1700)));
        assert_eq!(said(429, &used_up), Some(Wait::Until(1700)));
        assert_eq!(said(403, &[("retry-after", "90")]), Some(Wait::For(90)));
        assert_eq!(
            said(429, &[(left, "7"), (reset, "1700")]),
            Some(Wait::Unsaid)
        );
        // Forbidden for another reason, and the last request that was answered.
        assert_eq!(said(403, &[(left, "7"), (reset, "1700")]), None);
        assert_eq!(said(200, &used_up), None);
    }

    fn list(releases: &[(&str, bool, &str)]) -> Vec<u8> {
        let releases: Vec<_> = releases
            .iter()
            .map(|(tag, draft, asset)| {
                serde_json::json!({
                    "tag_name": tag,
                    "draft": draft,
                    "prerelease": true,
                    "html_url": "https://elsewhere.example/",
                    "body": format!("Notes of {tag}"),
                    "assets": [{ "name": asset }],
                })
            })
            .collect();
        serde_json::to_vec(&releases).unwrap()
    }

    fn found(this: &str, releases: &[(&str, bool, &str)]) -> Option<String> {
        let found = newer(this, &list(releases), ASSET).unwrap();
        found.map(|release| release.version)
    }

    /// A stand-in for the list: gives `answer` to one request and keeps what was asked.
    fn serve(answer: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut asked = Vec::new();
            for line in BufReader::new(&socket).lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                asked.push(line);
            }
            // Whoever reads may stop early.
            let _ = socket.write_all(&answer);
            asked
        });
        (format!("http://{address}/list?n=1"), server)
    }

    fn answer(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        [head.as_bytes(), body].concat()
    }

    #[test]
    fn the_newest_release_after_this_one_is_offered() {
        let releases = [
            ("v0.2.0", false, ASSET),
            ("v0.10.0", false, ASSET),
            ("v0.3.0", false, ASSET),
        ];
        assert_eq!(found("0.2.0", &releases).as_deref(), Some("0.10.0"));
        assert_eq!(found("0.10.0", &releases), None);
        assert_eq!(found("1.0.0", &releases), None);
    }

    #[test]
    fn a_draft_a_release_without_this_download_and_other_tags_are_not_offered() {
        let releases = [
            ("v0.3.0", true, ASSET),
            ("v0.4.0", false, "server.tar.gz"),
            ("nightly", false, ASSET),
            ("v0.5", false, ASSET),
            ("v0.6.0.1", false, ASSET),
            ("v0.7.0-", false, ASSET),
            ("v+1.0.0", false, ASSET),
            ("v1.0.0/../../x", false, ASSET),
            ("v1.0.0-a?b", false, ASSET),
        ];
        assert_eq!(found("0.2.0", &releases), None);
    }

    #[test]
    fn a_trial_version_is_offered_only_to_a_trial_version() {
        let releases = [("v0.3.0-rc.2", false, ASSET)];
        assert_eq!(found("0.2.0", &releases), None);
        assert_eq!(
            found("0.3.0-rc.1", &releases).as_deref(),
            Some("0.3.0-rc.2")
        );
        assert_eq!(found("0.3.0-rc.10", &releases), None);
        assert_eq!(found("0.3.0", &releases), None);
        let whole = [("v0.3.0", false, ASSET)];
        assert_eq!(found("0.3.0-rc.2", &whole).as_deref(), Some("0.3.0"));
    }

    /// Until rehearsal.N the versions of talia had a suffix; 0.2.0 is the first without.
    #[test]
    fn a_rehearsal_goes_to_the_whole_version_and_never_back() {
        let list = |tags: &[&'static str]| -> Vec<(&str, bool, &str)> {
            tags.iter().map(|tag| (*tag, false, ASSET)).collect()
        };
        let all = list(&[
            "v0.2.0",
            "v0.1.0-rehearsal.999",
            "v0.1.0-rehearsal.89",
            "v0.1.0-rehearsal.88",
        ]);
        for this in ["65", "88", "89", "999"] {
            let this = format!("0.1.0-rehearsal.{this}");
            assert_eq!(found(&this, &all).as_deref(), Some("0.2.0"), "{this}");
        }
        for this in ["0.2.0", "0.2.1", "0.3.0"] {
            assert_eq!(found(this, &all), None, "{this}");
        }
        let next = list(&["v0.2.9", "v0.2.10", "v0.2.1", "v0.1.0-rehearsal.999"]);
        for this in ["0.1.0-rehearsal.88", "0.2.0", "0.2.9"] {
            assert_eq!(found(this, &next).as_deref(), Some("0.2.10"), "{this}");
        }
        assert_eq!(found("0.2.10", &next), None);
    }

    #[test]
    fn what_is_no_name_of_a_version_is_refused() {
        for good in [
            "0.2.0",
            "0.2.10",
            "10.0.0",
            "0.1.0-rehearsal.88",
            "0.1.0-rehearsal.0",
            "0.3.0-beta.1",
            "0.3.0-0a",
        ] {
            assert!(is_version(good), "{good}");
        }
        for bad in [
            "",
            "0.2",
            "0.2.",
            "0.2.1-",
            "00.2.1",
            "0.02.1",
            "0.2.01",
            "0.2.1.4",
            "0.2.1-rehearsal.01",
            "0.2.1-rehearsal.",
            "0.2.1-a..b",
            "v0.2.1",
            "0.2.1 ",
            "0.2.-1",
            "0.2.99999999999999999999",
            "0.2.1-99999999999999999999",
        ] {
            assert!(!is_version(bad), "{bad}");
            assert!(!offered("0.1.0", bad) && !offered(bad, "0.3.0"), "{bad}");
        }
    }

    #[test]
    fn nightlies_are_offered_to_nightlies_alone() {
        let releases = [
            ("v0.3.0-nightly.20261223.2", false, ASSET),
            ("v0.2.9", false, ASSET),
            ("v0.4.0", false, ASSET),
        ];
        let nightly = "0.3.0-nightly.20261223.1";
        let next = Some("0.3.0-nightly.20261223.2");
        assert_eq!(found(nightly, &releases).as_deref(), next);
        assert_eq!(found("0.3.0-rc.1", &releases).as_deref(), Some("0.4.0"));
        assert_eq!(found("0.3.0-alpha.1", &releases[..1]), None);
        assert!(!offered("0.3.0", "0.3.0") && !offered("0.3.0", "0.2.0"));
        assert!(!offered("", "0.3.0") && !offered("0.1.0", "later"));
    }

    #[test]
    fn a_version_between_two_trial_versions_has_their_number_and_one_more() {
        let named = |last: &str| format!("0.1.0-rehearsal.{last}");
        let goes = |this: &str, other: &str| offered(&named(this), &named(other));
        assert!(goes("11", "11.4") && goes("11.4", "11.5") && goes("11.4", "12"));
        assert!(goes("11.9", "11.10"));
        assert!(!goes("11.5", "11.4") && !goes("11.4", "11") && !goes("12", "11.4"));
    }

    #[test]
    fn the_page_is_made_here_and_long_notes_are_cut() {
        let releases = [serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://elsewhere.example/",
            "body": "é".repeat(LARGEST_NOTES),
            "assets": [{ "name": ASSET }],
        })];
        let releases = serde_json::to_vec(&releases).unwrap();
        let release = newer("0.1.0", &releases, ASSET).unwrap().unwrap();
        assert_eq!(
            release.page,
            "https://github.com/talialabs/talia/releases/tag/v0.2.0"
        );
        assert_eq!(release.notes.len(), LARGEST_NOTES);
    }

    #[test]
    fn what_is_no_list_is_said_to_be_unreadable() {
        let answer = newer("0.1.0", b"{\"message\":\"rate limit\"}", ASSET);
        assert_eq!(answer, Err(LookError::Unreadable));
    }

    #[test]
    fn the_request_says_nothing_but_the_name_of_the_program() {
        let body = list(&[("v0.2.0", false, ASSET)]);
        let (at, server) = serve(answer("200 OK", &body));
        let release = look(&at, "0.1.0", ASSET).unwrap().unwrap();
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.notes, "Notes of v0.2.0");
        let address = Url::parse(&at).unwrap().authority().to_owned();
        assert_eq!(
            server.join().unwrap(),
            [
                "GET /list?n=1 HTTP/1.1".to_owned(),
                format!("host: {address}"),
                "user-agent: talia".to_owned(),
                "accept: application/json".to_owned(),
            ]
        );
    }

    #[test]
    fn a_refusal_a_huge_answer_and_nobody_there_are_failures() {
        let (at, _server) = serve(answer("403 Forbidden", b"[]"));
        assert_eq!(look(&at, "0.1.0", ASSET), Err(LookError::Status(403)));
        let (at, _server) = serve(answer("200 OK", &vec![b' '; LARGEST_LIST + 1]));
        assert_eq!(look(&at, "0.1.0", ASSET), Err(LookError::Unreadable));
        // A port that was just given back.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}/", gone.local_addr().unwrap());
        drop(gone);
        assert_eq!(look(&at, "0.1.0", ASSET), Err(LookError::Unreachable));
    }

    #[test]
    fn a_dismissed_version_is_kept() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        assert_eq!(store.dismissed_release(), None);
        store.dismiss_release("0.2.0").unwrap();
        assert_eq!(store.dismissed_release().as_deref(), Some("0.2.0"));
    }
}
