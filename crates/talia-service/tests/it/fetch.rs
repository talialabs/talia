//! `talia update` against a server that answers as GitHub does, with the real
//! `scripts/install`. No test asks the network.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio};
use std::sync::{Arc, Mutex};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_service::{Answer, Channel, Command, Fetch, Terminal, Token};
use talia_store::HEAD;
use tokio::sync::Notify;

use crate::machine::{CTRL_C, Machine, told};
use crate::update::{app, count, database, installed, package, package_with, state};

const API: &str = "/api.github.com/repos/talialabs/talia/releases";
const FILES: &str = "/release-assets.githubusercontent.com";
pub const NAME: &str = "talia-linux-x64.tar.gz";
const SECRET: &str = "ghp_secret";

/// One request: its path with the host before it, and its headers.
#[derive(Clone, Debug)]
pub struct Asked {
    pub path: String,
    pub headers: HashMap<String, String>,
}

pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Closed after so many bytes of the body.
    cut: Option<usize>,
    /// Told after the body, or what there is of it, and then the connection
    /// stays as it is.
    hangs: Option<Arc<Notify>>,
}

fn reply(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: body.into(),
        cut: None,
        hangs: None,
    }
}

impl Reply {
    fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// What the stand-in has.
#[derive(Clone, Default)]
pub struct Hub {
    /// The answer to each question for the list, the last one for all after.
    pub pages: Vec<Value>,
    pub files: HashMap<u64, Vec<u8>>,
    /// Asks for [`SECRET`], as for a private repository.
    private: bool,
    /// Where a file is, by its number, in the place of the usual one.
    elsewhere: Option<fn(u64) -> String>,
    /// The first tries of the archive end after so many bytes.
    cuts: Vec<usize>,
    hangs: Option<Arc<Notify>>,
    /// In the place of everything.
    always: Option<fn() -> Reply>,
    pub asked: Arc<Mutex<Vec<Asked>>>,
}

impl Hub {
    fn answer(&mut self, asked: &Asked) -> Reply {
        if let Some(always) = self.always {
            return always();
        }
        if let Some(file) = asked.path.strip_prefix(FILES) {
            // Signed, so that nobody has to sign in there.
            let number = file.trim_start_matches('/').split('?').next().unwrap();
            let number: u64 = number.parse().unwrap();
            let all = self.files[&number].clone();
            let range = asked.headers.get("range").map(|range| {
                let from = range.trim_start_matches("bytes=").trim_end_matches('-');
                from.parse::<usize>().unwrap()
            });
            let mut reply = match range {
                None => reply(200, all),
                Some(from) => {
                    let range = format!("bytes {from}-{}/{}", all.len() - 1, all.len());
                    reply(206, &all[from..]).with("content-range", &range)
                }
            };
            if number == 1 && !self.cuts.is_empty() {
                reply.cut = Some(self.cuts.remove(0));
            }
            if number == 1 && self.hangs.is_some() {
                reply.cut = Some(10);
                reply.hangs = self.hangs.clone();
            }
            return reply;
        }
        let token = asked.headers.get("authorization");
        match token.map(String::as_str) {
            Some("Bearer ghp_secret") => {}
            Some(_) => return reply(401, r#"{"message":"Bad credentials"}"#),
            None if self.private => return reply(404, r#"{"message":"Not Found"}"#),
            None => {}
        }
        if let Some(number) = asked.path.strip_prefix(&format!("{API}/assets/")) {
            assert_eq!(asked.headers["accept"], "application/octet-stream");
            let number = number.parse().unwrap();
            let usual = |number| format!("https:/{FILES}/{number}?signature=signed");
            return reply(302, "").with(
                "location",
                &self.elsewhere.unwrap_or(usual_of(usual))(number),
            );
        }
        assert!(
            asked.path.starts_with(&format!("{API}?per_page=")),
            "{}",
            asked.path
        );
        let page = match self.pages.len() {
            0 => json!([]),
            1 => self.pages[0].clone(),
            _ => self.pages.remove(0),
        };
        reply(200, page.to_string())
    }

    /// Answers until the test is over, and says where.
    pub fn serve(self, machine: &mut Machine) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        machine.around.stand_in = Some(format!("http://{}", listener.local_addr().unwrap()));
        let mut hub = self;
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                held.extend(hub.serve_one(stream.unwrap()));
            }
        });
    }

    fn serve_one(&mut self, mut stream: TcpStream) -> Option<TcpStream> {
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let first = lines.next()?.ok()?;
        let headers = lines
            .map_while(Result::ok)
            .take_while(|line| !line.is_empty())
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((name.to_lowercase(), value.trim().to_owned()))
            })
            .collect();
        let path = first.split(' ').nth(1)?.to_owned();
        let asked = Asked { path, headers };
        self.asked.lock().unwrap().push(asked.clone());
        let reply = self.answer(&asked);
        let mut head = format!(
            "HTTP/1.1 {} x\r\nconnection: close\r\ncontent-length: {}\r\n",
            reply.status,
            reply.body.len()
        );
        for (name, value) in &reply.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        let _ = stream.write_all(format!("{head}\r\n").as_bytes());
        let _ = stream.write_all(&reply.body[..reply.cut.unwrap_or(reply.body.len())]);
        let hangs = reply.hangs?;
        hangs.notify_one();
        Some(stream)
    }
}

/// A closure without anything of its own is a function.
fn usual_of(usual: fn(u64) -> String) -> fn(u64) -> String {
    usual
}

