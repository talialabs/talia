//! The icon of a native app, as a PNG (`assets/NativeAppIconResolver.ts`).
//! Only macOS has them: Spotlight (`mdfind`, `mdls`) finds the app, `plutil`
//! reads its `Info.plist` and `sips` converts the icon.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_app::RpcError;
use talia_kernel::Env;
use tokio::sync::Semaphore;

use crate::input::Fields;

const ICON_SIZE: &str = "128";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an answer is kept.
const KEPT_MILLIS: i64 = 60 * 60_000;
const MAX_KEPT: usize = 256;

/// An app, as a request or a signed address names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum App {
    Id(String),
    Name(String),
    Path(String),
}

impl App {
    /// `NativeAppIconReference`. An id is checked as upstream checks it, since
    /// it is put into a Spotlight query as it is.
    pub(crate) fn of(app: &Fields<'_>) -> Result<Self, RpcError> {
        match app.string("_tag")? {
            "app-id" => {
                let id = app.name("appId", 512)?;
                let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
                if !id.chars().all(plain) {
                    return Err(RpcError::Die(
                        "Expected a string matching the RegExp ^[A-Za-z0-9._-]+$\n  at [\"appId\"]"
                            .to_owned(),
                    ));
                }
                Ok(Self::Id(id.to_owned()))
            }
            "display-name" => Ok(Self::Name(app.name("displayName", 160)?.to_owned())),
            "app-path" => Ok(Self::Path(app.name("path", 4096)?.to_owned())),
            _ => Err(RpcError::Die(
                "Expected \"app-id\" | \"display-name\" | \"app-path\"\n  at [\"_tag\"]".to_owned(),
            )),
        }
    }

    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Id(id) => json!({ "_tag": "app-id", "appId": id }),
            Self::Name(name) => json!({ "_tag": "display-name", "displayName": name }),
            Self::Path(path) => json!({ "_tag": "app-path", "path": path }),
        }
    }
}

/// Where a Mac has what is asked.
pub(crate) struct Mac {
    /// `/usr/bin`.
    pub(crate) programs: PathBuf,
    pub(crate) home: PathBuf,
}

/// One app's answer and until when it is kept. Locked while it is found, so it
/// is found once however many ask.
type Slot = Arc<tokio::sync::Mutex<Option<(i64, Option<PathBuf>)>>>;

pub(crate) struct AppIcons {
    /// `None` on another system, which has no icons.
    mac: Option<Mac>,
    /// The folder of the converted pictures.
    pictures: PathBuf,
    env: Env,
    permits: Semaphore,
    /// The apps asked about, the latest last.
    found: Mutex<Vec<(App, Slot)>>,
}

impl AppIcons {
    pub(crate) fn new(mac: Option<Mac>, pictures: PathBuf, env: Env) -> Self {
        Self {
            mac,
            pictures,
            env,
            permits: Semaphore::new(2),
            found: Mutex::default(),
        }
    }

    /// The picture of the app's icon, if it has one.
    pub(crate) async fn file(&self, app: &App) -> Option<PathBuf> {
        let mac = self.mac.as_ref()?;
        if matches!(app, App::Name(name) if name.chars().any(|c| c.is_ascii_control())) {
            return None;
        }
        let slot = self.slot(app);
        let mut kept = slot.lock().await;
        if let Some((until, icon)) = &*kept
            && self.env.clock.now_millis() < *until
        {
            let picture = icon.as_ref()?;
            if existing_file(picture).await.ok()?.is_some() {
                return icon.clone();
            }
        }
        *kept = None;
        let _permit = self.permits.acquire().await.ok()?;
        // A failure is not kept: the next one to ask tries again.
        let icon = self
            .resolve(mac, app)
            .await
            .inspect_err(|error| tracing::debug!(%error, ?app, "no icon for a native app"))
            .ok()?;
        *kept = Some((self.env.clock.now_millis() + KEPT_MILLIS, icon.clone()));
        icon
    }

    fn slot(&self, app: &App) -> Slot {
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = match found.iter().position(|(one, _)| one == app) {
            Some(at) => found.remove(at).1,
            None => Slot::default(),
        };
        found.push((app.clone(), slot.clone()));
        if found.len() > MAX_KEPT {
            found.remove(0);
        }
        slot
    }

