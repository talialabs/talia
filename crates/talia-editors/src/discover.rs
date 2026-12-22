//! What is installed: the editors and the file manager, looked for again when a
//! client asks a minute or more after the last look.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::Need;
use talia_kernel::Env;
use tokio::process::Command;
use tokio::sync::watch;

use crate::find;
use crate::host::{Host, Platform};
use crate::lookup;
use crate::run::{Ran, run};
use crate::table::EDITORS;

const FRESH_FOR: Duration = Duration::from_secs(60);
/// What a server started at boot misses of the desktop it runs beside.
const SESSION: [&str; 3] = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

fn has_screen(host: &Host) -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|name| host.var(name).is_some_and(|value| !value.trim().is_empty()))
}

#[derive(Default)]
struct Looking {
    running: bool,
    /// When the last look ended.
    at: Option<Duration>,
}

pub struct Editors {
    host: Host,
    env: Need<Env>,
    looking: Mutex<Looking>,
    /// The config fields of the last look.
    found: watch::Sender<Option<Map<String, Value>>>,
}

impl Editors {
    #[must_use]
    pub fn new(host: Host, env: Need<Env>) -> Arc<Self> {
        Arc::new(Self {
            host,
            env,
            looking: Mutex::default(),
            found: watch::Sender::new(None),
        })
    }

    pub(crate) fn host(&self) -> &Host {
        &self.host
    }

    pub(crate) fn env(&self) -> &Env {
        self.env.get()
    }

    /// The display of the desktop session, for a server that has none itself.
    pub(crate) async fn session_env(&self, host: &Host) -> Vec<(String, String)> {
        if host.platform != Platform::Linux || has_screen(&self.host) {
            return Vec::new();
        }
        let mut busctl = Command::new("busctl");
        busctl.env_clear().envs(&self.host.env).args([
            "--user",
            "--json=short",
            "get-property",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "Environment",
        ]);
        let Ran::Ended(true, said) = run(self.env(), busctl).await else {
            return Vec::new();
        };
        let said: Value = serde_json::from_slice(&said).unwrap_or_default();
        let lines = said["data"].as_array().into_iter().flatten();
        lines
            .filter_map(Value::as_str)
            .filter_map(|line| line.split_once('='))
            .filter(|(name, _)| SESSION.contains(name))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    /// The host as an editor is looked for in: with the session's display.
    pub(crate) async fn editor_host(&self) -> Cow<'_, Host> {
        let session = self.session_env(&self.host).await;
        if session.is_empty() {
            return Cow::Borrowed(&self.host);
        }
        let mut host = self.host.clone();
        for (name, value) in session {
            host.env.insert(name.into(), value.into());
        }
        Cow::Owned(host)
    }

    /// Whether `xdg-open` has something to open a folder with: without it a
    /// start fails unseen.
    async fn opens_folders(&self, host: &Host) -> bool {
        if !lookup::available(host, "xdg-mime") {
            return false;
        }
        // With a display, xdg-utils may ask `xprop` and start an X server.
        let mut query = Command::new("xdg-mime");
        query
            .env_clear()
            .envs(&host.env)
            .env_remove("DISPLAY")
            .args(["query", "default", "inode/directory"]);
        matches!(run(self.env(), query).await,
            Ran::Ended(true, said) if !said.trim_ascii().is_empty())
    }

    /// The command that opens a folder, if there is one that can.
    pub(crate) async fn file_manager(&self, host: &Host) -> Option<&'static str> {
        let command = match host.platform {
            Platform::Mac => "open",
            Platform::Linux if has_screen(host) => "xdg-open",
            Platform::Linux => return None,
        };
        let usable = lookup::available(host, command)
            && (command != "xdg-open" || self.opens_folders(host).await);
        usable.then_some(command)
    }

    /// `availableEditors`, and what the file manager can show a file in.
    pub async fn look(&self) -> Map<String, Value> {
        let host = self.editor_host().await;
        let mut available = Vec::new();
        let mut file_manager = false;
        for editor in &EDITORS {
            if editor.commands.is_empty() {
                file_manager = self.file_manager(&host).await.is_some();
                if file_manager {
                    available.push(editor.id.as_str());
                }
            } else if find::find(self.env(), &host, editor).await.is_some() {
                available.push(editor.id.as_str());
            }
        }
        let mut config = Map::new();
        config.insert("availableEditors".to_owned(), json!(available));
        let reveal = match host.platform {
            Platform::Mac => Some("finder"),
            Platform::Linux => has_screen(&host).then_some("files"),
        };
        if let Some(kind) = reveal.filter(|_| file_manager) {
            config.insert("shellRevealInFileManager".to_owned(), true.into());
            config.insert("shellRevealInFileManagerKind".to_owned(), kind.into());
        }
        config
    }

    fn looking(&self) -> std::sync::MutexGuard<'_, Looking> {
        self.looking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Looks again in the background if the last look is old.
    pub(crate) fn refresh(self: &Arc<Self>) {
        let now = self.env().clock.monotonic();
        {
            let mut looking = self.looking();
            let fresh = looking
                .at
                .is_some_and(|at| now.saturating_sub(at) < FRESH_FOR);
            if looking.running || fresh {
                return;
            }
            looking.running = true;
        }
        let editors = Arc::clone(self);
        tokio::spawn(async move {
            let found = editors.look().await;
            let now = editors.env().clock.monotonic();
            *editors.looking() = Looking {
                running: false,
                at: Some(now),
            };
            editors.found.send_if_modified(|held| {
                let changed = held.as_ref() != Some(&found);
                *held = Some(found);
                changed
            });
        });
    }

    /// What the last look found, and each change from then on.
    pub(crate) fn watch(&self) -> watch::Receiver<Option<Map<String, Value>>> {
        self.found.subscribe()
    }
}