fn digest(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// As `scripts/release/assemble` adds to a package.
pub fn of_release(folder: &Path, version: &str) {
    let file = folder.join("VERSION");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(file, format!("{text}release {version}\n")).unwrap();
    for name in [
        "LICENSE",
        "LICENSE-upstream",
        "README.md",
        "THIRD-PARTY.txt",
    ] {
        std::fs::write(folder.join(name), "text\n").unwrap();
    }
}

pub fn packed(folder: &Path, top: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    tar.follow_symlinks(false);
    tar.append_dir_all(top, folder).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

/// A release with these two files, as GitHub lists it.
pub fn listed(version: &str, archive: &[u8], sums: &str) -> Value {
    let file = |id: u64, name: &str, bytes: &[u8]| {
        json!({
            "id": id, "name": name, "size": bytes.len(), "state": "uploaded",
            "digest": format!("sha256:{}", digest(bytes)),
            "url": "https://example.invalid/not-asked",
            "browser_download_url": "https://example.invalid/not-asked",
        })
    };
    json!([{
        "tag_name": format!("v{version}"), "draft": false, "prerelease": version.contains('-'),
        "assets": [
            file(3, "talia-linux-arm64.tar.gz", b"other"),
            file(1, NAME, archive),
            file(2, "SHA256SUMS", sums.as_bytes()),
        ],
    }])
}

pub fn sums_of(archive: &[u8]) -> String {
    format!(
        "{}  talia-linux-arm64.tar.gz\n{}  {NAME}\n",
        digest(b"other"),
        digest(archive)
    )
}

/// GitHub with one release, which holds `archive`.
pub fn hub_with(version: &str, archive: Vec<u8>) -> Hub {
    let sums = sums_of(&archive);
    Hub {
        pages: vec![listed(version, &archive, &sums)],
        files: HashMap::from([(1, archive), (2, sums.into_bytes())]),
        ..Hub::default()
    }
}

/// GitHub with one release of talia, of commit 2222222.
pub fn hub(version: &str) -> Hub {
    let folder = tempfile::tempdir().unwrap();
    of_release(&package(folder.path(), "2222222"), version);
    hub_with(version, packed(folder.path(), "talia-linux-x64"))
}

/// A machine with version 0.1.0 installed, of commit 1111111.
pub fn machine_without_service() -> Machine {
    with_release(Machine::new())
}

/// The same on this machine.
pub fn with_release(machine: Machine) -> Machine {
    with_version(machine, "0.1.0")
}

/// The same with this version.
pub fn with_version(mut machine: Machine, version: &str) -> Machine {
    std::fs::remove_dir_all(app(&machine)).unwrap();
    let old = machine.home().join(".local/share/talia-apps/1111111");
    of_release(&package(&old, "1111111"), version);
    symlink("talia-apps/1111111", app(&machine)).unwrap();
    machine.around.own = std::fs::read_to_string(old.join("VERSION")).unwrap();
    machine
}

/// The same, as a service.
pub async fn machine() -> Machine {
    machine_of("0.1.0").await
}

/// This version as a service.
pub async fn machine_of(version: &str) -> Machine {
    let machine = with_version(Machine::new(), version);
    machine.run(machine.install()).await.unwrap();
    std::fs::remove_file(machine.bin().join("calls")).unwrap();
    told();
    machine
}

pub fn asked_for() -> Fetch {
    Fetch {
        channel: None,
        allow_downgrade: false,
        yes: true,
        token: None,
        base_dir: None,
    }
}

pub async fn update(machine: &Machine, fetch: Fetch) -> Result<String, String> {
    let done = machine.run(Command::Fetch(fetch)).await;
    done.map_err(|refused| refused.to_string())
}

pub fn apps(machine: &Machine) -> PathBuf {
    machine.home().join(".local/share/talia-apps")
}

/// Nothing was installed or restarted, and nothing is left.
pub fn is_untouched(machine: &Machine) -> bool {
    let mut there: Vec<_> = std::fs::read_dir(apps(machine))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".lock")
        .collect();
    there.sort();
    let calls = machine.calls();
    installed(machine) == "1111111"
        && there == ["1111111"]
        && calls.iter().all(|call| call.contains("show"))
}

#[tokio::test]
async fn the_newest_release_is_fetched_checked_and_run() {
    let mut machine = machine().await;
    let hub = hub("0.2.0");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let said = update(&machine, asked_for()).await.unwrap();
    assert!(
        said.starts_with("talia is updated and runs again."),
        "{said}"
    );
    assert!(
        said.contains("Before:   talia 1111111, web app 1234567, release 0.1.0"),
        "{said}"
    );
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(count(&machine, "restart talia.service"), 1);
    assert!(!apps(&machine).join(".fetching").exists());

    let told = told();
    let order = [
        "  Checking for updates...\n",
        "  Updating talia 0.1.0 → 0.2.0\n",
        "Restarting it interrupts",
        "  Downloading...\n",
        "  Verifying the download...\n",
        "  Extracting talia...\n",
        "  Checking the new version...\n",
        "Installing the package ...\n",
        "Restarting talia ...\n",
    ];
    let mut rest = told.as_str();
    for line in order {
        let Some((_, after)) = rest.split_once(line) else {
            panic!("{line:?} is not where it belongs in {told}");
        };
        rest = after;
    }

    // Each address was made here, and nothing else was asked.
    let asked = asked.lock().unwrap().clone();
    let paths: Vec<&str> = asked.iter().map(|asked| asked.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            format!("{API}?per_page=20&page=1"),
            format!("{API}/assets/2"),
            format!("{FILES}/2?signature=signed"),
            format!("{API}/assets/1"),
            format!("{FILES}/1?signature=signed"),
        ]
    );
    assert!(
        asked
            .iter()
            .all(|asked| !asked.headers.contains_key("authorization"))
    );

    // Again: nothing is fetched.
    let said = update(&machine, asked_for()).await.unwrap();
    assert_eq!(
        said,
        "talia and its background service are already on 0.2.0 (stable).\n"
    );
    machine.run(Command::Stop).await.unwrap();
    let said = update(&machine, asked_for()).await.unwrap();
    let down = "talia 0.2.0 is installed already (stable), and its background service is not \
                running: ";
    assert!(said.starts_with(down), "{said}");
    assert!(said.contains("service restart` starts it."), "{said}");
    // What was installed is known for a version of talia when all of it goes, and
    // so is what an update that was killed has left.
    std::fs::create_dir(apps(&machine).join(".fetching")).unwrap();
    std::fs::write(apps(&machine).join(".fetching/download.tar.gz"), "").unwrap();
    let said = machine.run(Command::RemoveAll { yes: true }).await.unwrap();
    assert!(!apps(&machine).exists(), "{said}");
}