    /// What a program printed. How it ended is not looked at, as upstream does
    /// not.
    async fn printed(&self, mac: &Mac, program: &str, args: &[&OsStr]) -> io::Result<String> {
        let run = tokio::process::Command::new(mac.programs.join(program))
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let done = talia_prims::clock::timeout(&*self.env.clock, COMMAND_TIMEOUT, run)
            .await
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))??;
        Ok(String::from_utf8_lossy(&done.stdout).into_owned())
    }

    /// A value of an `Info.plist`, empty when it has none.
    async fn plist(&self, mac: &Mac, plist: &Path, key: &str) -> String {
        let args = ["-extract", key, "raw", "-o", "-"].map(OsStr::new);
        let args = [&args[..], &[plist.as_os_str()]].concat();
        let printed = self.printed(mac, "plutil", &args).await;
        printed.map(|one| one.trim().to_owned()).unwrap_or_default()
    }

    /// The `.app` folder meant.
    async fn bundle(&self, mac: &Mac, app: &App) -> io::Result<Option<PathBuf>> {
        let query = match app {
            App::Path(path) => {
                let path = match path.strip_prefix('~') {
                    Some("") => mac.home.clone(),
                    Some(rest) if rest.starts_with(['/', '\\']) => {
                        mac.home.join(rest[1..].trim_start_matches('/'))
                    }
                    _ => PathBuf::from(path),
                };
                let usable =
                    path.is_absolute() && path.as_os_str().as_encoded_bytes().ends_with(b".app");
                return Ok(usable.then_some(path));
            }
            App::Id(id) => format!("kMDItemCFBundleIdentifier == '{id}'"),
            App::Name(name) => format!(
                "kMDItemContentType == 'com.apple.application-bundle' && kMDItemDisplayName == '{}'",
                escaped(name)
            ),
        };
        let printed = self.printed(mac, "mdfind", &[query.as_ref()]).await?;
        let candidates: Vec<&str> = printed
            .lines()
            .map(str::trim)
            .filter(|line| line.ends_with(".app"))
            .collect();
        let mut ranked = candidates.clone();
        if let App::Name(name) = app {
            let name = name.to_lowercase();
            ranked.retain(|path| stem(path).to_lowercase() == name);
            if ranked.is_empty() {
                ranked = candidates;
            }
        }
        if let [only] = ranked[..] {
            return Ok(Some(only.into()));
        }
        // The one used last; `(null)`, for never, sorts before every date.
        let mut best: Option<(&str, String)> = None;
        for candidate in ranked {
            let args = ["-raw", "-name", "kMDItemLastUsedDate", candidate].map(OsStr::new);
            let printed = self.printed(mac, "mdls", &args).await;
            let used = printed.map(|one| one.trim().to_owned()).unwrap_or_default();
            if best.as_ref().is_none_or(|(_, most)| used > *most) {
                best = Some((candidate, used));
            }
        }
        Ok(best.map(|(path, _)| path.into()))
    }

    /// Finds the app's icon and converts it, unless that is done already.
    async fn resolve(&self, mac: &Mac, app: &App) -> io::Result<Option<PathBuf>> {
        let Some(bundle) = self.bundle(mac, app).await? else {
            return Ok(None);
        };
        let bundle = tokio::fs::canonicalize(bundle).await?;
        let plist = bundle.join("Contents/Info.plist");
        let resources = bundle.join("Contents/Resources");
        let mut name = self.plist(mac, &plist, "CFBundleIconFile").await;
        if name.is_empty() {
            name = self.plist(mac, &plist, "CFBundleIconName").await;
        }
        if name.contains('/') {
            return Ok(None);
        }
        let mut source = None;
        if !name.is_empty() {
            let extended = name != ".." && name.rfind('.').is_some_and(|at| at > 0);
            if !extended {
                name.push_str(".icns");
            }
            source = existing_file(&resources.join(name)).await?;
        }
        if source.is_none() {
            source = existing_file(&resources.join("AppIcon.icns")).await?;
        }
        if source.is_none()
            && let Some(first) = first_icns(&resources).await
        {
            source = existing_file(&first).await?;
        }
        let Some(source) = source else {
            return Ok(None);
        };
        let source = tokio::fs::canonicalize(source).await?;
        // A link must not lead the conversion to another file of the machine.
        if !source.starts_with(&resources) {
            return Ok(None);
        }
        let mut version = self.plist(mac, &plist, "CFBundleVersion").await;
        if version.is_empty() {
            version = self.plist(mac, &plist, "CFBundleShortVersionString").await;
        }
        let named = format!(
            "{}\0{version}\0{}",
            bundle.to_string_lossy(),
            source.to_string_lossy()
        );
        let key: String = Sha256::digest(named.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let picture = self.pictures.join(format!("{key}-{ICON_SIZE}.png"));
        if existing_file(&picture).await?.is_some() {
            return Ok(Some(picture));
        }
        tokio::fs::create_dir_all(&self.pictures).await?;
        let made = self
            .pictures
            .join(format!(".{key}-{}.png", self.env.uuids.v4()));
        let args = ["-z", ICON_SIZE, ICON_SIZE, "-s", "format", "png"].map(OsStr::new);
        let args = [
            &args[..],
            &[source.as_os_str(), "--out".as_ref(), made.as_os_str()],
        ]
        .concat();
        let converted = match self.printed(mac, "sips", &args).await {
            Ok(_) => tokio::fs::rename(&made, &picture).await,
            Err(error) => Err(error),
        };
        if let Err(error) = converted {
            // It may not be there, which is why the rename failed.
            let _ = tokio::fs::remove_file(&made).await;
            return Err(error);
        }
        existing_file(&picture).await
    }
}

/// The path when it is a file, links followed.
async fn existing_file(path: &Path) -> io::Result<Option<PathBuf>> {
    match tokio::fs::metadata(path).await {
        Ok(found) => Ok(found.is_file().then(|| path.to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The first `.icns` of a folder, in the order of the names' bytes as Node
/// lists them.
async fn first_icns(folder: &Path) -> Option<PathBuf> {
    let mut entries = tokio::fs::read_dir(folder).await.ok()?;
    let mut names = Vec::new();
    while let Some(entry) = entries.next_entry().await.ok()? {
        names.push(entry.file_name());
    }
    names.sort();
    names
        .into_iter()
        .find(|name| name.to_string_lossy().to_lowercase().ends_with(".icns"))
        .map(|name| folder.join(name))
}

/// A name inside a quoted string of a Spotlight query.
fn escaped(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\\' | '\'' | '*' | '?') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// An app's file name without `.app`.
fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".app").unwrap_or(name)
}

#[cfg(test)]
#[path = "app_icons_tests.rs"]
mod tests;
