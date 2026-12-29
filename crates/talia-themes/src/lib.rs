//! The themes this environment publishes, and the theme, mode and sidebar row
//! layout it gives its clients as defaults (upstream's `environmentTheme.ts`).
//! A theme is a file of `<state>/themes`; clients that ask for them are sent
//! them as they change.

mod files;
pub mod rules;

// What `talia theme` publishes with when it has only the folder.
pub use files::{MAX_FILE_BYTES, background_image, published, read_guarded};
pub use rules::{has_colors, is_id, is_publishable, stock};

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use notify::{EventKind, RecursiveMode, Watcher as _};
use serde_json::{Map, Value, json};
use talia_app::{
    ClientSession, ConfigPart, ConfigParts, EnvironmentCapabilities, Feature, Need, Phase,
    Registry, ServerOptions, Want,
};
use talia_kernel::{Env, EnvironmentThemes, SettingsReader, SettingsWriter, ThemeRefusal};
use talia_prims::DateTimeUtc;
use talia_watch::WatchThread;
use tokio::sync::{Mutex, mpsc, watch};

const INVALID_ID: &str =
    "is not a valid theme id. Use lowercase letters, digits, and hyphens, and not a built-in name.";
const NOT_PUBLISHED: &str =
    "could not be published. The themes directory may be full or not writable.";
const CSS_LOADS_FILES: &str =
    "has CSS that loads files. Remove @import, image-set(), and url() that is not data: or #id.";

fn refused(id: &str, problem: &str) -> ThemeRefusal {
    ThemeRefusal::Refused(format!("Theme \"{id}\" {problem}"))
}

fn unknown(id: &str, problem: &str, known: &[&str]) -> ThemeRefusal {
    let known = known.join(", ");
    refused(id, &format!("{problem} Available: {known}."))
}

fn ids(themes: &[Value]) -> Vec<&str> {
    themes.iter().filter_map(|it| it["id"].as_str()).collect()
}

struct Themes {
    options: Need<ServerOptions>,
    env: Need<Env>,
    settings: Want<dyn SettingsReader>,
    writer: Want<dyn SettingsWriter>,
    /// The themes as last read.
    published: watch::Sender<Vec<Value>>,
    /// Reads follow one another, so that an old one is not told after a new one.
    reading: Mutex<()>,
    /// One publish at a time: they share a staging file, and each one checks
    /// what is served after it.
    publishing: Mutex<()>,
}

impl Themes {
    fn folder(&self) -> PathBuf {
        self.options.get().state_dir.join("themes")
    }

    /// Reads the folder. The caller holds `reading`.
    async fn read_folder(&self) -> Vec<Value> {
        let folder = self.folder();
        let read = tokio::task::spawn_blocking(move || files::published(&folder));
        read.await.unwrap_or_default()
    }

    fn tell(&self, themes: &[Value]) {
        self.published.send_if_modified(|told| {
            let changed = told != themes;
            if changed {
                *told = themes.to_vec();
            }
            changed
        });
    }

    async fn refresh(&self) -> Vec<Value> {
        let _reading = self.reading.lock().await;
        let themes = self.read_folder().await;
        self.tell(&themes);
        themes
    }

    /// Writes the file of a theme, and answers with what was there before.
    async fn publish(&self, id: &str, theme: &Value) -> Result<Option<String>, ThemeRefusal> {
        if !rules::is_publishable(id) {
            return Err(refused(id, INVALID_ID));
        }
        let file = rules::theme_file(theme)
            .ok_or_else(|| ThemeRefusal::Failed("the theme does not fit its schema".to_owned()))?;
        if !rules::has_colors(&file) {
            let problem = "has no colors. Give canvas and accent, or at least one color role.";
            return Err(refused(id, problem));
        }
        let css = file.get("css").and_then(Value::as_str);
        if css.is_some_and(rules::loads_remote_files) {
            return Err(refused(id, CSS_LOADS_FILES));
        }
        let contents = talia_json::stringify_pretty(&file.into());
        if contents.len() as u64 > files::MAX_FILE_BYTES {
            let problem = format!("is larger than {} bytes.", files::MAX_FILE_BYTES);
            return Err(refused(id, &problem));
        }
        let folder = self.folder();
        let destination = folder.join(format!("{id}.json"));
        let _reading = self.reading.lock().await;
        let before = self.read_folder().await;
        self.tell(&before);
        let path = destination.clone();
        let written = blocking(move || {
            std::fs::create_dir_all(&folder)?;
            let previous = files::read_guarded(&path, files::MAX_FILE_BYTES);
            // What cannot be read back could not be put back.
            if previous.is_none() && std::fs::symlink_metadata(&path).is_ok() {
                return Ok(None);
            }
            files::replace(&path, &contents)?;
            Ok(Some(previous))
        });
        let previous = match written.await {
            Ok(Some(previous)) => previous,
            Ok(None) => {
                let problem =
                    "would replace a file that could not be backed up. Use another theme id.";
                return Err(refused(id, problem));
            }
            Err(error) => {
                tracing::warn!(%error, "a theme could not be written");
                return Err(refused(id, NOT_PUBLISHED));
            }
        };
        // The reader stops at its limits, so this file can go unserved or push
        // another out. Both are a publish that failed.
        let themes = self.read_folder().await;
        let served = ids(&themes);
        if served.contains(&id) && ids(&before).iter().all(|it| served.contains(it)) {
            self.tell(&themes);
            return Ok(previous);
        }
        put_back(&destination, previous).await;
        Err(refused(id, NOT_PUBLISHED))
    }

