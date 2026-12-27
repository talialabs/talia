//! SnapShots: a picture of a window, taken by the system, for the message being written
//! (`apps/desktop/src/snapShot`). One way of taking it per desktop, each in a file of its own, all
//! behind [`Desktop`].

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::Refusal;

pub mod app_text;
pub mod linux;
pub mod mac;
mod mac_text;

/// The most of a name, as the contract bounds it.
const APP_NAME: usize = 255;
const TITLE: usize = 1_000;

/// What was taken, before it is a part of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taken {
    pub png: Vec<u8>,
    /// Empty when the desktop does not say.
    pub app_name: String,
    pub window_title: String,
    pub app_identifier: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// The person gave the capture up.
    #[error("Snapshot was cancelled.")]
    Cancelled,
    #[error("Your desktop did not allow the snapshot.")]
    Refused,
    #[error("The active window is not available for capture.")]
    NoWindow,
    /// Something has to be set up first; the words say what (`CaptureSetupRequiredError`).
    #[error("{0} Open Settings → SnapShots to continue setup.")]
    Setup(String),
    /// What went wrong underneath is for the log; a person is told the web app's words.
    #[error("Could not capture the active window.")]
    Failed(String),
}

/// What a capture is asked with.
#[derive(Debug, Clone)]
pub struct Ask {
    /// A folder of this app's own, for the file a program writes.
    pub folder: PathBuf,
    /// A random id, for the name of that file.
    pub id: String,
    /// Set while the capture runs: the app takes no second one meanwhile. [`answer`] clears it.
    pub running: Arc<AtomicBool>,
    /// This app, when the person asked from inside it: its windows are passed over.
    pub not_process: Option<u32>,
    /// Whether to show which window was taken.
    pub flash: bool,
    /// Whether to read the window's text too (`snapShotIncludeAccessibility`): only where the
    /// system has allowed it.
    pub text: bool,
}

/// One desktop's way of taking a picture. It blocks: not for the thread that draws.
pub trait Desktop: std::fmt::Debug + Send + Sync {
    /// # Errors
    /// When nothing was taken.
    fn take(&self, ask: &Ask) -> Result<Taken, Failure>;

    /// The picture, the app's icon, and what the window says where [`Ask::text`] asks for it
    /// and it could be read.
    ///
    /// # Errors
    /// When nothing was taken.
    fn take_with_text(&self, ask: &Ask) -> Result<(Taken, Option<app_text::Context>), Failure> {
        Ok((self.take(ask)?, None))
    }

    /// Whether it can read a window's text at all (macOS, behind Accessibility).
    fn can_read_text(&self) -> bool {
        false
    }

    /// Whether reading a window's text waits for the system's leave. It does unless a desktop says
    /// otherwise: only a stand-in of a scene does, so that drawing it gives nobody else a leave.
    fn text_needs_leave(&self) -> bool {
        true
    }

    /// Whether the system asks the person to allow looking at their screen first (macOS).
    fn needs_screen_recording(&self) -> bool {
        false
    }

    /// Whether it can light up the window it took (`snapShotFlash`).
    fn can_flash(&self) -> bool {
        false
    }

    /// The Linux desktop, whose page has a set-up of its own. None elsewhere.
    fn linux(&self) -> Option<&linux::Env> {
        None
    }
}

/// The way of the system this app runs on: a Mac, or a Linux session on Wayland.
#[must_use]
pub fn desktop() -> Option<Box<dyn Desktop>> {
    if cfg!(target_os = "macos") {
        return Some(Box::new(mac::Mac::system()));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let env = linux::Env::from_process();
        if linux::wayland(&env) {
            return Some(Box::new(linux::Linux { env }));
        }
    }
    None
}

/// What the files a capture writes are called.
const FILE: &str = "talia-snapshot-";
/// Older than this, a capture's file belongs to no capture that still runs.
const LEFT: Duration = Duration::from_secs(120);

/// What the folders are called in which Niri's and Hyprland's captures write their picture.
#[cfg(all(unix, not(target_os = "macos")))]
const FOLDERS: [&str; 2] = ["talia-niri-", "talia-hyprland-"];

/// One of those folders, left behind: its picture, and then the folder if nothing else is in it.
/// The temporary folder is everybody's, so only a real folder of this user's is looked into, and
/// no link is followed.
#[cfg(all(unix, not(target_os = "macos")))]
fn sweep_capture(folder: &Path, data: &std::fs::Metadata) {
    use std::os::unix::fs::MetadataExt as _;
    if data.is_dir() && data.uid() == rustix::process::getuid().as_raw() {
        std::fs::remove_file(folder.join("capture.png")).ok();
        std::fs::remove_dir(folder).ok();
    }
}

