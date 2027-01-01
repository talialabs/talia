//! Opening from outside: what a start of the app was given, what may be opened because of it, and
//! ([`socket`]) the hand-over to the app that runs already, and ([`control`]) what `talia app`
//! asks on.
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

pub mod control;
#[cfg(all(test, unix))]
mod interrupted;
pub mod link;
#[cfg(unix)]
pub mod socket;

pub use link::{LONGEST_LINK, Link, link};

/// No file, and no address of a page or a thread, is longer.
pub const LONGEST: usize = 4096;
/// How many things one start opens.
pub const MOST_TARGETS: usize = 8;
/// What the system's handler of links passes before the link (see the `.desktop` file).
const LINK: &str = "--link";
/// The addresses of the hosted web apps, whose links open here too: upstream's
/// (`DEFAULT_HOSTED_APP_URL`), and the page of Talia Connect.
const HOSTED: [&str; 2] = ["https://app.t3.codes", "https://app.talialabs.dev"];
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

/// What a start of the app was given. With nothing to open it only comes forward.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// What the person named: folders and files of this machine by their whole paths, and links.
    pub targets: Vec<String>,
    /// What the system's handler of links passed: anyone may have written it, and it is never
    /// read as a path.
    pub link: Option<String>,
    /// What lets the running window take focus (`XDG_ACTIVATION_TOKEN`, `DESKTOP_STARTUP_ID`).
    pub activation: Option<String>,
}

impl Request {
    /// The arguments that [`arguments`] reads this from, whatever folder it is started in. The
    /// activation is not among them.
    #[must_use]
    pub fn to_arguments(&self) -> Vec<OsString> {
        match &self.link {
            Some(link) => vec![LINK.into(), link.into()],
            None => self.targets.iter().map(OsString::from).collect(),
        }
    }
}

/// What the program's arguments are for.
#[derive(Debug, PartialEq, Eq)]
pub enum Arguments {
    /// The app: it starts, or the one that runs is asked.
    Ask(Request),
    /// A start with an option for pictures or scripts, which runs by itself.
    Alone,
    /// Nothing is started, for this reason.
    Refused(String),
}

