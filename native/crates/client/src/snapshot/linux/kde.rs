//! KDE Plasma (`KdeSnapShot.ts`, `native/kde-snap-shot/src/main.rs`).
//!
//! KWin takes a window's picture only for a program whose own desktop entry asks for it, by the
//! program's path. So talia puts a copy of itself in one place of its own, with such an entry,
//! when the person presses Install, and runs that copy for each picture ([`helper`]). Nothing
//! here runs a shell.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune_dbus::{
    CallContext, Connection, Decoder, EncodedBody, Error, Interface, MethodError, PollSource,
    Value, VarDict,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::act::fresh;
use super::portal::read_png;
use super::setup::{Helper, HelperStatus};
use super::take::{CALL, connect};
use super::{Env, MAX_PNG_BYTES};
use crate::snapshot::{Ask, Failure, Taken, run};

/// The first argument of the app when it is started as the helper.
pub const ARG: &str = "--kde-snapshot";

const EXECUTABLE: &str = "talia-kde-snapshot";
const DESKTOP_FILE: &str = "dev.talialabs.talia.KdeCapture.desktop";
const MARKER: &str = "X-Talia-Capture-Helper=true";
const SCREENSHOT: &str = "org.kde.KWin.ScreenShot2";
const SCREENSHOT_PATH: &str = "/org/kde/KWin/ScreenShot2";
const KWIN: &str = "org.kde.KWin";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const REPLY_PATH: &str = "/dev/talialabs/talia/KdeCapture";
const REPLY_NAME: &str = "dev.talialabs.talia.KdeCapture";
const LIMIT: Duration = Duration::from_secs(20);
/// KWin's own limit on an answer.
const DEADLINE: Duration = Duration::from_secs(5);
const MAX_RAW: usize = 128 * 1024 * 1024;

/// The version of KWin's screenshot interface; none when KWin has none.
pub fn version(bus: &Connection) -> Result<Option<u32>, Failure> {
    let said = bus.call::<_, VarDict>(
        Some(SCREENSHOT),
        SCREENSHOT_PATH,
        Some(PROPERTIES),
        "GetAll",
        &(SCREENSHOT,),
        CALL,
    );
    match said {
        Ok(mut properties) => Ok(properties
            .remove("Version")
            .and_then(|value| u32::try_from(value).ok())),
        Err(error)
            if error
                .error_name()
                .is_some_and(rune_dbus::is_unavailable_error_name) =>
        {
            Ok(None)
        }
        Err(error) => Err(Failure::Failed(format!("KWin: {error}"))),
    }
}

/// The copy that is run, and its desktop entry.
fn paths(env: &Env) -> (PathBuf, PathBuf) {
    let data = env.data_home();
    (
        data.join("talia/kde-capture").join(EXECUTABLE),
        data.join("applications").join(DESKTOP_FILE),
    )
}

/// The program that is copied: this app itself.
fn source(env: &Env) -> Option<PathBuf> {
    match &env.tools {
        Some(tools) => Some(tools.join("talia-native")),
        None => std::env::current_exe().ok(),
    }
}

/// `escapeDesktopEntryExecArgument`: a value of `Exec` is unescaped twice.
pub(super) fn exec_argument(value: &str) -> String {
    let quoted = value
        .replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{quoted}\"")
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn entry(executable: &str) -> String {
    [
        "[Desktop Entry]".to_owned(),
        "Type=Application".to_owned(),
        "Name=talia SnapShots".to_owned(),
        "NoDisplay=true".to_owned(),
        format!("Exec={} {ARG} check", exec_argument(executable)),
        // KService reads this as a list of KConfig's, not an XDG `;` list.
        format!("X-KDE-DBUS-Restricted-Interfaces={SCREENSHOT}"),
        MARKER.to_owned(),
        String::new(),
    ]
    .join("\n")
}

