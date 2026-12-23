//! Opening from outside: what a start of the app was given, what may be opened because of it, and
//! ([`socket`]) the hand-over to the app that runs already.
//!
//! All of it is untrusted: only the forms read here lead anywhere, and they only show things. The
//! one change, adding a project for a folder, is for a folder of this machine and never for a link.

use std::ffi::OsString;
use std::net::UdpSocket;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use url::{Host, Url};

use crate::client::Call;
use crate::places::projects;

#[cfg(unix)]
pub mod socket;

/// No file and no link is longer.
pub const LONGEST: usize = 4096;
/// The address of the hosted web app, whose thread links open here too (`DEFAULT_HOSTED_APP_URL`).
const HOSTED: &str = "https://app.t3.codes";
/// First parts of a server's address that are not a thread (`NON_THREAD_SEGMENTS`).
const NOT_THREADS: [&str; 8] = [
    "api",
    "assets",
    "attachments",
    "draft",
    "mcp",
    "oauth",
    "projects",
    "settings",
];

/// What a start of the app was given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// A folder or a file of this machine by its whole path, or a link. None: only come forward.
    pub target: Option<String>,
    /// What lets the running window take focus (`XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`).
    pub activation: Option<String>,
}

/// What the program's arguments ask for, with relative paths taken from `folder`. Only the first
/// is opened. None: a start with options (pictures, scripts), which runs by itself.
pub fn request(
    arguments: impl IntoIterator<Item = OsString>,
    folder: Option<&Path>,
) -> Option<Request> {
    let mut target = None;
    for argument in arguments {
        let text = argument.to_string_lossy();
        // What an older macOS adds when the app is opened from its file manager.
        if text.starts_with("-psn_") || text.is_empty() {
            continue;
        }
        if text.starts_with('-') {
            return None;
        }
        target.get_or_insert_with(|| match folder {
            Some(folder) if !is_link(&text) => {
                resolved(folder, Path::new(&argument)).display().to_string()
            }
            _ => text.into_owned(),
        });
    }
    Some(Request {
        target,
        activation: None,
    })
}

/// `path.resolve`: without `.` and `..`, and without following links.
fn resolved(folder: &Path, path: &Path) -> PathBuf {
    let mut whole = PathBuf::new();
    for part in folder.join(path).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                whole.pop();
            }
            part => whole.push(part),
        }
    }
    whole
}

fn is_link(text: &str) -> bool {
    text.contains("://") || text.starts_with("t3-thread:")
}

/// What a target turns out to be.
#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A folder, to be opened as a project.
    Folder(String),
    /// A web page in a file.
    Page(String),
    Thread(ThreadLink),
}

impl Target {
    /// What a message about it calls it.
    #[must_use]
    pub fn noun(text: &str) -> &'static str {
        if is_link(text) {
            "link"
        } else if is_page(Path::new(text)) {
            "file"
        } else {
            "folder"
        }
    }
}

/// Reads a target. `origins`: the servers this app is paired with, whose addresses of threads are
/// links to them.
///
/// # Errors
/// Why nothing is opened, in words for the person.
pub fn target(text: &str, origins: &[String]) -> Result<Target, &'static str> {
    if text.len() > LONGEST || text.chars().any(char::is_control) {
        return Err("This is not a file or a link.");
    }
    if is_link(text) {
        let link = thread_link(text, origins).ok_or("This is not a link to a thread.")?;
        return Ok(Target::Thread(link));
    }
    let path = Path::new(text);
    if !path.is_absolute() {
        return Err("This is not the whole path of a file.");
    }
    let found = path
        .metadata()
        .map_err(|_| "There is no such file or folder.")?;
    if found.is_dir() {
        Ok(Target::Folder(projects::normalized(text).to_owned()))
    } else if found.is_file() && is_page(path) {
        Ok(Target::Page(text.to_owned()))
    } else {
        Err("Only a folder or a web page (.html) can be opened.")
    }
}

/// `isWebPageFile`.
fn is_page(path: &Path) -> bool {
    let extension = path.extension().and_then(|one| one.to_str());
    extension.is_some_and(|extension| {
        ["html", "htm", "xhtml", "xhtm"]
            .iter()
            .any(|page| extension.eq_ignore_ascii_case(page))
    })
}