/// Removes the pictures that an earlier run of the app left in `folder` by ending in the middle
/// of a capture.
pub fn sweep(folder: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let ours = name.to_str().is_some_and(|name| {
            name.starts_with(FILE) && Path::new(name).extension().is_some_and(|e| e == "png")
        });
        // Of a link itself, not of what it points to.
        let Ok(data) = entry.metadata() else {
            continue;
        };
        let written = data.modified().ok();
        let old = written.and_then(|at| now.duration_since(at).ok());
        if old.is_none_or(|old| old <= LEFT) {
            continue;
        }
        if ours {
            std::fs::remove_file(entry.path()).ok();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if FOLDERS.iter().any(|prefix| {
            let name = name.to_str();
            name.is_some_and(|name| name.starts_with(prefix))
        }) {
            sweep_capture(&entry.path(), &data);
        }
    }
}

/// At most `most` UTF-16 units, as the contract counts, without half a character or a NUL.
fn bounded(text: &str, most: usize) -> String {
    let mut units = 0;
    text.trim()
        .chars()
        .filter(|&c| c != '\0')
        .take_while(|c| {
            units += c.len_utf16();
            units <= most
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The name of the attached picture, from when it was taken (`window-…`).
#[must_use]
pub fn file_name(captured_at: &str) -> String {
    format!("window-{}.png", captured_at.replace(':', "-"))
}

/// What the message says about the picture (`SnapShotSource`).
#[must_use]
pub fn source(taken: &Taken, captured_at: &str) -> Value {
    let title = bounded(&taken.window_title, TITLE);
    let mut app = bounded(&taken.app_name, APP_NAME);
    if app.is_empty() {
        app = bounded(&title, APP_NAME);
    }
    if app.is_empty() {
        app = "Window".to_owned();
    }
    let mut source = json!({
        "kind": "snap-shot",
        "capturedAt": captured_at,
        "appName": app,
        "windowTitle": title,
    });
    let identifier = taken
        .app_identifier
        .as_deref()
        .map(|id| bounded(id, APP_NAME));
    if let Some(identifier) = identifier.filter(|id| !id.is_empty()) {
        source["appIdentifier"] = identifier.into();
    }
    source
}

struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Takes a picture and says it as the answer of an [`Action::SnapShot`].
///
/// # Errors
/// When nothing was taken. The tag is `cancelled` when the person closed the system's chooser,
/// which is not a failure to report.
///
/// [`Action::SnapShot`]: crate::client::Action::SnapShot
pub fn answer(desktop: &dyn Desktop, ask: &Ask, captured_at: &str) -> Result<Value, Refusal> {
    // Cleared however the capture ends, or no other one could ever begin.
    let taken = {
        let _running = Running(&ask.running);
        desktop.take_with_text(ask)
    };
    match taken {
        Ok((taken, read)) => {
            let mut source = source(&taken, captured_at);
            if let Some(read) = read {
                read.put(&mut source);
            }
            Ok(json!({
                "png": STANDARD.encode(&taken.png),
                "name": file_name(captured_at),
                "source": source,
            }))
        }
        Err(failure) => {
            if let Failure::Failed(why) = &failure {
                eprintln!("talia: no SnapShot: {why}");
            }
            let cancelled = matches!(failure, Failure::Cancelled);
            Err(Refusal {
                tag: if cancelled { "cancelled" } else { "" }.to_owned(),
                text: failure.to_string(),
            })
        }
    }
}

/// The PNG of the app's icon in a picture's source.
#[must_use]
pub fn icon_png(source: &Value) -> Option<Vec<u8>> {
    let url = source["appIconDataUrl"].as_str()?;
    STANDARD.decode(url.strip_prefix(ICON)?).ok()
}

/// How an icon's data URL begins.
const ICON: &str = "data:image/png;base64,";

/// The picture of an answer, as it was taken: it is not yet brought to what the server takes.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub name: String,
    pub png: Vec<u8>,
    pub source: Arc<Value>,
}

#[must_use]
pub fn shot(answer: &Value) -> Option<Shot> {
    Some(Shot {
        name: answer["name"].as_str()?.to_owned(),
        png: STANDARD.decode(answer["png"].as_str()?).ok()?,
        source: Arc::new(answer["source"].clone()),
    })
}

/// The width and height in a PNG's header; none for what is not a PNG.
#[must_use]
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let head = png.get(..24)?;
    if !head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    Some((number(16)?, number(20)?))
}

/// Runs a program to its end, with `input` for it to read, and gives what it printed. It is
/// stopped when it has not ended in `limit`.
pub(crate) fn run(
    program: &Path,
    args: &[&str],
    input: &str,
    limit: Duration,
) -> Result<String, String> {
    let name = program.display();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{name}: {error}"))?;
    if let Some(mut pipe) = child.stdin.take() {
        // A program that does not read it says so by how it ends.
        std::io::Write::write_all(&mut pipe, input.as_bytes()).ok();
    }
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(pipe) = pipe {
                // Room for the elements of a large window.
                pipe.take(16 << 20).read_to_end(&mut text).ok();
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let err = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(10));
            }
            ended => {
                child.kill().ok();
                child.wait().ok();
                return Err(match ended {
                    Err(error) => format!("{name}: {error}"),
                    Ok(_) => format!("{name} did not end"),
                });
            }
        }
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    if status.success() {
        Ok(out)
    } else {
        Err(format!("{name} ended with {status}: {}", err.trim()))
    }
}