/// The file at `path`, open, if it is there; a link or anything else in its place is refused.
fn regular(path: &Path) -> Result<Option<std::fs::File>, String> {
    let data = match std::fs::symlink_metadata(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !data.is_file() {
        return Err(
            "Capture helper files must be regular files. Remove the conflicting link before trying \
             again."
                .to_owned(),
        );
    }
    std::fs::File::open(path)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// Whether two files hold the same; they are large.
fn same(mut one: std::fs::File, mut other: std::fs::File) -> std::io::Result<bool> {
    let length = one.metadata()?.len();
    if length != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    let mut left = length;
    while left > 0 {
        let part = usize::try_from(left).unwrap_or(usize::MAX).min(a.len());
        one.read_exact(&mut a[..part])?;
        other.read_exact(&mut b[..part])?;
        if a[..part] != b[..part] {
            return Ok(false);
        }
        left -= part as u64;
    }
    Ok(true)
}

fn says(status: HelperStatus, message: impl Into<String>) -> Helper {
    Helper {
        status,
        message: message.into(),
    }
}

const MISSING: &str = "The capture helper is missing from this build. Update or reinstall talia.";

/// Whether KDE lets talia capture (`KdeCaptureSetup.state`).
#[must_use]
pub fn state(env: &Env) -> Helper {
    look(env).unwrap_or_else(|why| says(HelperStatus::Error, why))
}

fn look(env: &Env) -> Result<Helper, String> {
    let (executable, desktop) = paths(env);
    let (Some(installed), Some(mut kept)) = (regular(&executable)?, regular(&desktop)?) else {
        return Ok(says(
            HelperStatus::NotInstalled,
            "Install the bundled helper to capture the window you're using without a picker.",
        ));
    };
    let bundle = source(env)
        .and_then(|source| std::fs::File::open(source).ok())
        .ok_or(MISSING)?;
    let mut text = String::new();
    (&mut kept)
        .take(64 * 1024)
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    let current = same(installed, bundle).map_err(|error| error.to_string())?;
    let entry_is_ours = text == entry(&executable.to_string_lossy());
    // An update of talia: the entry that gave the leave still names the same path, so the new
    // program takes the old one's place and nothing has to be asked again.
    if !entry_is_ours || (!current && put_program(env, &executable).is_err()) {
        return Ok(says(
            HelperStatus::UpdateRequired,
            "Update the bundled capture helper to continue.",
        ));
    }
    ask_helper(&executable, &["check"])?;
    Ok(says(
        HelperStatus::Ready,
        "KDE capture access is ready. Next, choose your shortcut.",
    ))
}

/// Runs the installed copy.
fn ask_helper(executable: &Path, args: &[&str]) -> Result<String, String> {
    let args: Vec<&str> = std::iter::once(ARG).chain(args.iter().copied()).collect();
    run(executable, &args, "", LIMIT).map_err(|why| {
        if why.contains("NoAuthorized") {
            return "KDE hasn't granted capture access. Reinstall the capture helper in setup, then \
                    try again."
                .to_owned();
        }
        // What the helper wrote, without the program and how it ended.
        why.split_once(" ended with exit status: ")
            .and_then(|(_, rest)| rest.split_once(": "))
            .map(|(_, said)| said.trim().to_owned())
            .filter(|said| !said.is_empty())
            .unwrap_or_else(|| {
                "The KDE capture helper did not respond. Reopen capture setup and check access."
                    .to_owned()
            })
    })
}

/// The picture of the window in front, and what KWin says of it.
pub fn take(env: &Env, _ask: &Ask) -> Result<Taken, Failure> {
    #[derive(Deserialize)]
    struct Said {
        window: Option<Window>,
    }
    let stands = state(env);
    if stands.status != HelperStatus::Ready {
        return Err(Failure::Setup(stands.message));
    }
    let (executable, _) = paths(env);
    let failed = |why: String| Failure::Failed(why);
    let runtime = env.runtime_dir.clone().unwrap_or_else(std::env::temp_dir);
    let folder = fresh(&runtime, "talia-kde-capture-").map_err(|why| failed(why.to_string()))?;
    let taken = (|| {
        let path = folder.to_str().ok_or_else(|| failed("a folder".into()))?;
        let said = ask_helper(&executable, &["capture", path]).map_err(failed)?;
        let said: Said = serde_json::from_str(&said)
            .map_err(|error| failed(format!("the helper's answer: {error}")))?;
        let png = read_png(&folder.join("capture.png"))?;
        let window = said.window.unwrap_or_default();
        Ok(Taken {
            png,
            window_title: window.title,
            app_name: window.app_name,
            app_identifier: Some(window.app_identifier).filter(|id| !id.is_empty()),
        })
    })();
    std::fs::remove_dir_all(&folder).ok();
    taken
}

/// Copies `bundle` into `staging` and puts it at `executable` whole.
fn copy_program(bundle: &Path, staging: &Path, executable: &Path) -> std::io::Result<()> {
    let staged = staging.join(EXECUTABLE);
    std::fs::copy(bundle, &staged)?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&staged, executable)
}

/// The installed program, brought to the one of now.
fn put_program(env: &Env, executable: &Path) -> std::io::Result<()> {
    let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let bundle = source(env).ok_or_else(missing)?;
    let folder = executable.parent().ok_or_else(missing)?;
    let staging = fresh(folder, ".install-")?;
    let done = copy_program(&bundle, &staging, executable);
    std::fs::remove_dir_all(&staging).ok();
    done
}

/// Puts the helper and its entry in place.
pub(super) fn install(env: &Env) -> Result<(), String> {
    change(env, true)
}

pub(super) fn remove(env: &Env) -> Result<(), String> {
    change(env, false)
}

fn change(env: &Env, install: bool) -> Result<(), String> {
    let (executable, desktop) = paths(env);
    let mut ours = String::new();
    let there = regular(&desktop)?;
    let had_entry = there.is_some();
    if let Some(file) = there {
        file.take(64 * 1024)
            .read_to_string(&mut ours)
            .map_err(|error| error.to_string())?;
        if !ours.lines().any(|line| line == MARKER) {
            return Err(
                "Another desktop entry uses the capture helper's name. Rename it before \
                 continuing."
                    .to_owned(),
            );
        }
    }
    let folder = executable.parent().ok_or(MISSING)?;
    match std::fs::symlink_metadata(folder) {
        Ok(data) if !data.is_dir() => {
            return Err("The capture helper directory is not a regular directory.".to_owned());
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    drop(regular(&executable)?);
    if install {
        write(env, &executable, &desktop)?;
    } else {
        if had_entry {
            std::fs::remove_file(&desktop).map_err(|error| error.to_string())?;
        }
        match std::fs::remove_file(&executable) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => {}
        }
    }
    refresh(env)
}

fn write(env: &Env, executable: &Path, desktop: &Path) -> Result<(), String> {
    let bundle = source(env)
        .filter(|source| source.is_file())
        .ok_or(MISSING)?;
    let folder = executable.parent().ok_or(MISSING)?;
    let entries = desktop.parent().ok_or(MISSING)?;
    let failed = |error: std::io::Error| format!("The helper could not be installed: {error}");
    std::fs::create_dir_all(folder).map_err(failed)?;
    std::fs::create_dir_all(entries).map_err(failed)?;
    let staging = fresh(folder, ".install-").map_err(failed)?;
    let staged_entry = staging.join(DESKTOP_FILE);
    let staged_entry_beside = entries.join(format!(
        "{DESKTOP_FILE}.{}.tmp",
        staging.file_name().unwrap_or_default().to_string_lossy()
    ));
    let done = (|| {
        copy_program(&bundle, &staging, executable)?;
        let text = entry(&executable.to_string_lossy());
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&staged_entry_beside)?;
        file.write_all(text.as_bytes())?;
        std::fs::rename(&staged_entry_beside, desktop)
    })();
    std::fs::remove_file(&staged_entry_beside).ok();
    std::fs::remove_file(&staged_entry).ok();
    std::fs::remove_dir_all(&staging).ok();
    done.map_err(failed)
}

/// KService must see the entry before KWin checks the program.
fn refresh(env: &Env) -> Result<(), String> {
    run(
        &env.program("kbuildsycoca6"),
        &["--noincremental"],
        "",
        LIMIT,
    )
    .map_err(|_| {
        "KDE couldn't register the capture helper. Make sure KDE's service tools (kbuildsycoca6) \
         are installed, then reinstall the helper."
            .to_owned()
    })?;
    // Plasma's own session may search other places: once more in its environment, if it can.
    run(
        &env.program("systemd-run"),
        &[
            "--user",
            "--quiet",
            "--wait",
            "--collect",
            "--pipe",
            "--service-type=exec",
            "kbuildsycoca6",
            "--noincremental",
        ],
        "",
        LIMIT,
    )
    .ok();
    Ok(())
}

// ---- The helper: what the installed copy does ----

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    #[serde(default)]
    id: String,
    title: String,
    app_name: String,
    app_identifier: String,
    #[serde(default)]
    process_id: u32,
    #[serde(default)]
    bounds: Bounds,
    #[serde(default)]
    client_bounds: Bounds,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
struct Bounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// The title without the spinner a command-line program puts in front of it.
fn capture_title(title: &str) -> &str {
    let title = title.trim();
    let mut chars = title.chars();
    if matches!(
        chars.next(),
        Some('⠋' | '⠙' | '⠹' | '⠸' | '⠼' | '⠴' | '⠦' | '⠧' | '⠇' | '⠏')
    ) && chars.clone().next().is_some_and(char::is_whitespace)
    {
        let label = chars.as_str().trim_start();
        if !label.is_empty() {
            return label;
        }
    }
    title
}

impl Window {
    /// Whether what was photographed is still the window that was named.
    fn still(&self, now: &Self) -> bool {
        self.id == now.id
            && self.process_id == now.process_id
            && self.app_identifier == now.app_identifier
            && self.app_name == now.app_name
            && self.bounds == now.bounds
            && self.client_bounds == now.client_bounds
            && capture_title(&self.title) == capture_title(&now.title)
    }
}

/// What KWin's script calls back with.
#[derive(Default)]
struct Answer {
    /// The unique name of KWin, while a script runs.
    from: Option<String>,
    said: Option<String>,
}

struct Reply(Arc<Mutex<Answer>>);

impl Interface for Reply {
    fn name(&self) -> &'static str {
        REPLY_NAME
    }

    fn call(
        &self,
        ctx: &CallContext<'_>,
        member: &str,
        args: &mut Decoder<'_>,
    ) -> Result<EncodedBody, MethodError> {
        if member != "Reply" {
            return Err(MethodError::unknown_method(member));
        }
        let Ok(mut answer) = self.0.lock() else {
            return Err(MethodError::failed("no script is running"));
        };
        if answer.from.is_none() || answer.from.as_deref() != ctx.sender() {
            return Err(MethodError::failed("not KWin"));
        }
        let value = <String as rune_dbus::DbusDecode>::decode(args)
            .map_err(|_| MethodError::invalid_args("a string"))?;
        if value.len() > 64 * 1024 {
            return Err(MethodError::invalid_args("oversized window metadata"));
        }
        answer.said.get_or_insert(value);
        Ok(EncodedBody::empty())
    }
}