/// Reads the program's arguments, with relative paths taken from `folder`. `--link <link>` alone
/// is how the system passes a link. `tooling`: the options this build knows for pictures and
/// scripts. Any other option is refused: it must not start a second app beside the one that runs.
pub fn arguments(
    arguments: impl IntoIterator<Item = OsString>,
    folder: Option<&Path>,
    tooling: &[&str],
) -> Arguments {
    let mut given: Vec<OsString> = arguments.into_iter().collect();
    // What an older macOS adds when the app is opened from its file manager.
    given.retain(|one| !one.is_empty() && !one.to_string_lossy().starts_with("-psn_"));
    if given.first().is_some_and(|first| first == LINK) {
        // Nothing else stands beside what a stranger wrote, and it is no option.
        let link = match given.as_slice() {
            [_, link] => link.to_str().filter(|link| is_link(link)),
            _ => None,
        };
        return match link {
            Some(link) if link.len() <= LONGEST_LINK => Arguments::Ask(Request {
                link: Some(link.to_owned()),
                ..Request::default()
            }),
            _ => Arguments::Refused("--link takes one link.".to_owned()),
        };
    }
    let known = |one: &OsString| {
        let name = one
            .to_str()
            .map(|text| text.split('=').next().unwrap_or(text));
        name.is_some_and(|name| tooling.contains(&name))
    };
    if given.iter().any(known) {
        return Arguments::Alone;
    }
    let mut all = given.iter().map(|one| one.to_string_lossy());
    if let Some(option) = all.find(|text| text.starts_with('-')) {
        return Arguments::Refused(format!("The option {option} is not known."));
    }
    let too_much = || Arguments::Refused("That is too much to open at once.".to_owned());
    if given.len() > MOST_TARGETS {
        return too_much();
    }
    let mut targets = Vec::with_capacity(given.len());
    for one in given {
        let whole = match folder {
            Some(folder) if !one.to_str().is_some_and(is_link) => {
                resolved(folder, Path::new(&one)).into_os_string()
            }
            _ => one,
        };
        match whole.into_string() {
            Ok(target) => targets.push(target),
            Err(_) => {
                let why = "A name that is not UTF-8 cannot be opened.";
                return Arguments::Refused(why.to_owned());
            }
        }
    }
    if targets.iter().map(String::len).sum::<usize>() > LONGEST_LINK {
        return too_much();
    }
    Arguments::Ask(Request {
        targets,
        ..Request::default()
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

/// Whether it begins with `scheme:`, in any case. A file so named is written `./a:b`.
#[must_use]
pub fn is_link(text: &str) -> bool {
    text.split_once(':').is_some_and(|(scheme, _)| {
        let part = |byte: u8| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte);
        // A single letter is a drive on Windows.
        scheme.starts_with(|first: char| first.is_ascii_alphabetic())
            && scheme.bytes().all(part)
            && (scheme.len() > 1 || !cfg!(windows))
    })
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
        if let Some(link) = thread_link(text, origins) {
            return Ok(Target::Thread(link));
        }
        // The form "Copy link" makes, of a server that was removed or never paired.
        let elsewhere =
            text.contains("/threads/") && thread_link(text, &[text.to_owned()]).is_some();
        return Err(if elsewhere {
            "This link is of a server this app is not paired with."
        } else {
            "This is not a link to a thread."
        });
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

/// What a server shows as a page (`BROWSER_MIME_TYPE_BY_EXTENSION`): no `.xhtml`.
fn is_page(path: &Path) -> bool {
    let extension = path.extension().and_then(|one| one.to_str());
    extension.is_some_and(|extension| {
        ["html", "htm"]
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
    if let Some(path) = HOSTED
        .iter()
        .find_map(|app| href.strip_prefix(app))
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
pub(crate) fn percent_decoded(text: &str) -> Option<String> {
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

/// Whether this address can be one of this machine: a loopback address or one of its own. Only a
/// hint of which paired server to try: a forwarded `localhost` passes, and a name of this machine
/// does not. [`data_is_here`] decides.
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

/// Whether the server that sent this configuration has its data on this machine, so that a path
/// here is a path there: beside the keybindings it names lies the file with its own id
/// (`environmentIdPath`). No name or address says as much.
#[must_use]
pub fn data_is_here(config: &Value) -> bool {
    let id = config["environment"]["environmentId"].as_str();
    let keybindings = config["keybindingsConfigPath"].as_str().map(Path::new);
    let data = keybindings
        .filter(|path| path.is_absolute())
        .and_then(Path::parent);
    let (Some(id), Some(data)) = (id.filter(|id| !id.is_empty()), data) else {
        return false;
    };
    let file = data.join("environment-id");
    // Only a small plain file is read.
    let plain = file
        .metadata()
        .is_ok_and(|one| one.is_file() && one.len() <= 256);
    plain && std::fs::read_to_string(file).is_ok_and(|read| read.trim() == id)
}

/// `project.create` for a folder that is there, as the web app opens one from outside.
#[must_use]
pub fn add_folder(command: &str, project: &str, path: &str) -> Call {
    let mut call = projects::create(command, project, path);
    call.payload["createWorkspaceRootIfMissing"] = Value::Bool(false);
    call
}

/// `pullRequests.linkedThreads`: the threads that work on a request, as the project knows them.
#[must_use]
pub fn pull_threads(project: &str, repository: &str, number: u64) -> Call {
    let payload = json!({"projectId": project, "repository": repository, "number": number});
    Call::read("pullRequests.linkedThreads", payload)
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

    const TOOLING: [&str; 3] = ["--snap", "--scene", "-h"];

    fn read(given: &[&str]) -> Arguments {
        let given = given.iter().map(OsString::from);
        arguments(given, Some(Path::new("/home/keeper/work")), &TOOLING)
    }

    #[test]
    fn a_request_is_read_again_from_its_arguments() {
        for given in [&["src", "talia://x"][..], &["--link", "talia://x"], &[]] {
            let Arguments::Ask(request) = read(given) else {
                panic!("{given:?} is refused");
            };
            // From another folder.
            let again = arguments(request.to_arguments(), Some(Path::new("/")), &TOOLING);
            assert_eq!(again, Arguments::Ask(request));
        }
    }

    fn asked(targets: &[&str]) -> Arguments {
        Arguments::Ask(Request {
            targets: targets.iter().map(|one| (*one).to_owned()).collect(),
            ..Request::default()
        })
    }

    #[test]
    fn a_start_asks_for_everything_it_is_given_up_to_a_few() {
        assert_eq!(read(&[]), asked(&[]));
        assert_eq!(read(&["-psn_0_1234"]), asked(&[]));
        assert_eq!(read(&["."]), asked(&["/home/keeper/work"]));
        assert_eq!(
            read(&["../lamp/./a.html", "/srv/tower"]),
            asked(&["/home/keeper/lamp/a.html", "/srv/tower"])
        );
        for link in ["t3-thread://v1/abc", "Talia:x", "mailto:a"] {
            assert_eq!(read(&[link]), asked(&[link]));
        }
        assert_eq!(read(&["./a:b"]), asked(&["/home/keeper/work/a:b"]));
        assert!(matches!(read(&["a"; 8]), Arguments::Ask(_)));
        assert!(matches!(read(&["a"; 9]), Arguments::Refused(_)));
    }

    #[test]
    fn what_the_system_passes_is_one_link_and_nothing_else() {
        let link = "talia://new?prompt=hi";
        assert_eq!(
            read(&["--link", link]),
            Arguments::Ask(Request {
                link: Some(link.to_owned()),
                ..Request::default()
            })
        );
        for given in [
            &["--link"][..],
            &["--link", "/etc/passwd"],
            &["--link", "relative.html"],
            &["--link", "--snap"],
            &["--link", link, "--snap"],
            &["--link", link, "/srv/tower"],
            &["/srv/tower", "--link", link],
        ] {
            assert!(matches!(read(given), Arguments::Refused(_)), "{given:?}");
        }
    }

    #[test]
    fn only_the_options_for_pictures_and_scripts_run_alone() {
        assert_eq!(read(&["--snap", "a.png"]), Arguments::Alone);
        assert_eq!(read(&["--scene=chat"]), Arguments::Alone);
        assert_eq!(read(&["-h"]), Arguments::Alone);
    }

    #[test]
    fn an_unknown_option_starts_no_second_app() {
        for given in [["/srv/tower", "--anything"], ["--anything", "/srv/tower"]] {
            let refused = Arguments::Refused("The option --anything is not known.".to_owned());
            assert_eq!(read(&given), refused);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_text_is_not_opened_as_another() {
        use std::os::unix::ffi::OsStringExt as _;

        let name = OsString::from_vec(b"tow\xffer".to_vec());
        let read = arguments([name], Some(Path::new("/srv")), &TOOLING);
        assert!(matches!(read, Arguments::Refused(_)), "{read:?}");
    }

    #[test]
    fn a_link_without_slashes_is_not_a_path() {
        let there = tempfile::tempdir().expect("a folder");
        let there = there.path().canonicalize().expect("whole");
        let link = format!("talia:x{}{}", "/..".repeat(40), there.display());
        let Arguments::Ask(request) = read(&[&link]) else {
            panic!("asked of the app");
        };
        let found = target(&request.targets[0], &[]);
        assert!(found.is_err(), "{link} became {found:?}");
    }

    #[test]
    fn a_server_is_here_when_its_data_is_here_whatever_it_is_called() {
        let data = tempfile::tempdir().expect("a folder");
        std::fs::write(data.path().join("environment-id"), "tower-1\n").expect("the id");
        let config = |folder: &Path, id: &str| {
            json!({"keybindingsConfigPath": folder.join("keybindings.json"),
                   "environment": {"environmentId": id}})
        };
        assert!(data_is_here(&config(data.path(), "tower-1")));
        assert!(!data_is_here(&config(data.path(), "tower-2")));
        assert!(!data_is_here(&config(&data.path().join("none"), "tower-1")));
        assert!(!data_is_here(&config(Path::new("relative"), "tower-1")));
        assert!(!data_is_here(&json!({})));
    }

    #[test]
    fn only_a_folder_a_web_page_or_a_link_is_opened() {
        let folder = tempfile::tempdir().expect("a folder");
        let page = folder.path().join("lamp.HTML");
        let other = folder.path().join("lamp.sh");
        // The server would refuse to show it.
        let strict = folder.path().join("lamp.xhtml");
        for file in [&page, &other, &strict] {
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
        assert!(read(&strict).is_err());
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
        let removed = "http://tower.example.test/threads/env/thread";
        assert_eq!(
            target(removed, &[]),
            Err("This link is of a server this app is not paired with.")
        );
    }

    #[test]
    fn only_an_address_of_this_machine_is_worth_trying() {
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