/// The last of the names with a word goes to the first whole one.
#[tokio::test]
async fn a_rehearsal_is_updated_to_the_first_whole_version() {
    let mut machine = machine_of("0.1.0-rehearsal.88").await;
    hub("0.2.0").serve(&mut machine);
    update(&machine, asked_for()).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
    let told = told();
    let line = "  Updating talia 0.1.0-rehearsal.88 → 0.2.0\n";
    assert!(told.contains(line), "{told}");
    assert!(!told.contains("pre-release"), "{told}");
}

#[tokio::test]
async fn a_version_with_a_word_is_said_to_be_a_pre_release() {
    let mut machine = machine_of("0.1.0-rehearsal.88").await;
    hub("0.1.0-rehearsal.89").serve(&mut machine);
    update(&machine, asked_for()).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
    let told = told();
    let line = "  GitHub marks 0.1.0-rehearsal.89 as a pre-release.\n";
    assert!(told.contains(line), "{told}");
}

#[tokio::test]
async fn a_whole_version_never_goes_back_to_a_rehearsal() {
    let mut machine = machine_of("0.2.0").await;
    hub("0.1.0-rehearsal.999").serve(&mut machine);
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert_eq!(
        refused,
        "talia 0.1.0-rehearsal.999 is older than the installed 0.2.0. Pass --allow-downgrade to \
         install it anyway."
    );
    assert!(is_untouched(&machine));
}