/// Runs `body` inside KWin and gives what it passed to `reply`.
fn script(
    bus: &Connection,
    answer: &Mutex<Answer>,
    folder: &Path,
    body: &str,
) -> Result<String, String> {
    let said = |error: Error| error.to_string();
    let owner: String = bus
        .call(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(KWIN,),
            DEADLINE,
        )
        .map_err(said)?;
    let lock = || answer.lock().map_err(|_| "a script".to_owned());
    *lock()? = Answer {
        from: Some(owner),
        said: None,
    };
    let path = folder.join("window.js");
    let name = format!("talia-capture-{}", std::process::id());
    let destination = json!(bus.unique_name().ok_or("no name on the bus")?);
    let source = format!(
        "function reply(value) {{ callDBus({destination}, '{REPLY_PATH}', '{REPLY_NAME}', \
         'Reply', JSON.stringify(value)); }}\ntry {{ {body} }} catch (error) {{ reply({{error: \
         String(error)}}); }}"
    );
    std::fs::write(&path, source).map_err(|error| error.to_string())?;
    let path_name = path.to_str().ok_or("a script path")?;
    let scripting = "org.kde.kwin.Scripting";
    let done = (|| {
        let id: i32 = bus
            .call(
                Some(KWIN),
                "/Scripting",
                Some(scripting),
                "loadScript",
                &(path_name, name.as_str()),
                DEADLINE,
            )
            .map_err(said)?;
        if id < 0 {
            return Err("KWin could not load the capture helper script".to_owned());
        }
        let run = bus.call::<_, ()>(
            Some(KWIN),
            &format!("/Scripting/Script{id}"),
            Some("org.kde.kwin.Script"),
            "run",
            &(),
            DEADLINE,
        );
        let waited = run.map_err(said).and_then(|()| {
            let started = Instant::now();
            loop {
                if let Some(value) = lock()?.said.take() {
                    return Ok(value);
                }
                let left = DEADLINE
                    .checked_sub(started.elapsed())
                    .ok_or("KWin did not answer")?;
                let mut waiting = [PollSource::read(bus.as_fd())];
                rune_dbus::poll_until(&mut waiting, Instant::now().checked_add(left))
                    .map_err(said)?;
                bus.pump_incoming().map_err(said)?;
            }
        });
        bus.call::<_, bool>(
            Some(KWIN),
            "/Scripting",
            Some(scripting),
            "unloadScript",
            &(name.as_str(),),
            DEADLINE,
        )
        .ok();
        waited
    })();
    lock()?.from = None;
    std::fs::remove_file(&path).ok();
    done
}