    /// Makes what was given the default of every client.
    async fn select(&self, input: &Map<String, Value>) -> Result<(), ThemeRefusal> {
        let now = DateTimeUtc::now(self.env.get().clock.as_ref()).format_iso();
        let mut patch = Map::new();
        let mut set = |key: &str, at: &str, value: Value| {
            patch.insert(key.to_owned(), value);
            patch.insert(at.to_owned(), now.clone().into());
        };
        // The stock theme is an empty default with a set time, which clients
        // take as stock.
        if let Some(id) = input.get("themeId").and_then(Value::as_str) {
            let id = if id == rules::stock() { "" } else { id };
            set("defaultTheme", "defaultThemeSetAt", id.into());
        }
        if let Some(mode) = input.get("appearance") {
            set("defaultAppearance", "defaultAppearanceSetAt", mode.clone());
        }
        if let Some(layout) = input.get("sidebarRowLayout") {
            let at = "defaultSidebarRowLayoutSetAt";
            set("defaultSidebarRowLayout", at, layout.clone());
        }
        let not_saved = |why: String| ThemeRefusal::Failed(why);
        let writer = self.writer.get();
        let writer = writer.ok_or_else(|| not_saved("nothing writes settings".to_owned()))?;
        let written = writer.update(patch.into()).await;
        written.map_err(|error| not_saved(error.to_string()))?;
        Ok(())
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.map_err(std::io::Error::other)?
}

/// Undoes a publish, so that a failed one takes no working theme away.
async fn put_back(destination: &Path, previous: Option<String>) {
    let destination = destination.to_owned();
    let undone = blocking(move || match previous {
        Some(text) => files::replace(&destination, &text),
        None => files::remove(&destination),
    });
    if let Err(error) = undone.await {
        tracing::warn!(%error, "a theme that was refused could not be taken back");
    }
}

#[async_trait]
impl EnvironmentThemes for Themes {
    async fn read(&self, theme_id: Option<&str>) -> Result<Value, ThemeRefusal> {
        let themes = self.refresh().await;
        let settings = self.settings.get().map(|settings| settings.current());
        let settings = settings
            .and_then(|settings| serde_json::to_value(&*settings).ok())
            .unwrap_or_default();
        let current = settings["defaultTheme"].as_str().unwrap_or_default();
        // Written out, so that one who moves an item knows where the others are.
        let layout = Some(&settings["defaultSidebarRowLayout"])
            .filter(|layout| layout.as_object().is_some_and(|it| !it.is_empty()))
            .unwrap_or(rules::default_layout());
        let mut found = json!({
            "current": current,
            "sidebarRowLayout": layout,
            "builtIn": rules::built_in(),
            "themesDir": self.folder(),
            "guide": rules::guide(),
            "themes": themes,
        });
        if let Some(id) = theme_id {
            let theme = themes.iter().find(|theme| theme["id"] == id);
            let theme =
                theme.ok_or_else(|| unknown(id, "is not a published theme.", &ids(&themes)))?;
            found["theme"] = theme.clone();
        }
        Ok(found)
    }

    async fn apply(&self, input: Value) -> Result<(), ThemeRefusal> {
        let input = input.as_object().cloned().unwrap_or_default();
        let layout = input.get("sidebarRowLayout").and_then(Value::as_object);
        if let Some(problem) = layout.and_then(rules::layout_problem) {
            let why = format!("`sidebarRowLayout` was not set: {problem}");
            return Err(ThemeRefusal::Refused(why));
        }
        let id = input.get("themeId").and_then(Value::as_str);
        if let Some(id) = id
            && !rules::is_id(id)
        {
            return Err(refused(id, INVALID_ID));
        }
        // Held so that a choice never sees a file that a failed publish takes back.
        let _publishing = self.publishing.lock().await;
        let Some(id) = id else {
            return self.select(&input).await;
        };
        let Some(theme) = input.get("theme") else {
            let themes = self.refresh().await;
            let built_in = rules::built_in().as_array().into_iter().flatten();
            let mut known: Vec<&str> = built_in.filter_map(Value::as_str).collect();
            known.extend(ids(&themes));
            if !known.contains(&id) {
                let problem = "is not a built-in or published theme.";
                return Err(unknown(id, problem, &known));
            }
            return self.select(&input).await;
        };
        let previous = self.publish(id, theme).await?;
        let selected = self.select(&input).await;
        if selected.is_err() {
            put_back(&self.folder().join(format!("{id}.json")), previous).await;
            self.refresh().await;
        }
        selected
    }
}

/// `environmentThemesUpdated`.
fn event(themes: &[Value]) -> Value {
    json!({ "version": 1, "type": "environmentThemesUpdated", "payload": { "themes": themes } })
}

struct ThemesConfig(Arc<Themes>);

impl ConfigPart for ThemesConfig {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        Map::new()
    }