/// The room is asked for before a few hundred megabytes are fetched.
#[tokio::test]
async fn an_update_without_room_fetches_nothing() {
    let mut machine = machine().await;
    // No disk here has room for two of these. Nothing of it is written.
    let large = std::fs::File::create(app(&machine).join("web/large")).unwrap();
    large.set_len(1 << 42).unwrap();
    let hub = hub("0.2.0");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(refused.contains("and the update needs about "), "{refused}");
    assert!(refused.ends_with("Nothing was changed."), "{refused}");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

/// The file server is another company's, and its address is signed.
#[tokio::test]
async fn the_token_goes_to_the_api_alone_and_is_shown_nowhere() {
    let mut machine = machine().await;
    let mut hub = hub("0.2.0");
    hub.private = true;
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let without = update(&machine, asked_for()).await.unwrap_err();
    assert_eq!(
        without,
        "GitHub shows no repository talialabs/talia: it is private, or gone. If you have access to \
         it, run `GH_TOKEN=\"$(gh auth token)\" ~/.local/share/talia-app/talia update --yes`."
    );
    let with = |token: &str| Fetch {
        token: Token::new(token),
        ..asked_for()
    };
    let wrong = update(&machine, with("ghp_wrong")).await.unwrap_err();
    assert_eq!(
        wrong,
        "GitHub rejected the provided token while listing talia releases. Check `--github-token` \
         (or GH_TOKEN / GITHUB_TOKEN)."
    );
    let broken = update(&machine, with("ghp\nsecret")).await.unwrap_err();
    assert!(broken.contains("a character that no token has"), "{broken}");
    assert!(is_untouched(&machine));

    asked.lock().unwrap().clear();
    let said = update(&machine, with(SECRET)).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
    for asked in asked.lock().unwrap().iter() {
        let token = asked.headers.get("authorization").map(String::as_str);
        let is_api = asked.path.starts_with("/api.github.com/");
        assert_eq!(
            token,
            is_api.then_some("Bearer ghp_secret"),
            "{}",
            asked.path
        );
    }
    let all = format!("{without}{wrong}{broken}{said}{}{:?}", told(), with(SECRET));
    assert!(!all.contains("ghp") && !all.contains("signed"), "{all}");
}

/// Every check, with a release that fails it alone.
#[tokio::test]
async fn what_is_not_the_release_is_refused_before_anything_changes() {
    let other = |change: &dyn Fn(&Path)| {
        let folder = tempfile::tempdir().unwrap();
        of_release(&package(folder.path(), "2222222"), "0.2.0");
        change(folder.path());
        hub_with("0.2.0", packed(folder.path(), "talia-linux-x64"))
    };
    let write = |name: &'static str, text: &'static [u8]| {
        move |folder: &Path| std::fs::write(folder.join(name), text).unwrap()
    };
    let listed = |change: &dyn Fn(&mut Value)| {
        let mut hub = hub("0.2.0");
        change(&mut hub.pages[0][0]["assets"]);
        hub
    };
    // As by somebody who can change the file, but not GitHub's list, and the
    // other way round.
    let sums = |text: String| {
        let mut hub = hub("0.2.0");
        let archive = hub.files[&1].clone();
        hub.pages = vec![self::listed("0.2.0", &archive, &text)];
        hub.files.insert(2, text.into_bytes());
        hub
    };
    let archive = hub("0.2.0").files[&1].clone();
    let zeros = "0".repeat(64);
    let mut swapped = hub("0.2.0");
    swapped.files.get_mut(&1).unwrap()[50] ^= 1;
    let mut longer = hub("0.2.0");
    longer.files.get_mut(&1).unwrap().push(0);
    let mut swapped_sums = hub("0.2.0");
    swapped_sums.files.get_mut(&2).unwrap()[0] ^= 1;
    let to = |elsewhere: fn(u64) -> String| Hub {
        elsewhere: Some(elsewhere),
        ..hub("0.2.0")
    };
    let folder = tempfile::tempdir().unwrap();
    of_release(&package(folder.path(), "2222222"), "0.2.0");
    let of_another = hub_with("0.2.0", packed(folder.path(), "talia-linux-arm64"));

    let cases: Vec<(Hub, &str)> = vec![
        (swapped, "SHA256SUMS says"),
        (longer, "another size"),
        (swapped_sums, "is not the file that GitHub has"),
        (sums(format!("{zeros}  {NAME}\n")), "SHA256SUMS says"),
        (
            sums(format!("{zeros}  other\n")),
            "does not name talia-linux-x64.tar.gz once",
        ),
        (
            sums(sums_of(&archive).repeat(2)),
            "does not name talia-linux-x64.tar.gz once",
        ),
        (
            listed(&|assets| assets[1]["digest"] = json!("sha256:0")),
            "GitHub's list says",
        ),
        (
            listed(&|assets| assets[1]["digest"] = json!("sha512:0")),
            "GitHub's list says",
        ),
        (
            listed(&|assets| assets[1]["digest"] = Value::Null),
            "GitHub's list has no digest for talia-linux-x64.tar.gz",
        ),
        (
            listed(&|assets| assets[2]["digest"] = Value::Null),
            "GitHub's list has no digest for SHA256SUMS",
        ),
        (
            listed(&|assets| assets[1]["name"] = json!("other")),
            "has no talia-linux-x64.tar.gz",
        ),
        (
            listed(&|assets| assets[0]["name"] = json!(NAME)),
            "has more than one talia-linux-x64.tar.gz",
        ),
        (
            listed(&|assets| assets[2]["name"] = json!("other")),
            "has no SHA256SUMS",
        ),
        (
            listed(&|assets| assets[1]["state"] = json!("new")),
            "still being uploaded",
        ),
        (
            listed(&|assets| assets[1]["size"] = json!(2_u64 << 30)),
            "at most",
        ),
        (
            to(|number| format!("http:/{FILES}/{number}")),
            "without https",
        ),
        (
            to(|number| format!("https:/{API}/assets/{number}")),
            "without an end",
        ),
        (to(|_| "ftp://x".to_owned()), "without https"),
        (of_another, "outside of talia-linux-x64"),
        (
            other(&|folder| symlink("/etc", folder.join("web/etc")).unwrap()),
            "no file or folder",
        ),
        (
            other(&write("VERSION", b"talia 2222222\nrelease 0.3.0\n")),
            "it holds version 0.3.0",
        ),
        (
            other(&write("VERSION", b"talia 2222222\n")),
            "does not name the release",
        ),
        (
            other(&write("VERSION", b"other 2222222\nrelease 0.2.0\n")),
            "not one of talia",
        ),
        (
            other(&write("talia", b"\xcf\xfa\xed\xfe\x0c\0\0\x01")),
            "its program is for macos on aarch64",
        ),
        (
            other(&|folder| std::fs::remove_file(folder.join("talia")).unwrap()),
            "its program could",
        ),
        (
            hub_with("0.2.0", b"not an archive".to_vec()),
            "could not be used",
        ),
    ];
    let mut machine = machine().await;
    for (hub, why) in cases {
        hub.serve(&mut machine);
        let refused = update(&machine, asked_for()).await.unwrap_err();
        assert!(refused.contains(why), "{why}: {refused}");
        assert!(
            refused.starts_with("talia 0.2.0 was not installed: "),
            "{refused}"
        );
        assert!(refused.ends_with(". Nothing was changed."), "{refused}");
        assert!(!refused.contains("signature"), "{refused}");
        assert!(is_untouched(&machine), "{why}");
    }
}

thread_local! {
    static COMES: std::cell::RefCell<PathBuf> = const { std::cell::RefCell::new(PathBuf::new()) };
}

/// It would go with the old version, once that is removed.
#[tokio::test]
async fn data_in_the_installed_version_keeps_it_where_it_is() {
    let hub = hub("0.2.0");
    // A folder that a download was moved to, as its README says.
    let machine = &mut Machine::new();
    let app = app(machine);
    of_release(&package(&app, "1111111"), "0.1.0");
    let data = app.join("data/userdata/statev2.sqlite");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, "mine").unwrap();
    let is_there = || {
        assert_eq!(std::fs::read_to_string(&data).unwrap(), "mine");
        assert!(app.is_dir() && !app.is_symlink());
        assert_eq!(
            std::fs::read_to_string(app.join("web/index.html")).unwrap(),
            "1111111"
        );
    };
    hub.clone().serve(machine);
    let named = Fetch {
        base_dir: Some(app.join("data")),
        ..asked_for()
    };
    let refused = update(machine, named).await.unwrap_err();
    assert!(refused.starts_with("Your data is in "), "{refused}");
    assert!(
        refused.contains(
            "Nothing was changed. Move it first. Stop talia and move it out, for example with `mv \
             ~/.local/share/talia-app/data ~/talia-data`"
        ),
        "{refused}"
    );
    // It was not said where the data is.
    let refused = update(machine, asked_for()).await.unwrap_err();
    assert!(
        refused.contains("talia-app/data is in the folder of the installed talia"),
        "{refused}"
    );
    is_there();
    // The service has it there.
    let mut with = crate::options(machine);
    with.base_dir = app.join("data");
    told();
    machine.run(Command::Install(with)).await.unwrap();
    let told = told();
    assert!(told.contains("where the versions of talia are"), "{told}");
    let refused = update(machine, asked_for()).await.unwrap_err();
    assert!(refused.starts_with("Your data is in "), "{refused}");
    let new = package(&machine.home().join("new"), "2222222");
    let refused = machine.run(Command::Update(new)).await.unwrap_err();
    assert!(refused.to_string().starts_with("Your data is in "));
    is_there();
    let files = hub.asked.lock().unwrap().clone();
    assert!(files.iter().all(|asked| asked.path.contains("?per_page=")));
    assert!(!apps(machine).exists());

    // It comes while the download is unpacked, into a folder and into a version
    // that a link leads to.
    for is_folder in [true, false] {
        let machine = &mut machine_without_service();
        let version = apps(machine).join("1111111");
        let folder = match is_folder {
            true => {
                std::fs::remove_file(self::app(machine)).unwrap();
                std::fs::rename(&version, self::app(machine)).unwrap();
                self::app(machine)
            }
            false => version,
        };
        COMES.set(folder.join("web/mine.sqlite"));
        machine.around.write = |what| {
            if what.contains("Checking the new version") {
                COMES
                    .with_borrow(|path| std::fs::write(path, "mine"))
                    .unwrap();
            }
        };
        hub.clone().serve(machine);
        let refused = update(machine, asked_for()).await.unwrap_err();
        assert!(refused.contains("web/mine.sqlite is in"), "{refused}");
        assert!(folder.join("web/mine.sqlite").is_file() && folder.join("talia").is_file());
        assert_eq!(self::app(machine).is_symlink(), !is_folder);
        // What Finder leaves is nobody's.
        std::fs::remove_file(folder.join("web/mine.sqlite")).unwrap();
        std::fs::write(folder.join(".DS_Store"), "").unwrap();
        machine.around.write = |_| {};
        update(machine, asked_for()).await.unwrap();
        assert_eq!(installed(machine), "2222222");
    }
}