/// A link to a thread (`parseThreadLinkHref`).
#[derive(Debug, PartialEq, Eq)]
pub struct ThreadLink {
    /// The server it is of. A first-version link names none.
    pub environment: Option<String>,
    /// The thread's id as written and, for a `t3-thread:` link, percent-decoded
    /// (`threadLinkCandidates`).
    pub threads: Vec<String>,
}

#[must_use]
pub fn thread_link(href: &str, origins: &[String]) -> Option<ThreadLink> {
    if let Some(path) = href
        .strip_prefix(HOSTED)
        .and_then(|rest| rest.strip_prefix("/threads/"))
    {
        return hosted(path);
    }
    let web = |scheme: &str| {
        href.get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    if !origins.is_empty() && (web("http:") || web("https:")) {
        return of_a_server(href, origins);
    }
    if let Some(thread) = href.strip_prefix("t3-thread://v1/") {
        return written(None, thread);
    }
    let (environment, thread) = href.strip_prefix("t3-thread://v2/")?.split_once('/')?;
    written(Some(id(environment)?), thread)
}

fn id(text: &str) -> Option<String> {
    Some(text.trim().to_owned()).filter(|id| !id.is_empty())
}

fn written(environment: Option<String>, thread: &str) -> Option<ThreadLink> {
    let written = id(thread)?;
    let decoded = percent_decoded(&written).and_then(|decoded| id(&decoded));
    let mut threads = vec![written];
    threads.extend(decoded.filter(|decoded| *decoded != threads[0]));
    Some(ThreadLink {
        environment,
        threads,
    })
}

fn of_a_server(href: &str, origins: &[String]) -> Option<ThreadLink> {
    let url = Url::parse(href).ok()?;
    let ours = origins
        .iter()
        .any(|origin| Url::parse(origin).is_ok_and(|one| one.origin() == url.origin()));
    let extra = |part: Option<&str>| part.is_some_and(|part| !part.is_empty());
    if !ours || extra(url.query()) || extra(url.fragment()) {
        return None;
    }
    if let Some(path) = url.path().strip_prefix("/threads/") {
        return hosted(path);
    }
    let path = url.path().strip_prefix('/')?;
    let first = path.split_once('/')?.0;
    (!NOT_THREADS.contains(&first)).then(|| hosted(path))?
}

/// `<environment>/<thread>`, both percent-encoded (`parseHostedThreadLinkPath`).
fn hosted(path: &str) -> Option<ThreadLink> {
    let segment = |part: &str| {
        let letters = part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_%-.".contains(&byte));
        if !letters || part.starts_with('.') || part.ends_with('.') {
            return None;
        }
        id(&percent_decoded(part)?)
    };
    let (environment, thread) = path.split_once('/')?;
    Some(ThreadLink {
        environment: Some(segment(environment)?),
        threads: vec![segment(thread)?],
    })
}

/// `decodeURIComponent`: none where it would throw.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    let hex = |byte: u8| char::from(byte).to_digit(16);
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let value = hex(bytes.next()?)? * 16 + hex(bytes.next()?)?;
            decoded.push(u8::try_from(value).ok()?);
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).ok()
}

/// Whether the server at this address runs on this machine, so that a path here is a path there:
/// a loopback address, or one of this machine's own.
#[must_use]
pub fn on_this_machine(origin: &str) -> bool {
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    // An address can be bound only where it is one's own.
    match url.host() {
        Some(Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(address)) => UdpSocket::bind((address, 0)).is_ok(),
        Some(Host::Ipv6(address)) => UdpSocket::bind((address, 0)).is_ok(),
        None => false,
    }
}

/// The system of this machine, as a server's configuration names its own
/// (`environment.platform.os`).
pub const SYSTEM: &str = if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(windows) {
    "windows"
} else {
    "linux"
};

/// `project.create` for a folder that is there, as the web app opens one from outside.
#[must_use]
pub fn add_folder(command: &str, project: &str, path: &str) -> Call {
    let mut call = projects::create(command, project, path);
    call.payload["createWorkspaceRootIfMissing"] = Value::Bool(false);
    call
}

