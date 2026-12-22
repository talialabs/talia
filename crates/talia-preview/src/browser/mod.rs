//! The browser the server runs for its tabs (`preview/ServerBrowser.ts`). It
//! follows the sessions: a server tab that opens gets a page, one that closes
//! loses it. A browser runs only while a tab needs it.

pub mod control;
pub mod profiles;
pub mod tab;
mod text;
pub mod viewer;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;
use talia_prims::{Clock, UuidSource};
use tokio::sync::{OnceCell, mpsc};

use self::tab::{Place, Tab};
use crate::cdp::{BROWSER, CdpError};
use crate::chrome::launch::{Launch, LaunchError, Running, launch, sandbox_wanted};
use crate::chrome::{self, BrowserError};
use crate::model::{Event, EventBody, Runtime, Snapshot};
use crate::sessions::Sessions;

/// Where the browser is found and where it keeps what it keeps.
#[derive(Clone, Debug)]
pub struct Config {
    pub base_dir: PathBuf,
    pub state_dir: PathBuf,
    /// The environment the browser starts with.
    pub environment: Vec<(OsString, OsString)>,
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum TabError {
    #[error("Unknown preview session: thread={thread_id}, tab={tab_id}")]
    NotFound { thread_id: String, tab_id: String },
    #[error(transparent)]
    Browser(#[from] BrowserError),
}

fn failed(error: impl std::fmt::Display) -> TabError {
    TabError::Browser(BrowserError::Failed(error.to_string()))
}

type Key = (String, String);

struct Held {
    browser: Arc<Running>,
    tabs: usize,
}

/// Which browser a tab lives in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Home {
    Profile(String),
    /// Contexts of their own, which leave nothing behind.
    Scratch,
}

struct Slot {
    tab: OnceCell<(Arc<Tab>, Home)>,
}

pub struct ServerBrowser {
    config: Config,
    sessions: Arc<Sessions>,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    browsers: tokio::sync::Mutex<HashMap<Home, Held>>,
    tabs: Arc<Mutex<HashMap<Key, Arc<Slot>>>>,
    events: Mutex<Option<mpsc::UnboundedReceiver<Event>>>,
}

impl ServerBrowser {
    #[must_use]
    pub fn new(
        config: Config,
        sessions: Arc<Sessions>,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Arc<Self> {
        // Subscribed now, so that no tab opens before the browser listens.
        let events = sessions.subscribe();
        Arc::new(Self {
            config,
            sessions,
            clock,
            uuids,
            browsers: tokio::sync::Mutex::default(),
            tabs: Arc::default(),
            events: Mutex::new(Some(events)),
        })
    }

    #[must_use]
    pub fn sessions(&self) -> &Arc<Sessions> {
        &self.sessions
    }

    fn tabs(&self) -> MutexGuard<'_, HashMap<Key, Arc<Slot>>> {
        self.tabs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows the sessions until the server stops.
    pub fn start(self: &Arc<Self>) {
        let events = self
            .events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut events) = events else { return };
        let browser = Arc::clone(self);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                browser.follow(event).await;
            }
        });
    }

    async fn follow(self: &Arc<Self>, event: Event) {
        match event.body {
            EventBody::Opened { snapshot } => {
                // An agent's tab is made by the call that opens it.
                if snapshot.runtime == Some(Runtime::Server) && snapshot.automation_owner.is_none() {
                    let browser = Arc::clone(self);
                    tokio::spawn(async move {
                        if let Err(error) = browser.ensure(&snapshot).await {
                            tracing::warn!(%error, "server preview tab failed to start");
                        }
                    });
                }
            }
            EventBody::Closed => self.drop_tab(&(event.thread_id, event.tab_id)).await,
            EventBody::Resized { snapshot, request } => {
                let Some(tab) = self.existing(&event.thread_id, &event.tab_id) else {
                    return;
                };
                let applied = tab
                    .control
                    .system(async {
                        tab.set_viewport(snapshot.viewport.clone()).await?;
                        tab.apply_rendering(snapshot.color_scheme, snapshot.zoom_factor)
                            .await?;
                        let Some(request) = request else {
                            return Ok(());
                        };
                        match request.clear {
                            Some(crate::model::Clear::Cookies) => {
                                tab.call("Network.clearBrowserCookies", json!({})).await?;
                            }
                            Some(crate::model::Clear::Cache) => {
                                tab.call("Network.clearBrowserCache", json!({})).await?;
                            }
                            None => {}
                        }
                        if request.hard_reload {
                            tab.reload(true).await?;
                        }
                        Ok::<(), CdpError>(())
                    })
                    .await;
                if let Ok(Err(error)) = applied {
                    tracing::warn!(%error, "server preview could not apply a tab setting");
                }
            }
            EventBody::Navigated { .. } | EventBody::Failed { .. } => {}
        }
    }

    /// The page of a tab, if it has one.
    #[must_use]
    pub fn existing(&self, thread_id: &str, tab_id: &str) -> Option<Arc<Tab>> {
        let slot = self.tabs().get(&(thread_id.to_owned(), tab_id.to_owned())).cloned()?;
        slot.tab.get().map(|(tab, _)| Arc::clone(tab))
    }

    /// The page of a server session, made if it has none yet.
    pub async fn find(&self, thread_id: &str, tab_id: &str) -> Result<Arc<Tab>, TabError> {
        if let Some(tab) = self.existing(thread_id, tab_id) {
            return Ok(tab);
        }
        match self.sessions.get(thread_id, tab_id) {
            Some(snapshot) if snapshot.runtime == Some(Runtime::Server) => {
                self.ensure(&snapshot).await
            }
            _ => Err(TabError::NotFound {
                thread_id: thread_id.to_owned(),
                tab_id: tab_id.to_owned(),
            }),
        }
    }

    pub async fn ensure(&self, snapshot: &Snapshot) -> Result<Arc<Tab>, TabError> {
        let key = (snapshot.thread_id.clone(), snapshot.tab_id.clone());
        let slot = Arc::clone(self.tabs().entry(key.clone()).or_insert_with(|| {
            Arc::new(Slot {
                tab: OnceCell::new(),
            })
        }));
        let made = slot.tab.get_or_try_init(|| self.create(snapshot)).await;
        let tab = match made {
            Ok((tab, _)) => Arc::clone(tab),
            Err(error) => {
                let mut tabs = self.tabs();
                if tabs.get(&key).is_some_and(|held| Arc::ptr_eq(held, &slot)) {
                    tabs.remove(&key);
                }
                return Err(error);
            }
        };
        // Closed while the page was being made.
        if self.sessions.get(&key.0, &key.1).is_none() {
            self.drop_tab(&key).await;
            return Err(TabError::NotFound {
                thread_id: key.0,
                tab_id: key.1,
            });
        }
        Ok(tab)
    }

    async fn create(&self, snapshot: &Snapshot) -> Result<(Arc<Tab>, Home), TabError> {
        // No desktop app draws it.
        let _ = self
            .sessions
            .mark_headless(&snapshot.thread_id, &snapshot.tab_id);
        let profile = snapshot
            .profile_id
            .clone()
            .unwrap_or_else(|| profiles::DEFAULT.to_owned());
        // An agent's tab without a profile of its own, and an incognito tab,
        // share nothing with anybody.
        let isolated = (snapshot.automation_owner.is_some() && snapshot.profile_id.is_none())
            || profile == profiles::INCOGNITO;
        let home = if isolated {
            Home::Scratch
        } else {
            Home::Profile(profile)
        };
        let browser = self.hold(&home).await?;
        let made = self.page(&browser, isolated, snapshot).await;
        match made {
            Ok(tab) => Ok((tab, home)),
            Err(error) => {
                self.let_go(&home).await;
                Err(failed(error))
            }
        }
    }

    async fn page(
        &self,
        browser: &Arc<Running>,
        isolated: bool,
        snapshot: &Snapshot,
    ) -> Result<Arc<Tab>, CdpError> {
        let context = if isolated {
            let made = browser
                .connection
                .send(BROWSER, "Target.createBrowserContext", json!({}))
                .await?;
            made["browserContextId"].as_str().map(str::to_owned)
        } else {
            None
        };
        Tab::create(
            Place {
                browser: Arc::clone(browser),
                context,
            },
            snapshot,
            Arc::clone(&self.sessions),
            Arc::clone(&self.clock),
            Arc::clone(&self.uuids),
        )
        .await
    }

    /// The running browser of a home, started if need be, counted as used by
    /// one more tab.
    async fn hold(&self, home: &Home) -> Result<Arc<Running>, TabError> {
        let mut browsers = self.browsers.lock().await;
        if let Some(held) = browsers.get_mut(home)
            && !held.browser.connection.is_closed()
        {
            held.tabs += 1;
            return Ok(Arc::clone(&held.browser));
        }
        let executable = chrome::executable(&self.config.base_dir)?;
        let user_data_dir = match home {
            Home::Profile(profile) => profiles::directory(&self.config.state_dir, profile),
            Home::Scratch => {
                let directory = profiles::scratch_directory(&self.config.state_dir);
                // Nothing in it outlives the browser that wrote it.
                let _ = tokio::fs::remove_dir_all(&directory).await;
                directory
            }
        };
        tokio::fs::create_dir_all(&user_data_dir)
            .await
            .map_err(failed)?;
        let asked = Launch {
            executable: executable.clone(),
            user_data_dir,
            sandbox: sandbox_wanted(&self.config.environment),
            environment: self.config.environment.clone(),
            user_agent: chrome::user_agent(),
        };
        let browser = match launch(&asked).await {
            Ok(browser) => Arc::new(browser),
            Err(LaunchError::Died { output }) => {
                return Err(TabError::Browser(
                    chrome::diagnose(&executable, &output).await,
                ));
            }
            Err(error) => return Err(failed(error)),
        };
        self.watch_targets(&browser).await;
        browsers.insert(
            home.clone(),
            Held {
                browser: Arc::clone(&browser),
                tabs: 1,
            },
        );
        Ok(browser)
    }

    /// One tab fewer; the browser closes with its last.
    async fn let_go(&self, home: &Home) {
        let mut browsers = self.browsers.lock().await;
        let Some(held) = browsers.get_mut(home) else {
            return;
        };
        held.tabs = held.tabs.saturating_sub(1);
        if held.tabs > 0 {
            return;
        }
        if let Some(held) = browsers.remove(home) {
            held.browser.close().await;
            if *home == Home::Scratch {
                let directory = profiles::scratch_directory(&self.config.state_dir);
                let _ = tokio::fs::remove_dir_all(directory).await;
            }
        }
    }

    /// A title changes without the page loading anything.
    async fn watch_targets(&self, browser: &Arc<Running>) {
        let mut events = browser.connection.events(BROWSER);
        let discover = browser.connection.send(
            BROWSER,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        );
        if let Err(error) = discover.await {
            tracing::warn!(%error, "the preview browser does not report its targets");
        }
        let tabs = Arc::clone(&self.tabs);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if event.method != "Target.targetInfoChanged" {
                    continue;
                }
                let target = event.params["targetInfo"]["targetId"].as_str();
                let tab = tabs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .values()
                    .filter_map(|slot| slot.tab.get())
                    .find(|(tab, _)| target == Some(tab.target.as_str()))
                    .map(|(tab, _)| Arc::clone(tab));
                if let Some(tab) = tab {
                    // Not waited for here: asking the page may take a while.
                    tokio::spawn(async move { tab.title_changed().await });
                }
            }
        });
    }

    async fn drop_tab(&self, key: &Key) {
        let slot = self.tabs().remove(key);
        let Some((tab, home)) = slot.and_then(|slot| slot.tab.get().cloned()) else {
            return;
        };
        tab.close().await;
        self.let_go(&home).await;
    }

    /// Ends every page and every browser.
    pub async fn shutdown(&self) {
        let keys: Vec<Key> = self.tabs().keys().cloned().collect();
        for key in keys {
            self.drop_tab(&key).await;
        }
        let mut browsers = self.browsers.lock().await;
        for (_, held) in browsers.drain() {
            held.browser.close().await;
        }
    }

    /// Whether no browser runs.
    pub async fn is_idle(&self) -> bool {
        self.browsers.lock().await.is_empty()
    }
}