#[tokio::test]
async fn no_answer_that_helps_is_a_clear_sentence() {
    let mut machine = machine().await;
    let of = |pages: Value| Hub {
        pages: pages.as_array().unwrap().clone(),
        ..Hub::default()
    };
    let always = |always: fn() -> Reply| Hub {
        always: Some(always),
        ..Hub::default()
    };
    let nightly = "v0.2.0-nightly.20261223.1";
    for (hub, why) in [
        (
            of(json!([[]])),
            "There is no release of talia yet (https://github.com/talialabs/talia/",
        ),
        (
            of(
                json!([[{"tag_name": "v0.2.0", "draft": true}], [{"tag_name": "v0.2.0", "draft": true}], []]),
            ),
            "No published stable release was found. 0.2.0 is a draft, which its makers have not \
             published yet.",
        ),
        (
            of(json!([[{"tag_name": nightly}], [{"tag_name": nightly}], []])),
            "No published stable release was found. There is 0.2.0-nightly.20261223.1 on another \
             channel: `~/.local/share/talia-app/talia update --channel nightly`.",
        ),
        (
            always(|| {
                let left = reply(403, "").with("x-ratelimit-remaining", "0");
                left.with("x-ratelimit-reset", "1")
            }),
            "GitHub takes no more requests from this address for now. Try again in a minute, or \
             with a token, which may ask more: `GH_TOKEN=\"$(gh auth token)\" \
             ~/.local/share/talia-app/talia update --yes`.",
        ),
        (
            always(|| reply(429, "").with("retry-after", "600")),
            "for now. Try again in 11 minutes, or",
        ),
        (
            always(|| reply(403, "")),
            "Could not list talia releases: api.github.com answered 403.",
        ),
        (
            always(|| reply(200, "{}")),
            "The talia release index had an unexpected shape.",
        ),
        (
            always(|| reply(302, "").with("location", "http://api.github.com/other")),
            "api.github.com was to be reached without https",
        ),
    ] {
        hub.serve(&mut machine);
        let refused = update(&machine, asked_for()).await.unwrap_err();
        assert!(refused.contains(why), "{why}: {refused}");
        assert!(is_untouched(&machine));
    }
    machine.around.stand_in = Some("http://127.0.0.1:9".to_owned());
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(
        refused.starts_with("Could not list talia releases: api.github.com could not be reached: "),
        "{refused}"
    );
    machine.around.machine = ("macos", "x86_64");
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(
        refused.contains("no download of talia for this machine"),
        "{refused}"
    );
}

