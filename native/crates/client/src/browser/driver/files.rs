//! Files between a page and the server that drives it, by the rules of upstream's desktop app: a page
//! is given any file that whoever drives it names (`connectOverCDP` with `isLocal`), and what it
//! downloads goes into the folder that the server names, under a number (`DesktopBrowserHost.ts`,
//! `placeDownload`). The server is this computer's and runs as the person (`app_socket.rs`), so it
//! reaches nothing through this that it does not reach itself.
//!
//! A picker is the server's to answer only while an agent acts on the page. Else it is the person's,
//! and nobody hears of it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use tokio::time::Instant;

use super::{Answer, Driver, Film, MAIN, Order, PLACED, owner, refused, text};
use crate::places::files::mime_of;

/// Upstream's `AGENT_INPUT_WINDOW_MS`: what is downloaded so soon after an agent did something in the
/// page is the agent's, and the person is not offered it.
const AGENTS: Duration = Duration::from_secs(5);
/// Of so many of those times it is still known afterwards.
const MOST_ACTS: usize = 200;
/// A page holds in memory what it is given.
const MOST_GIVEN: u64 = 512 * 1024 * 1024;
const OTHERS: &str = "The page was given other files meanwhile";
const PART: usize = 3 * 1024 * 1024;
/// So much is copied until it is asked again whether it is still wanted.
const COPIED: u64 = 16 * 1024 * 1024;
/// So long may a page take to say which of its fields the picker was for.
const NAMED: Duration = Duration::from_secs(2);

/// What a page downloaded, as the engine tells it.
pub struct Came<'a> {
    pub url: &'a str,
    pub name: &'a str,
    /// Where the engine wrote it. None when it did not end.
    pub path: Option<&'a Path>,
    /// How long ago it began.
    pub took: Duration,
}

struct Picker {
    number: u64,
    is_several: bool,
    /// The engine's own is over, or is about to be.
    is_ended: bool,
}

#[derive(Default)]
pub(super) struct Files {
    /// Which run of the driver's has it. One that ends may do so after the next has begun.
    run: u64,
    /// Whether the page's pickers are the server's to answer.
    pub intercepts: bool,
    /// The one that is being looked at.
    picker: Option<Picker>,
    /// How many times the page was given files.
    given: u64,
    /// Where downloads go, once the server has said it.
    folder: Option<PathBuf>,
    /// Those being written there, and those of them that are not wanted any more.
    under_way: Vec<String>,
    given_up: Vec<String>,
    /// From when to when an agent did something, with the time after it, the last one at the end.
    acted: Vec<(Instant, Instant)>,
    /// The page is recorded for it.
    pub films: bool,
    /// What the page drags is the server's.
    pub drags: bool,
}

/// While the server drives the page.
pub(super) struct Served<'a>(&'a Driver, u64);

impl Drop for Served<'_> {
    fn drop(&mut self) {
        let files = {
            let mut state = self.0.lock();
            if state.files.run != self.1 {
                return;
            }
            std::mem::take(&mut state.files)
        };
        self.0.leaves(files);
    }
}

/// Whether an agent does something with this (`AGENT_INPUT_COMMAND`), and not the server, which looks
/// how the page is.
fn is_act(message: &Value) -> bool {
    let method = text(message, "method");
    method.starts_with("Input.")
        || ["Page.navigate", "Runtime.callFunctionOn"].contains(&method)
        || method == "Runtime.evaluate" && message["params"].get("awaitPromise").is_some()
}

/// A name for a download that no other has.
fn numbered() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("app-{}-{number}", std::process::id())
}

/// Writes a new file that only this person may read, and leaves none that is not whole.
pub(super) fn copy(from: &mut File, to: &Path, is_wanted: impl Fn() -> bool) -> io::Result<()> {
    let mut options = OpenOptions::new();
    let mut file = options.write(true).create_new(true).mode(0o600).open(to)?;
    let copied = loop {
        if !is_wanted() {
            break Err(io::ErrorKind::Interrupted.into());
        }
        match io::copy(&mut from.take(COPIED), &mut file) {
            Ok(0) => break Ok(()),
            Ok(_) => {}
            Err(error) => break Err(error),
        }
    };
    if copied.is_err() {
        let _ = fs::remove_file(to);
    }
    copied
}

/// Of the browser, not of its page.
fn event(method: &str, params: &Value) -> String {
    json!({ "method": method, "params": params }).to_string()
}

struct Given {
    path: PathBuf,
    said: Value,
}