    fn events(&self, _: &ClientSession, input: &Value) -> BoxStream<'static, Value> {
        if input["environmentThemes"] != true {
            return stream::empty().boxed();
        }
        let themes = Arc::clone(&self.0);
        // Subscribed before the folder is read, so that no change is missed.
        let changes = themes.published.subscribe();
        let first = async move {
            themes.refresh().await;
            let mut changes = changes;
            let now = event(&changes.borrow_and_update());
            let later = stream::unfold(changes, |mut changes| async move {
                changes.changed().await.ok()?;
                let next = event(&changes.borrow_and_update());
                Some((next, changes))
            });
            stream::once(std::future::ready(now)).chain(later)
        };
        stream::once(first).flatten().boxed()
    }
}

/// Tells of each change in the folder. Reading it is not a change of it, and
/// what was told of it would be read again for ever.
fn watch(
    folder: &Path,
    mut told: impl FnMut(notify::Result<notify::Event>) + Send + 'static,
) -> notify::Result<notify::RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if !matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
            told(event);
        }
    })?;
    watcher.watch(folder, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

/// Which folder stands at `folder`, and where the link there leads. A watch
/// stays with the folder it was made on.
type Standing = Option<(u64, u64, Option<SystemTime>, Option<PathBuf>)>;

async fn standing(folder: &Path) -> Standing {
    let info = tokio::fs::metadata(folder).await.ok()?;
    let link = tokio::fs::read_link(folder).await.ok();
    Some((info.dev(), info.ino(), info.created().ok(), link))
}

/// Reads the folder again when something in it changes, or another one is put in
/// its place.
async fn watch_folder(themes: Arc<Themes>, stop: tokio_util::sync::CancellationToken) {
    let folder = themes.folder();
    if let Err(error) = tokio::fs::create_dir_all(&folder).await {
        tracing::warn!(%error, "the themes folder could not be made");
    }
    themes.refresh().await;
    let (sender, mut changed) = mpsc::channel(1);
    let watcher = WatchThread::new(themes.env.get().clock.clone());
    let arm = || {
        let (folder, sender) = (folder.clone(), sender.clone());
        let made = watcher.put(move || {
            watch(&folder, move |_| {
                // One that waits already is enough.
                let _ = sender.try_send(());
            })
        });
        async move {
            if let Err(error) = made.await {
                tracing::warn!(%error, "the themes folder is not watched");
            }
        }
    };
    // Looked at first, so that a folder put there meanwhile is seen as new.
    let mut seen = standing(&folder).await;
    arm().await;
    // Nothing tells of the folder itself, or of what a link leads to.
    let mut look = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            _ = changed.recv() => {
                // A save is several changes.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let _ = changed.try_recv();
            }
            _ = look.tick() => {
                let now = standing(&folder).await;
                if now == seen {
                    continue;
                }
                seen = now;
                if seen.is_some() {
                    arm().await;
                } else {
                    watcher.clear();
                }
            }
        }
        themes.refresh().await;
    }
}

pub struct ThemesFeature;

impl Feature for ThemesFeature {
    fn name(&self) -> &'static str {
        "themes"
    }

    fn register(&self, app: &mut Registry) {
        let themes = Arc::new(Themes {
            options: app.needs(),
            env: app.needs(),
            settings: app.wants(),
            writer: app.wants(),
            published: watch::Sender::new(Vec::new()),
            reading: Mutex::new(()),
            publishing: Mutex::new(()),
        });
        app.provides::<dyn EnvironmentThemes>(Arc::clone(&themes) as Arc<dyn EnvironmentThemes>);
        app.slot::<ConfigParts>()
            .0
            .push(Arc::new(ThemesConfig(Arc::clone(&themes))));
        app.slot::<EnvironmentCapabilities>()
            .announce(&["environmentThemes"]);
        app.on_start(Phase::Configure, move |stop| {
            let themes = Arc::clone(&themes);
            async move {
                tokio::spawn(watch_folder(themes, stop));
                Ok(())
            }
        });
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn reading_the_folder_is_not_a_change_of_it() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("old.json"), "{}").unwrap();
        let (sender, told) = std::sync::mpsc::channel();
        let watcher = watch(folder.path(), move |event| {
            let _ = sender.send(event);
        });
        let _watcher = watcher.unwrap();
        let _ = files::published(folder.path());
        std::fs::write(folder.path().join("new.json"), "{}").unwrap();
        // Told in the order it happened, so the first news is of the new file.
        let first = told.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        assert!(first.paths[0].ends_with("new.json"), "{first:?}");
    }
}