/// Which release is taken, and what is asked for it, as upstream's own code
/// does it (`tests/upstream/update.mjs`).
#[tokio::test]
async fn a_release_is_looked_for_as_upstream_does() {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/update.json")).unwrap();
    for case in recorded["looked"].as_array().unwrap() {
        let mut machine = machine().await;
        machine.around.ask = |_, _| Answer::Said(true);
        let version = apps(&machine).join("1111111/VERSION");
        std::fs::write(version, "talia 1111111\nrelease 0.0.1\n").unwrap();
        machine.around.own = "talia 1111111".to_owned();
        let hub = Hub {
            pages: case["pages"].as_array().unwrap().clone(),
            ..Hub::default()
        };
        let asked = Arc::clone(&hub.asked);
        hub.serve(&mut machine);
        let fetch = Fetch {
            channel: Channel::named(case["channel"].as_str().unwrap()),
            token: (case["token"] == true).then(|| Token::new(SECRET).unwrap()),
            ..asked_for()
        };
        let refused = update(&machine, fetch).await.unwrap_err();
        let name = &case["name"];
        let asked = asked.lock().unwrap().clone();
        let theirs = case["asked"].as_array().unwrap();
        assert_eq!(asked.len(), theirs.len(), "{name}");
        for (ours, theirs) in asked.iter().zip(theirs) {
            let url = format!("https:/{}", ours.path);
            assert_eq!(url, theirs["url"], "{name}");
            assert_eq!(ours.headers["accept"], theirs["accept"], "{name}");
            let has_token = ours.headers.contains_key("authorization");
            assert_eq!(has_token, !theirs["token"].is_null(), "{name}");
        }
        match (case["version"].as_str(), case["error"].as_str()) {
            (Some(version), _) => assert_eq!(
                refused,
                format!(
                    "talia {version} was not installed: its release has no {NAME}, which may \
                     still be on its way: try again in a few minutes. Nothing was changed."
                ),
                "{name}"
            ),
            (None, _) if name == "none" => assert!(refused.contains("no release of talia yet")),
            // Without the command, which has the token elsewhere.
            (None, theirs) => {
                let theirs = theirs.unwrap().split('`').next().unwrap();
                assert!(refused.starts_with(theirs), "{name}: {refused}");
            }
        }
    }
}

#[tokio::test]
async fn an_older_version_needs_to_be_allowed() {
    let mut machine = machine().await;
    hub("0.0.9").serve(&mut machine);
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert_eq!(
        refused,
        "talia 0.0.9 is older than the installed 0.1.0. Pass --allow-downgrade to install it anyway."
    );
    // One that somebody built says nothing of its age.
    let version = apps(&machine).join("1111111/VERSION");
    std::fs::write(version, "talia 1111111\nweb app 1234567\n").unwrap();
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(
        refused.starts_with("What is installed is not a release (talia 1111111, web app 1234567)"),
        "{refused}"
    );
    assert!(is_untouched(&machine));
    let allowed = Fetch {
        allow_downgrade: true,
        ..asked_for()
    };
    update(&machine, allowed.clone()).await.unwrap();
    assert_eq!(installed(&machine), "2222222");

    // Its database is newer than that version.
    let machine = &mut self::machine().await;
    database(&state(machine), HEAD).await;
    let folder = tempfile::tempdir().unwrap();
    of_release(&package_with(folder.path(), "2222222", HEAD - 1), "0.0.9");
    hub_with("0.0.9", packed(folder.path(), "talia-linux-x64")).serve(machine);
    let refused = update(machine, allowed).await.unwrap_err();
    assert!(refused.contains("is older than your data"), "{refused}");
    assert!(is_untouched(machine));
}