fn window(
    bus: &Connection,
    answer: &Mutex<Answer>,
    folder: &Path,
    id: Option<&str>,
) -> Result<Option<Window>, String> {
    let selector = id.map_or_else(
        || "workspace.activeWindow".to_owned(),
        |id| {
            format!(
                "workspace.windowList().find(w => String(w.internalId) === {})",
                json!(id)
            )
        },
    );
    let value = script(
        bus,
        answer,
        folder,
        &format!(
            "function bounds(rect) {{ return {{ x: Math.round(rect.x), y: Math.round(rect.y), \
             width: Math.round(rect.width), height: Math.round(rect.height) }}; }}
             const w = {selector}; reply(!w ? null : {{ id: String(w.internalId), title: w.caption, \
             appName: w.resourceClass || w.desktopFileName || 'Application', appIdentifier: \
             w.desktopFileName || w.resourceClass || '', processId: w.pid, bounds: \
             bounds(w.frameGeometry), clientBounds: bounds(w.clientGeometry) }});"
        ),
    )?;
    serde_json::from_str(&value).map_err(|error| error.to_string())
}

/// `InvalidWindow` comes after the check of access, and takes no picture.
fn check(bus: &Connection) -> Result<(), String> {
    if version(bus)
        .map_err(|why| why.to_string())?
        .is_none_or(|v| v < 2)
    {
        return Err("KDE's screenshot API is too old".to_owned());
    }
    let sink = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/null")
        .map_err(|error| error.to_string())?;
    let reply = bus.call::<_, VarDict>(
        Some(SCREENSHOT),
        SCREENSHOT_PATH,
        Some(SCREENSHOT),
        "CaptureWindow",
        &(
            "talia-permission-check-not-a-window",
            VarDict::new(),
            sink.as_fd(),
        ),
        DEADLINE,
    );
    match reply {
        Err(error)
            if error.error_name() == Some("org.kde.KWin.ScreenShot2.Error.InvalidWindow") =>
        {
            Ok(())
        }
        Err(error) => Err(format!(
            "{} {error}",
            error.error_name().unwrap_or_default()
        )),
        Ok(_) => Err("KWin returned an unexpected permission-check result".to_owned()),
    }
}