/// `assets.createUrl` for a web page in a file of this machine.
#[must_use]
pub fn page(thread: &str, path: &str) -> Call {
    let resource = json!({"_tag": "media-file", "threadId": thread, "path": path});
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// The whole address of what `assets.createUrl` answered (`resolveAssetUrl`).
#[must_use]
pub fn page_address(origin: &str, answer: &Value) -> Option<String> {
    let relative = answer["relativeUrl"].as_str()?;
    if !relative.starts_with('/') || relative.starts_with("//") {
        return None;
    }
    Some(Url::parse(origin).ok()?.join(relative).ok()?.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(arguments: &[&str]) -> Option<Option<String>> {
        let arguments = arguments.iter().map(OsString::from);
        request(arguments, Some(Path::new("/home/keeper/work"))).map(|asked| asked.target)
    }

    #[test]
    fn a_start_asks_for_the_first_thing_it_is_given() {
        assert_eq!(asked(&[]), Some(None));
        assert_eq!(asked(&["-psn_0_1234"]), Some(None));
        assert_eq!(asked(&["--snap", "a.png"]), None);
        assert_eq!(asked(&["-h"]), None);
        let folder = |text: &str| Some(Some(text.to_owned()));
        assert_eq!(asked(&["."]), folder("/home/keeper/work"));
        assert_eq!(
            asked(&["../lamp/./a.html"]),
            folder("/home/keeper/lamp/a.html")
        );
        assert_eq!(asked(&["/srv/tower", "/srv/other"]), folder("/srv/tower"));
        assert_eq!(asked(&["t3-thread://v1/abc"]), folder("t3-thread://v1/abc"));
    }

    #[test]
    fn only_a_folder_a_web_page_or_a_link_is_opened() {
        let folder = tempfile::tempdir().expect("a folder");
        let page = folder.path().join("lamp.HTML");
        let other = folder.path().join("lamp.sh");
        for file in [&page, &other] {
            std::fs::write(file, "x").expect("a file");
        }
        let read = |path: &Path| target(&path.display().to_string(), &[]);
        let whole = folder.path().display().to_string();
        assert_eq!(
            read(folder.path()),
            Ok(Target::Folder(projects::normalized(&whole).to_owned()))
        );
        assert_eq!(read(&page), Ok(Target::Page(page.display().to_string())));
        assert!(read(&other).is_err());
        assert!(read(&folder.path().join("none")).is_err());
        assert!(target("work", &[]).is_err());
        assert!(target("/tmp\n/x", &[]).is_err());
        assert!(target(&format!("/{}", "a".repeat(LONGEST)), &[]).is_err());
        for link in [
            "file:///etc/passwd",
            "javascript://alert(1)",
            "t3code://app/settings",
            "talia://open?folder=/",
        ] {
            assert!(target(link, &[]).is_err(), "{link}");
        }
    }

    #[test]
    fn a_path_of_this_machine_is_only_for_a_server_on_it() {
        for here in [
            "http://127.0.0.1:3773",
            "http://localhost:3773",
            "http://[::1]:1",
        ] {
            assert!(on_this_machine(here), "{here}");
        }
        // Addresses kept for documentation: nobody's own.
        for there in [
            "http://192.0.2.7:3773",
            "https://tower.example.test",
            "nonsense",
        ] {
            assert!(!on_this_machine(there), "{there}");
        }
    }

    #[test]
    fn a_page_is_at_the_address_the_server_names() {
        let answer = json!({"relativeUrl": "/api/assets/t/lamp.html"});
        assert_eq!(
            page_address("http://127.0.0.1:3773", &answer).as_deref(),
            Some("http://127.0.0.1:3773/api/assets/t/lamp.html")
        );
        for relative in ["//elsewhere.test/a", "https://elsewhere.test/a", ""] {
            let answer = json!({ "relativeUrl": relative });
            assert_eq!(page_address("http://127.0.0.1:3773", &answer), None);
        }
    }

    #[test]
    fn a_link_to_a_thread_is_read_as_the_web_app_reads_it() {
        let recorded = include_str!("../tests/upstream/expected/thread-links.json");
        let recorded: Value = serde_json::from_str(recorded).expect("the recording");
        let origins = serde_json::from_value::<Vec<String>>(recorded["origins"].clone());
        let origins = origins.expect("the origins");
        let cases = recorded["cases"].as_array().expect("the cases");
        assert!(cases.len() > 30);
        for case in cases {
            let href = case[0].as_str().expect("a link");
            let read = thread_link(href, &origins)
                .map(|link| json!({"environment": link.environment, "threads": link.threads}));
            assert_eq!(read.unwrap_or(Value::Null), case[1], "{href}");
        }
    }
}