/// What a page is told of a file that it is given.
async fn looked_at(path: &str) -> Result<(Given, u64), String> {
    let failed = |error: io::Error| format!("{path}: {error}");
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(format!("{} is not a whole path", path.display()));
    }
    let found = tokio::fs::metadata(&path).await.map_err(failed)?;
    if found.is_dir() {
        return Err("Folders cannot be uploaded in this tab yet, pass individual files".into());
    }
    // Nothing that waits for somebody to write, or never ends.
    if !found.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    let name = { path.file_name() }.map(|name| name.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    let changed = { found.modified().ok() }
        .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|since| u64::try_from(since.as_millis()).unwrap_or_default());
    let said = json!({ "name": name, "type": mime_of(&name), "changed": changed });
    Ok((Given { path, said }, found.len()))
}

impl Driver {
    pub(super) fn serves_files(&self) -> Served<'_> {
        let (run, before) = {
            let mut state = self.lock();
            let run = state.number();
            let new = Files {
                run,
                ..Files::default()
            };
            (run, std::mem::replace(&mut state.files, new))
        };
        self.leaves(before);
        Served(self, run)
    }

    /// The page could open no other picker, if the server's stayed.
    fn leaves(&self, files: Files) {
        if files.picker.is_some_and(|picker| !picker.is_ended) {
            self.order(Order::NoFiles);
        }
        // Nobody would end it.
        if files.films {
            self.order(Order::Film(0, Film::Drop));
        }
        // The person's own presses would be kept from the page.
        if files.drags {
            self.leaves_drag();
        }
    }

    /// Hears each message of the server's before it is done.
    pub(super) fn notes(&self, message: &Value) {
        if !is_act(message) {
            return;
        }
        let now = Instant::now();
        let acted = &mut self.lock().files.acted;
        match acted.last_mut().filter(|(_, until)| *until >= now) {
            Some((_, until)) => *until = now + AGENTS,
            None => acted.push((now, now + AGENTS)),
        }
        if acted.len() > MOST_ACTS {
            acted.remove(0);
        }
    }

    // What a page is given.

    pub(super) async fn gives(&self, given: &Value) -> Answer {
        let object = &given["objectId"];
        let of = owner(object)?;
        let paths = { given["files"].as_array().into_iter().flatten() }.filter_map(Value::as_str);
        let (mut files, mut size) = (Vec::new(), 0);
        for path in paths {
            let (file, more) = looked_at(path).await?;
            size += more;
            files.push(file);
        }
        if size > MOST_GIVEN {
            let most = MOST_GIVEN / 1024 / 1024;
            return Err(format!(
                "A page in this tab takes {most} MB at once at most"
            ));
        }
        // An agent that gave up on a slow one tries again: the page gets only the last.
        let number = {
            let files = &mut self.lock().files;
            files.given += 1;
            files.given
        };
        let is_last = || self.lock().files.given == number;
        let said: Vec<_> = files.iter().map(|file| file.said.clone()).collect();
        let order = json!({ "do": "takes", "object": object, "files": said });
        let upload = self.ask(of, order).await?;
        let sent = self.hands_out(&files, of, &upload, &is_last).await;
        let last = if sent.is_ok() { "gives" } else { "drops" };
        let ended = self.ask(of, json!({ "do": last, "upload": upload })).await;
        sent.and(ended).map(|_| json!({}))
    }

    /// The bytes of the files, a part at a time.
    async fn hands_out(
        &self,
        files: &[Given],
        of: &str,
        upload: &Value,
        is_last: &(dyn Fn() -> bool + Sync),
    ) -> Answer {
        let mut left = MOST_GIVEN;
        for (at, file) in files.iter().enumerate() {
            let failed = |error: io::Error| format!("{}: {error}", file.path.display());
            let mut bytes = tokio::fs::File::open(&file.path).await.map_err(failed)?;
            loop {
                let mut part = Vec::with_capacity(PART);
                let mut some = (&mut bytes).take(PART as u64);
                let read = some.read_to_end(&mut part).await.map_err(failed)?;
                if read == 0 {
                    break;
                }
                // It may have grown since.
                left = left.checked_sub(read as u64).ok_or("The file grows")?;
                if !is_last() {
                    return refused(OTHERS);
                }
                let order = json!({
                    "do": "part", "upload": upload, "file": at, "bytes": STANDARD.encode(&part),
                });
                self.ask(of, order).await?;
            }
        }
        match is_last() {
            true => Ok(Value::Null),
            false => refused(OTHERS),
        }
    }

    // The page's picker.

    /// The page has opened a picker, for several files or one. Whether it is the server's to answer,
    /// and not the person's.
    #[must_use]
    pub fn wants_files(&self, is_several: bool) -> bool {
        {
            let mut state = self.lock();
            if !state.files.intercepts {
                // The engine has ended the one before. What is still to come of that one would else
                // be taken for this one's.
                state.files.picker = None;
                state.orders.retain(|order| *order != Order::NoFiles);
                return false;
            }
            let number = state.number();
            state.files.picker = Some(Picker {
                number,
                is_several,
                is_ended: false,
            });
        }
        self.0.picks.notify_one();
        true
    }

    /// The engine's own picker ends with nothing chosen, and says so to the field that it was for:
    /// that tells which one it is, and the page does not hear it.
    pub(super) async fn picked(&self) {
        let (number, frames) = {
            let state = self.lock();
            let Some(picker) = &state.files.picker else {
                return;
            };
            let frames = state.docs.iter().map(|doc| doc.of.clone());
            (picker.number, frames.collect::<Vec<_>>())
        };
        let hides = frames
            .iter()
            .map(|of| self.ask(of, json!({ "do": "hides" })));
        let all = futures_util::future::join_all(hides);
        let _ = tokio::time::timeout(PLACED, all).await;
        let is_this = |picker: &&mut Picker| picker.number == number;
        // A later one has taken its place, and ends with its own turn.
        {
            let mut state = self.lock();
            match state.files.picker.as_mut().filter(is_this) {
                Some(picker) => picker.is_ended = true,
                None => return,
            }
            state.orders.push_back(Order::NoFiles);
        }
        (self.0.wake)();
        tokio::time::sleep(NAMED).await;
        let picker = &mut self.lock().files.picker;
        picker.take_if(|picker| picker.number == number);
    }

    /// The field of the picker.
    pub(super) fn picks(&self, frame: &str, node: i64) {
        let picker = self.lock().files.picker.take_if(|picker| picker.is_ended);
        let Some(picker) = picker else { return };
        let mode = if picker.is_several {
            "selectMultiple"
        } else {
            "selectSingle"
        };
        let opened = json!({ "frameId": frame, "backendNodeId": node, "mode": mode });
        self.says("Page.fileChooserOpened", &opened);
    }

    // What a page downloads.

    pub(super) fn downloads_into(&self, given: &Value) -> Answer {
        let folder = PathBuf::from(text(given, "downloadPath"));
        let is_wanted = given["behavior"] != "deny" && given["eventsEnabled"] == true;
        if is_wanted && !folder.is_absolute() {
            return refused("The folder for downloads is not a whole path");
        }
        self.lock().files.folder = is_wanted.then_some(folder);
        Ok(json!({}))
    }

    pub(super) fn gives_up(&self, guid: &str) {
        let files = &mut self.lock().files;
        if files.under_way.iter().any(|one| one == guid) {
            files.given_up.push(guid.to_owned());
        }
    }

    /// The server gets what the page downloaded. True when an agent did it: else it is the person's
    /// as well.
    pub fn downloaded(&self, came: &Came<'_>) -> bool {
        let guid = numbered();
        let (folder, is_agents) = {
            let files = &mut self.lock().files;
            let Some(folder) = files.folder.clone() else {
                return false;
            };
            files.under_way.push(guid.clone());
            let began = Instant::now().checked_sub(came.took);
            let is_agents = began.is_some_and(|began| {
                let is = |(from, until): &(Instant, Instant)| *from <= began && began <= *until;
                files.acted.iter().any(is)
            });
            (folder, is_agents)
        };
        let begins = json!({
            "frameId": MAIN, "guid": guid, "url": came.url, "suggestedFilename": came.name,
        });
        (self.0.to_server)(event("Browser.downloadWillBegin", &begins));
        // Opened now: the engine's own copy may go before it is read.
        let file = came.path.and_then(|path| File::open(path).ok());
        let Some(mut file) = file else {
            self.ends(&guid, None);
            return is_agents;
        };
        let driver = self.clone();
        // It may be a large one, and here is the thread that draws.
        std::thread::spawn(move || {
            let to = folder.join(&guid);
            let is_wanted = || {
                let files = &driver.lock().files;
                let is = |all: &[String]| all.contains(&guid);
                is(&files.under_way) && !is(&files.given_up)
            };
            let is_whole = copy(&mut file, &to, is_wanted).is_ok();
            driver.ends(&guid, is_whole.then_some(&to));
        });
        is_agents
    }

    /// A download is over: where it lies, if it is whole.
    fn ends(&self, guid: &str, file: Option<&Path>) {
        // Another connection of the server's knows nothing of it.
        let (is_known, is_given_up) = {
            let files = &mut self.lock().files;
            let before = files.under_way.len();
            files.under_way.retain(|one| one != guid);
            let is_known = files.under_way.len() < before;
            let gone = files.given_up.extract_if(.., |one| one == guid);
            (is_known, gone.count() > 0)
        };
        let is_wanted = is_known && !is_given_up;
        if let Some(path) = file.filter(|_| !is_wanted) {
            let _ = fs::remove_file(path);
        }
        if is_known {
            let is_there = file.is_some() && is_wanted;
            let state = if is_there { "completed" } else { "canceled" };
            let ended =
                json!({ "guid": guid, "state": state, "receivedBytes": 0, "totalBytes": 0 });
            (self.0.to_server)(event("Browser.downloadProgress", &ended));
        }
    }
}