/// KWin gives Qt's `ARGB32`, `RGB32` or `RGBA8888`; what is not one of them is refused.
fn rgba(
    raw: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    format: u32,
) -> Result<Vec<u8>, String> {
    let row = width
        .checked_mul(4)
        .ok_or("Invalid screenshot dimensions")?;
    let bytes = stride
        .checked_mul(height)
        .ok_or("Invalid screenshot dimensions")?;
    if width == 0 || height == 0 || stride < row || bytes > MAX_RAW || raw.len() != bytes {
        return Err("Invalid or oversized screenshot dimensions".to_owned());
    }
    if ![4, 5, 6, 17, 18].contains(&format) {
        return Err("Unsupported KDE screenshot pixel format".to_owned());
    }
    let mut out = Vec::with_capacity(row * height);
    for line in raw.chunks_exact(stride) {
        for pixel in line[..row].as_chunks::<4>().0 {
            let (r, g, b, a) = if format >= 17 {
                (pixel[0], pixel[1], pixel[2], pixel[3])
            } else {
                let [b, g, r, a] = u32::from_ne_bytes(*pixel).to_le_bytes();
                (r, g, b, if format == 4 { 255 } else { a })
            };
            // Premultiplied: the colours are given back their own strength.
            let straight = |v: u8| {
                if a == 0 {
                    0
                } else {
                    u8::try_from((u32::from(v) * 255 + u32::from(a) / 2) / u32::from(a))
                        .unwrap_or(255)
                }
            };
            if format == 6 || format == 18 {
                out.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
            } else {
                out.extend_from_slice(&[r, g, b, a]);
            }
        }
    }
    Ok(out)
}

/// Fast first, and tighter only when the fast file would be refused for its size.
fn encode_png(rgba: &[u8], width: u32, height: u32, limit: u64) -> Result<Vec<u8>, String> {
    let said = |error: png::EncodingError| error.to_string();
    for level in [2, 6] {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_deflate_compression(png::DeflateCompression::Level(level));
        encoder
            .write_header()
            .and_then(|mut writer| writer.write_image_data(rgba))
            .map_err(said)?;
        if png.len() as u64 <= limit {
            return Ok(png);
        }
    }
    Err("Screenshot too large".to_owned())
}