#[tokio::test]
async fn nobody_is_interrupted_without_being_asked() {
    let mut machine = machine().await;
    let hub = hub("0.2.0");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let fetch = Fetch {
        yes: false,
        ..asked_for()
    };
    let refused = update(&machine, fetch.clone()).await.unwrap_err();
    assert_eq!(
        refused,
        "Not a terminal, so nothing was changed. Rerun with --yes to update and restart it now."
    );
    machine.around.ask = |question, usual| {
        assert!(usual && question.starts_with("Restart the background service once"));
        Answer::Said(false)
    };
    let refused = update(&machine, fetch.clone()).await.unwrap_err();
    assert_eq!(refused, "Nothing was changed.");
    assert_eq!(asked.lock().unwrap().len(), 2, "only the list");
    machine.around.inside = true;
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(refused.contains("runs inside talia"), "{refused}");
    machine.around.inside = false;
    assert!(is_untouched(&machine));
    machine.around.ask = |_, _| Answer::Said(true);
    update(&machine, fetch).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

/// A preview is asked about, also with `--yes`.
#[tokio::test]
async fn a_preview_is_only_for_somebody_who_says_so() {
    let mut machine = machine().await;
    hub("0.2.0-preview.20261223.1").serve(&mut machine);
    let fetch = Fetch {
        channel: Some(Channel::Preview),
        ..asked_for()
    };
    let refused = update(&machine, fetch.clone()).await.unwrap_err();
    assert!(
        refused.starts_with("Refusing to install a preview build"),
        "{refused}"
    );
    machine.around.ask = |_, usual| {
        assert!(!usual);
        Answer::Left
    };
    assert_eq!(update(&machine, fetch).await.unwrap(), "Left as is.\n");
    let told = told();
    assert!(
        told.contains("talia update --channel stable --allow-downgrade"),
        "{told}"
    );
    assert!(is_untouched(&machine));
}

#[tokio::test]
async fn a_talia_that_is_no_service_is_installed_and_not_started() {
    let mut machine = machine_without_service();
    // Also where there is no manager at all.
    machine.set("no-bus", "");
    machine.around.program_file = Some("/somewhere/talia-linux-x64/talia".into());
    let hub = hub("0.2.0");
    hub.clone().serve(&mut machine);
    let fetch = Fetch {
        yes: false,
        ..asked_for()
    };
    let said = update(&machine, fetch.clone()).await.unwrap();
    assert_eq!(
        said,
        "Start it: ~/.local/share/talia-app/talia serve\n  Before:   talia 1111111, web app \
         1234567, release 0.1.0\nTo go back: stop talia, run this, and start it again:\n    ln -sfn \
         ~/.local/share/talia-apps/1111111 ~/.local/share/talia-app\nIf 0.2.0 has changed the \
         database by then, the one from before belongs back too: see \"How to go back\" in \
         docs/running.md.\nThe talia in /somewhere/talia-linux-x64 is another one and stays as it \
         is.\n"
    );
    assert!(told().ends_with("  Installed talia 0.2.0\n\n"));
    assert_eq!(installed(&machine), "2222222");
    assert!(machine.calls().iter().all(|call| call.contains("show")));
    let back = said.lines().find(|line| line.contains("ln -sfn")).unwrap();
    let mut shell = Program::new("sh");
    let ran = shell
        .args(["-c", back])
        .env("HOME", machine.home())
        .status();
    assert!(ran.unwrap().success());
    assert_eq!(installed(&machine), "1111111");

    // Unpacked by hand into that place, and running.
    let machine = &mut Machine::new();
    of_release(&package(&app(machine), "1111111"), "0.1.0");
    machine.run(Command::AddCommand).await.unwrap();
    let mut path = vec![machine.home().join(".local/bin"), machine.bin()];
    machine.around.path = Some(std::env::join_paths(&path).unwrap());
    let state = state(machine);
    database(&state, HEAD).await;
    let _lock = talia_store::OwnerLock::acquire(&state).unwrap();
    machine.leave_record(std::process::id());
    hub.serve(machine);
    let said = update(machine, fetch).await.unwrap();
    let own = std::process::id();
    let expected = format!(
        "A server started by hand is still running at http://127.0.0.1:{} (pid {own}). Stop it and \
         start it again to pick up 0.2.0: talia serve\nStopping it interrupts anything running in \
         it: agent turns, terminals, remote clients.\n  Before:   talia 1111111, ",
        machine.port
    );
    assert!(said.starts_with(&expected), "{said}");
    assert_eq!(installed(machine), "2222222");
    assert!(apps(machine).join("1111111/talia").is_file());
    path.clear();

    // Data elsewhere is what the next commands are for, too.
    let mut machine = machine_without_service();
    self::hub("0.2.0").serve(&mut machine);
    let fetch = Fetch {
        base_dir: Some(machine.home().join("data")),
        ..asked_for()
    };
    let said = update(&machine, fetch.clone()).await.unwrap();
    let start = "Start it: ~/.local/share/talia-app/talia serve --base-dir ~/data\n";
    assert!(said.starts_with(start), "{said}");
    let page = json!([{"tag_name": "v0.3.0-nightly.20261223.1"}]);
    let none = Hub {
        pages: vec![page.clone(), page, json!([])],
        ..Hub::default()
    };
    none.serve(&mut machine);
    let refused = update(&machine, fetch).await.unwrap_err();
    let again = "talia update --channel nightly --base-dir ~/data`";
    assert!(refused.contains(again), "{refused}");
}

/// What was installed, but not started, is not fetched again.
#[tokio::test]
async fn a_service_that_still_runs_the_version_before_is_restarted() {
    let mut machine = machine().await;
    let new = apps(&machine).join("2222222");
    of_release(&package(&new, "2222222"), "0.2.0");
    std::fs::remove_file(app(&machine)).unwrap();
    symlink("talia-apps/2222222", app(&machine)).unwrap();
    // A shell runs under any name.
    let old = apps(&machine).join("1111111/talia");
    std::fs::remove_file(&old).unwrap();
    std::fs::copy("/bin/sh", &old).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut running = Program::new(&old)
        .args(["-c", "echo ready; read end"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = [0; 6];
    running
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut ready)
        .unwrap();
    machine.set(
        "state",
        &format!(
            "ActiveState=active\nSubState=running\nMainPID={}\n",
            running.id()
        ),
    );
    let mut hub = hub("0.2.0");
    hub.files.clear();
    hub.serve(&mut machine);
    let said = update(&machine, asked_for()).await;
    running.kill().unwrap();
    running.wait().unwrap();
    let said = said.unwrap();
    assert!(
        said.starts_with("talia is updated and runs again."),
        "{said}"
    );
    assert!(told().contains("still running the version before 0.2.0."));
    assert_eq!(count(&machine, "restart talia.service"), 1);
}

/// The two packages of a release have only the usual web app.
#[tokio::test]
async fn a_service_with_another_web_app_is_told_before_anything_is_fetched() {
    let mut machine = machine().await;
    let redesign = app(&machine).join("web-redesign");
    std::fs::create_dir(&redesign).unwrap();
    std::fs::write(redesign.join("index.html"), "").unwrap();
    let mut with = crate::options(&machine);
    with.static_dir = Some(redesign);
    machine.run(Command::Install(with)).await.unwrap();
    let hub = hub("0.2.0");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let refused = update(&machine, asked_for()).await.unwrap_err();
    assert!(
        refused.contains("a release has no web-redesign"),
        "{refused}"
    );
    let beside = "~/.local/share/talia-web-redesign";
    let moved = format!("cp -R ~/.local/share/talia-app/web-redesign/. {beside}\n");
    let install = format!(" --static-dir {beside}\n");
    assert!(
        refused.contains(&moved) && refused.contains(&install),
        "{refused}"
    );
    let elsewhere = Fetch {
        base_dir: Some("/elsewhere".into()),
        ..asked_for()
    };
    let refused = update(&machine, elsewhere).await.unwrap_err();
    assert!(refused.contains("not in /elsewhere"), "{refused}");
    assert_eq!(asked.lock().unwrap().len(), 2);
}

/// One beside the versions is served on, and no update touches it.
#[tokio::test]
async fn a_web_app_beside_the_versions_stays_through_an_update() {
    let mut machine = machine().await;
    let beside = machine.home().join(".local/share/talia-web-redesign");
    std::fs::create_dir_all(&beside).unwrap();
    std::fs::write(beside.join("index.html"), "mine").unwrap();
    let mut with = crate::options(&machine);
    with.static_dir = Some(beside.clone());
    machine.run(Command::Install(with)).await.unwrap();
    hub("0.2.0").serve(&mut machine);
    let said = update(&machine, asked_for()).await.unwrap();
    assert!(said.starts_with("talia is updated"), "{said}");
    assert_eq!(installed(&machine), "2222222");
    let unit = machine.unit().unwrap();
    assert!(unit.contains("talia-web-redesign"), "{unit}");
    let index = std::fs::read_to_string(beside.join("index.html")).unwrap();
    assert_eq!(index, "mine");
    assert_eq!(std::fs::read_dir(&beside).unwrap().count(), 1);
}

#[tokio::test]
async fn a_download_that_breaks_off_goes_on_from_there() {
    let mut machine = machine().await;
    machine.around.terminal = Some(Terminal {
        columns: 100,
        color: false,
    });
    let mut hub = hub("0.2.0");
    hub.cuts = vec![10, 5];
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    update(&machine, asked_for()).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
    let asked = asked.lock().unwrap().clone();
    let ranges: Vec<_> = asked
        .iter()
        .filter(|asked| asked.path.starts_with(&format!("{FILES}/1")))
        .map(|asked| asked.headers.get("range").map(String::as_str))
        .collect();
    assert_eq!(ranges, [None, Some("bytes=10-"), Some("bytes=15-")]);
    assert!(told().contains("100%"));

    // Three times more is enough.
    let machine = &mut self::machine().await;
    let mut hub = self::hub("0.2.0");
    hub.cuts = vec![0; 4];
    hub.serve(machine);
    let refused = update(machine, asked_for()).await.unwrap_err();
    assert!(
        refused.contains("githubusercontent.com broke off"),
        "{refused}"
    );
    assert!(is_untouched(machine));
}

#[tokio::test]
async fn ctrl_c_leaves_nothing_behind() {
    let mut machine = machine().await;
    let reached = Arc::new(Notify::new());
    let mut hub = hub("0.2.0");
    hub.hangs = Some(Arc::clone(&reached));
    hub.clone().serve(&mut machine);
    let staging = apps(&machine).join(".fetching");
    // Of one that was killed.
    std::fs::create_dir(&staging).unwrap();
    std::fs::write(staging.join("download.tar.gz"), "old").unwrap();
    let press = async {
        reached.notified().await;
        let about = staging.metadata().unwrap();
        assert_eq!(about.mode() & 0o777, 0o700);
        let archive = || staging.join("download.tar.gz").metadata().unwrap();
        assert_eq!(archive().mode() & 0o777, 0o600);
        while archive().len() != 10 {
            tokio::task::yield_now().await;
        }
        // Nobody else may work there meanwhile.
        let second = update(&machine, asked_for()).await.unwrap_err();
        assert!(
            second.starts_with("Another install, update or uninstall of talia is at work."),
            "{second}"
        );
        let all = machine.run(Command::RemoveAll { yes: true }).await;
        assert!(all.unwrap_err().to_string().contains("is at work"));
        let new = package(&machine.home().join("new"), "3333333");
        let by_hand = machine.run(Command::Update(new)).await;
        assert!(by_hand.unwrap_err().to_string().contains("is at work"));
        assert!(archive().is_file());
        CTRL_C.with(|pressed| pressed.notify_waiters());
    };
    let (done, ()) = tokio::join!(update(&machine, asked_for()), press);
    assert_eq!(done.unwrap_err(), "Stopped. Nothing was changed.");
    assert!(is_untouched(&machine));

    // While the new version starts.
    hub.hangs = None;
    hub.serve(&mut machine);
    machine.set("next", "ActiveState=active\nSubState=running\nMainPID=1\n");
    machine.around.progress = |what| {
        if what.starts_with("Restarting") {
            CTRL_C.with(|pressed| pressed.notify_waiters());
        }
    };
    let stopped = update(&machine, asked_for()).await.unwrap_err();
    assert!(
        stopped.starts_with("Stopped waiting. talia 2222222")
            && stopped.contains("stays installed, and nothing goes back by itself.")
            && stopped.ends_with(
                "\nTo go back: ~/.local/share/talia-app/talia service update \
                 ~/.local/share/talia-apps/1111111"
            ),
        "{stopped}"
    );
    assert!(!staging.exists());

    // What is wrong with the lock is said.
    let lock = apps(&machine).join(".lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let refused = machine.run(Command::RemoveAll { yes: true }).await;
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.starts_with("Could not lock ") && refused.contains("Is a directory"),
        "{refused}"
    );
}