/// Writes `capture.png` into `folder` and says which window it is of.
fn capture(
    bus: &Connection,
    answer: &Mutex<Answer>,
    folder: &Path,
) -> Result<Option<Window>, String> {
    // Without scripting only the name is lost; which app it was is never guessed.
    let before = window(bus, answer, folder, None).ok().flatten();
    let (mut reader, writer) = UnixStream::pair().map_err(|error| error.to_string())?;
    reader
        .set_read_timeout(Some(DEADLINE))
        .map_err(|error| error.to_string())?;
    let options: VarDict = HashMap::from([
        ("include-decoration".to_owned(), Value::Bool(true)),
        ("include-shadow".to_owned(), Value::Bool(false)),
        ("include-cursor".to_owned(), Value::Bool(false)),
        ("native-resolution".to_owned(), Value::Bool(true)),
    ]);
    let reply = match &before {
        Some(window) => bus.call::<_, VarDict>(
            Some(SCREENSHOT),
            SCREENSHOT_PATH,
            Some(SCREENSHOT),
            "CaptureWindow",
            &(window.id.as_str(), options, writer.as_fd()),
            DEADLINE,
        ),
        None => bus.call::<_, VarDict>(
            Some(SCREENSHOT),
            SCREENSHOT_PATH,
            Some(SCREENSHOT),
            "CaptureActiveWindow",
            &(options, writer.as_fd()),
            DEADLINE,
        ),
    };
    drop(writer);
    let mut metadata = reply.map_err(|error| error.to_string())?;
    if metadata
        .remove("type")
        .and_then(|v| String::try_from(v).ok())
        != Some("raw".to_owned())
    {
        return Err("Unsupported KDE screenshot type".to_owned());
    }
    let mut number = |key: &str| {
        metadata
            .remove(key)
            .and_then(|value| u32::try_from(value).ok())
    };
    let missing = |key: &str| format!("Missing screenshot {key}");
    let width = number("width").ok_or_else(|| missing("width"))?;
    let height = number("height").ok_or_else(|| missing("height"))?;
    let format = number("format").ok_or_else(|| missing("format"))?;
    let stride = number("stride").map_or(width as usize * 4, |stride| stride as usize);
    let bytes = stride
        .checked_mul(height as usize)
        .filter(|bytes| *bytes <= MAX_RAW)
        .ok_or("Screenshot too large")?;
    let mut raw = vec![0; bytes];
    reader
        .read_exact(&mut raw)
        .map_err(|error| error.to_string())?;
    let pixels = rgba(&raw, width as usize, height as usize, stride, format)?;
    let png = encode_png(&pixels, width, height, MAX_PNG_BYTES)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(folder.join("capture.png"))
        .and_then(|mut file| file.write_all(&png))
        .map_err(|error| error.to_string())?;
    Ok(before.filter(|before| {
        window(bus, answer, folder, Some(&before.id))
            .ok()
            .flatten()
            .is_some_and(|now| before.still(&now))
    }))
}

/// What the helper says to `check`, or to `capture <folder>`.
///
/// # Errors
/// With what it writes to its error stream.
pub fn answer(env: &Env, command: &[OsString]) -> Result<serde_json::Value, String> {
    let bus = connect(env).map_err(|why| match why {
        Failure::Failed(why) => why,
        why => why.to_string(),
    })?;
    let answer = Arc::new(Mutex::new(Answer::default()));
    bus.serve_at(REPLY_PATH, Reply(Arc::clone(&answer)));
    let mut words = command.iter();
    match words.next().and_then(|word| word.to_str()) {
        Some("check") => {
            check(&bus)?;
            Ok(json!({ "ready": true }))
        }
        Some("capture") => {
            let folder = PathBuf::from(words.next().ok_or("Expected a folder")?);
            let window = capture(&bus, &answer, &folder)?;
            Ok(json!({ "window": window }))
        }
        _ => Err("Expected check, or capture <folder>".to_owned()),
    }
}

/// The installed copy's `main`.
pub fn helper(args: impl Iterator<Item = OsString>) -> ExitCode {
    let command: Vec<OsString> = args.collect();
    match answer(&Env::from_process(), &command) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
