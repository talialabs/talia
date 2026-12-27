//! What an agent's calls do to the server's tabs: the operations of upstream's
//! `preview/ServerBrowser.ts`.

use std::cmp::Reverse;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use talia_prims::timeout;

use super::act;
use super::sign_in::DialogAnswer;
use super::tab::{Navigated, Tab, dialog_status, net_error};
use super::{AGENT_TAB_IDLE_MS, ServerBrowser, control::Interrupted, text};
use crate::address;
use crate::desktop::Drawn;
use crate::model::{Adjustment, ColorScheme, NavStatus, Runtime, Viewport};
use crate::sessions::Open;
use crate::tools::broker::{Host, HostError, Operation, Request};

const NOT_VISIBLE_REASON: &str = "No client has this tab on screen: the user is not looking at this thread, or its browser panel shows something else. The tab stays in this thread's browser panel. If the user should see it, tell them to open it there; opening it again will not show it.";
const DIALOG_PENDING: &str =
    "A browser dialog is pending. Read preview_status and use preview_dialog first.";
const NAVIGATION_TIMEOUT: u64 = 15_000;
/// How long status waits for a page to say its title.
const STATUS_READ: Duration = Duration::from_millis(250);
/// How long a tab that was asked to show waits for somebody to watch it.
const REVEAL_WAIT: Duration = Duration::from_secs(1);
/// The same for the app, whose panel shows it a few steps later.
const REVEAL_DRAWN_WAIT: Duration = Duration::from_secs(3);
/// Upstream's words, which the agent reads.
const DESKTOP_MISSED_WARNING: &str = "The desktop app did not take this tab, usually because no T3 Code window is open. It runs in T3's separate headless browser, which does not share the desktop app's sign-ins or cookies, and some sites refuse to sign in there. If the page needs the user's accounts, ask them to open the T3 Code window, then open the page again in a new tab (reuseExistingTab false).";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenInput {
    url: Option<String>,
    open: Option<bool>,
    show: Option<bool>,
    reuse_existing_tab: Option<bool>,
    profile_id: Option<String>,
}

#[derive(Deserialize)]
struct Target {
    kind: String,
    url: Option<String>,
    port: Option<u16>,
    protocol: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigateInput {
    url: Option<String>,
    target: Option<Target>,
    readiness: Option<String>,
    timeout_ms: Option<u64>,
}

#[derive(Deserialize)]
struct ResizeInput {
    mode: String,
    preset: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    orientation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColorSchemeInput {
    color_scheme: ColorScheme,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DialogInput {
    accept: bool,
    prompt_text: Option<String>,
    auth_challenge_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotInput {
    full_screenshot: Option<bool>,
    pixels_required: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateInput {
    expression: String,
    await_promise: Option<bool>,
}

fn read<T: DeserializeOwned>(input: &Value) -> Result<T, HostError> {
    T::deserialize(input).map_err(HostError::execution)
}

const TAB_LIMIT: &str = "Too many server browser tabs are open (8 per agent session, 32 per server). Close one with t3_preview_close or reuse one from preview_status tabs.";

fn interrupted(error: Interrupted) -> HostError {
    HostError::interrupted(error.reason, error.message)
}

fn pending_dialog() -> HostError {
    HostError::interrupted("dialogPending", DIALOG_PENDING)
}

/// The address without what may hold a secret.
fn diagnostic_url(url: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return "the requested page".to_owned();
    };
    // An address without a host has no name or password to take out.
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);
    parsed.set_query(None);
    parsed.set_fragment(None);
    text::without_data_payload(parsed.as_str())
}

/// The navigation the page shows an error page for.
fn assert_loaded(tab: &Tab) -> Result<(), HostError> {
    let Some(NavStatus::LoadFailed {
        url,
        code,
        description,
        ..
    }) = tab.load_error()
    else {
        return Ok(());
    };
    let url = diagnostic_url(&url);
    Err(HostError {
        tag: "PreviewAutomationExecutionError".to_owned(),
        message: format!("Navigation to {url} failed: {description}"),
        detail: Some(json!({ "url": url, "code": code, "description": description })),
    })
}

fn visible(tab: &Tab) -> bool {
    // The app shows its tabs itself, so nobody watches those here.
    !tab.viewers().is_empty() || tab.drawn().is_some_and(Drawn::is_shown)
}

fn owner(tab: &Tab) -> &'static str {
    if tab.control.viewer().is_some() {
        "human"
    } else if tab.control.agent_id().is_some() {
        "agent"
    } else {
        "unclaimed"
    }
}

/// The address a tab shows, if it shows a page.
fn shown(tab: &Tab) -> Option<String> {
    if let Some(NavStatus::LoadFailed { url, .. }) = tab.load_error() {
        return Some(text::without_data_payload(&url));
    }
    let url = text::without_data_payload(&tab.url());
    (!url.is_empty() && url != "about:blank").then_some(url)
}

/// `resolvePreviewViewport`.
fn resolve_viewport(input: &Value) -> Result<Viewport, HostError> {
    let asked: ResizeInput = read(input)?;
    match (asked.mode.as_str(), asked.preset) {
        ("fill", _) => Ok(Viewport::Fill),
        ("preset", Some(preset)) => {
            let Some((width, height)) = Viewport::preset_size(&preset) else {
                return Err(HostError::execution(format!(
                    "Unknown preview viewport preset: {preset}"
                )));
            };
            let swap = match asked.orientation.as_deref() {
                Some("landscape") => height >= width,
                Some("portrait") => height < width,
                _ => false,
            };
            let (width, height) = if swap {
                (height, width)
            } else {
                (width, height)
            };
            Ok(Viewport::Preset {
                width,
                height,
                preset_id: preset,
            })
        }
        _ => match (asked.width, asked.height) {
            (Some(width), Some(height)) => Ok(Viewport::Freeform { width, height }),
            _ => Err(HostError::execution(
                "Custom preview viewport requires width and height",
            )),
        },
    }
}

fn resolve_address(input: &NavigateInput) -> Result<String, HostError> {
    let normalize = |url: &str| address::normalize(url).map_err(HostError::execution);
    if let Some(url) = &input.url {
        return normalize(url);
    }
    let missing = || HostError::execution("Provide exactly one of url or target.");
    let target = input.target.as_ref().ok_or_else(missing)?;
    if target.kind == "url" {
        return normalize(target.url.as_deref().ok_or_else(missing)?);
    }
    let path = target.path.as_deref().unwrap_or_default();
    let slash = if path.is_empty() || path.starts_with('/') {
        ""
    } else {
        "/"
    };
    Ok(format!(
        "{}://localhost:{}{slash}{path}",
        target.protocol.as_deref().unwrap_or("http"),
        target.port.ok_or_else(missing)?,
    ))
}

impl ServerBrowser {
    /// The tab an agent names. A page held out of sight is not one of its
    /// tabs.
    async fn named(&self, thread_id: &str, tab_id: &str) -> Option<Arc<Tab>> {
        let tab = self.find(thread_id, tab_id).await.ok();
        tab.filter(|tab| !tab.private())
    }

    /// The pages of a thread, in the order they were made, without those a
    /// person holds out of sight.
    pub(crate) fn tabs_of(&self, thread_id: &str) -> Vec<Arc<Tab>> {
        let mut tabs: Vec<Arc<Tab>> = self
            .tabs()
            .iter()
            .filter(|((thread, _), _)| thread == thread_id)
            .filter_map(|(_, slot)| slot.tab.get().map(|(tab, _)| Arc::clone(tab)))
            .filter(|tab| !tab.private())
            .collect();
        tabs.sort_by_key(|tab| tab.created);
        tabs
    }

    /// The session's newest tab; else the thread's on screen, or used last.
    fn latest(&self, thread_id: &str, agent: &str) -> Option<Arc<Tab>> {
        let tabs = self.tabs_of(thread_id);
        let own = tabs
            .iter()
            .rev()
            .find(|tab| tab.control.agent_id() == Some(agent));
        own.or_else(|| {
            tabs.iter()
                .enumerate()
                .max_by_key(|(at, tab)| (visible(tab), tab.used_at(), Reverse(*at)))
                .map(|(_, tab)| tab)
        })
        .cloned()
    }

    async fn status(&self, tab: Option<&Arc<Tab>>, agent: &str) -> Value {
        let mut status = Map::new();
        let mut put = |key: &str, value: Value| {
            status.insert(key.to_owned(), value);
        };
        put("available", true.into());
        let Some(tab) = tab else {
            put("visible", false.into());
            put("tabId", Value::Null);
            put("url", Value::Null);
            put("title", Value::Null);
            put("loading", false.into());
            self.put_profiles(&mut status);
            return status.into();
        };
        let url = shown(tab);
        let title = match &url {
            Some(_) if tab.dialog().is_none() && !tab.has_failed() => {
                timeout(&*tab.clock, STATUS_READ, tab.page_title()).await
            }
            _ => None,
        }
        .filter(|title| !title.is_empty());
        if tab.drawn().is_some() {
            // In a task of its own: too late for this status, it goes on and is
            // there for the next.
            let page = Arc::clone(tab);
            let reading = tokio::spawn(async move { page.read_size().await });
            let _ = timeout(&*tab.clock, STATUS_READ, reading).await;
        }
        put("visible", visible(tab).into());
        if !visible(tab) {
            put("notVisibleReason", NOT_VISIBLE_REASON.into());
        }
        if tab.missed {
            put("profileWarning", DESKTOP_MISSED_WARNING.into());
        }
        put("tabId", tab.tab_id.clone().into());
        put("url", url.into());
        put("title", title.into());
        put("loading", tab.is_loading().into());
        if let Some(NavStatus::LoadFailed {
            url,
            code,
            description,
            ..
        }) = tab.load_error()
        {
            let url = text::without_data_payload(&url);
            put(
                "loadError",
                json!({ "url": url, "code": code, "description": description }),
            );
        }
        put(
            "control",
            json!({
                "owner": owner(tab),
                "ownedByCaller": tab.control.agent_id() == Some(agent),
                "generation": tab.control.generation(),
            }),
        );
        let dialog = tab.dialog().map(|dialog| dialog_status(&dialog));
        put("dialog", dialog.into());
        put("viewportSetting", json!(tab.setting()));
        let size = tab
            .known_size()
            .map(|(width, height)| json!({ "width": width, "height": height }));
        put("viewport", size.into());
        let chooser = tab
            .chooser()
            .map(|open| json!({ "multiple": open.multiple, "accept": open.accept }));
        put("fileChooser", chooser.into());
        let downloads: Vec<Value> = tab
            .kept
            .list()
            .iter()
            .map(|saved| {
                json!({
                    "fileName": saved.file_name,
                    "path": saved.path.to_string_lossy(),
                    "sizeBytes": saved.size_bytes,
                    "url": saved.url,
                    "completedAt": saved.completed_at,
                })
            })
            .collect();
        put("downloads", downloads.into());
        let tabs: Vec<Value> = self
            .tabs_of(&tab.thread_id)
            .iter()
            .map(|other| {
                let mut listed = json!({
                    "tabId": other.tab_id,
                    "url": shown(other),
                    "owner": owner(other),
                    "ownedByCaller": other.control.agent_id() == Some(agent),
                    "visible": visible(other),
                });
                if let Some(profile) = &other.profile_id {
                    listed["profileId"] = profile.clone().into();
                }
                listed
            })
            .collect();
        put("tabs", tabs.into());
        self.put_profiles(&mut status);
        status.into()
    }

    fn put_profiles(&self, status: &mut Map<String, Value>) {
        let (profiles, default) = self.profiles().status();
        status.insert("profiles".to_owned(), profiles);
        if let Some(default) = default {
            status.insert("defaultProfileId".to_owned(), default.into());
        }
    }

    /// An action that waited for its turn past what its caller waits is not
    /// started.
    fn in_time(&self, deadline: Duration, timeout_ms: u64) -> Result<(), HostError> {
        if self.clock.monotonic() < deadline {
            return Ok(());
        }
        Err(HostError::timed_out(
            "This browser request expired before it could start.".to_owned(),
            timeout_ms,
        ))
    }

    /// How many tabs of a thread are this agent session's.
    fn owned(&self, thread_id: &str, agent: &str) -> usize {
        let tabs = self.tabs_of(thread_id);
        tabs.iter()
            .filter(|tab| tab.control.agent_id() == Some(agent))
            .count()
    }

    /// The tab a call acts on. Only reading is open to another agent's tab.
    async fn require(&self, request: &Request) -> Result<Arc<Tab>, HostError> {
        let own = self.owned(&request.thread_id, &request.agent_session_id);
        if !request.tab_id_explicit && own > 1 {
            return Err(HostError::interrupted(
                "tabRequired",
                "Multiple tabs belong to this agent session. Pass a tabId from preview_open or preview_status tabs.",
            ));
        }
        let tab = match &request.tab_id {
            None => self.latest(&request.thread_id, &request.agent_session_id),
            Some(tab_id) => self.named(&request.thread_id, tab_id).await,
        };
        let tab = tab.ok_or_else(HostError::tab_not_found)?;
        let reads = matches!(
            request.operation,
            Operation::Status | Operation::Snapshot | Operation::WaitFor
        );
        if !reads && !tab.control.agent_may_act(&request.agent_session_id) {
            return Err(HostError::interrupted(
                "agentMismatch",
                "This tab belongs to another agent session. You can read it, but open your own tab to act.",
            ));
        }
        Ok(tab)
    }

    /// The tab whose recording a call stops.
    fn recording_tab(&self, request: &Request) -> Result<Arc<Tab>, HostError> {
        let agent = request.agent_session_id.as_str();
        let recording: Vec<Arc<Tab>> = self
            .tabs_of(&request.thread_id)
            .into_iter()
            .filter(|tab| tab.control.agent_may_act(agent) && tab.recording().is_some())
            .collect();
        let target = request.tab_id.clone().or_else(|| {
            self.latest(&request.thread_id, agent)
                .map(|tab| tab.tab_id.clone())
        });
        let only = (!request.tab_id_explicit && recording.len() == 1).then(|| &recording[0]);
        recording
            .iter()
            .find(|tab| Some(&tab.tab_id) == target.as_ref())
            .or(only)
            .cloned()
            .ok_or_else(|| HostError {
                tag: "PreviewAutomationRecordingNotActiveError".to_owned(),
                message: "No recording is active for this thread.".to_owned(),
                detail: None,
            })
    }

    async fn drop_session(&self, tab: &Tab) {
        self.sessions.close(&tab.thread_id, Some(&tab.tab_id));
        self.drop_tab(&(tab.thread_id.clone(), tab.tab_id.clone()))
            .await;
    }

    /// Sends a tab to `url` and waits for it to get to `stage`, if any.
    async fn go(
        &self,
        tab: &Arc<Tab>,
        url: &str,
        stage: Option<&str>,
        limit: u64,
    ) -> Result<(), HostError> {
        let started = self.clock.monotonic();
        let limit_time = Duration::from_millis(limit);
        tab.leave_busy_page(limit_time / 2).await;
        let Some(stage) = stage else {
            // Answered at once; what comes next waits until it is under way.
            let (page, url) = (Arc::clone(tab), url.to_owned());
            tab.control.track(async move {
                let navigating = page.unless_signing_in(page.navigate(&url));
                let sent = timeout(&*page.clock, limit_time, navigating)
                    .await
                    .flatten();
                if let Some(Err(error)) = sent {
                    tracing::debug!(%error, "a preview tab could not be sent to its address");
                }
            });
            return Ok(());
        };
        let downloads_before = tab.kept.count();
        let navigating = tab.unless_signing_in(tab.navigate(url));
        let Some(answer) = timeout(&*self.clock, limit_time, navigating).await else {
            return Err(HostError::timed_out(
                format!("page.goto: Timeout {limit}ms exceeded."),
                limit,
            ));
        };
        // Waiting ends with the prompt; the status says of it.
        let Some(answer) = answer else {
            return Ok(());
        };
        let answer = answer.map_err(HostError::execution)?;
        let is_aborted =
            { answer.error.as_ref() }.is_some_and(|error| error.contains("ERR_ABORTED"));
        // The app's engine does not say that it is a file.
        let is_file = answer.download
            || is_aborted && tab.drawn().is_some() && {
                let left =
                    limit_time.saturating_sub(self.clock.monotonic().saturating_sub(started));
                tab.saves(url, downloads_before, left).await
            };
        if is_file {
            return Err(HostError::execution(format!(
                "{url} is a file this browser cannot show, so it was downloaded instead. preview_status lists it under downloads."
            )));
        }
        if let Some(error) = &answer.error {
            // So that what is read next is the failed address, not the last one.
            if !is_aborted {
                tab.wait_for_error_page(Duration::from_secs(1)).await;
            }
            return Err(HostError::execution(format!(
                "Navigation to {url} failed: {}",
                net_error(error).1
            )));
        }
        let left = limit_time.saturating_sub(self.clock.monotonic().saturating_sub(started));
        let loaded = tab.wait_for(answer.loader.as_deref(), stage, left);
        match tab.unless_signing_in(loaded).await {
            Some(()) => assert_loaded(tab),
            None => Ok(()),
        }
    }

    /// The first load of a tab an agent has just made.
    async fn arrive(&self, tab: &Arc<Tab>, url: Option<&str>, limit: u64) -> Result<(), HostError> {
        let limit_time = Duration::from_millis(limit);
        if tab.drawn().is_some() {
            if url.is_none() {
                return Ok(());
            }
            let loaded = tab.wait_for_the_apps(limit_time);
            return match tab.unless_signing_in(loaded).await {
                Some(()) => assert_loaded(tab),
                None => Ok(()),
            };
        }
        // In a task of its own: given up, the load would be begun again.
        let page = Arc::clone(tab);
        let loading = tokio::spawn(async move { page.initial_load().await });
        let loading = tab.unless_signing_in(loading);
        let Some(loaded) = timeout(&*self.clock, limit_time, loading).await else {
            return Err(HostError::timed_out(
                format!("page.goto: Timeout {limit}ms exceeded."),
                limit,
            ));
        };
        let Some(loaded) = loaded else {
            return Ok(());
        };
        let Navigated {
            loader,
            error,
            download,
        } = loaded
            .map_err(HostError::execution)?
            .map_err(HostError::execution)?;
        let url = url.unwrap_or_default();
        if download {
            return Err(HostError::execution(format!(
                "{url} is a file this browser cannot show, so it was downloaded instead. preview_status lists it under downloads."
            )));
        }
        if let Some(error) = error {
            return Err(HostError::execution(format!("page.goto: {error} at {url}")));
        }
        let loaded = tab.wait_for(loader.as_deref(), "load", limit_time);
        match tab.unless_signing_in(loaded).await {
            Some(()) => assert_loaded(tab),
            None => Ok(()),
        }
    }

    async fn open(&self, request: &Request, deadline: Duration) -> Result<Value, HostError> {
        let agent = request.agent_session_id.as_str();
        let thread = request.thread_id.as_str();
        let input: OpenInput = read(&request.input)?;
        let url = input
            .url
            .as_deref()
            .map(address::normalize)
            .transpose()
            .map_err(HostError::execution)?;
        let reuse = input.reuse_existing_tab.unwrap_or(true);
        if reuse && !request.tab_id_explicit && self.owned(thread, agent) > 1 {
            return Err(HostError::interrupted(
                "tabRequired",
                "Multiple tabs are open. Pass tabId or reuseExistingTab=false.",
            ));
        }
        let found = match &request.tab_id {
            Some(tab_id) if reuse => self.named(thread, tab_id).await,
            _ => None,
        };
        if reuse && request.tab_id_explicit && found.is_none() {
            let desktop = self.sessions.list(thread).sessions.iter().any(|session| {
                Some(&session.tab_id) == request.tab_id.as_ref()
                    && session.runtime != Some(Runtime::Server)
            });
            return Err(if desktop {
                HostError::execution(
                    "This tab belongs to the desktop runtime. This environment's server browser cannot control desktop tabs. Omit tabId to open a server tab instead.",
                )
            } else {
                HostError {
                    message: "The requested server preview tab does not exist.".to_owned(),
                    ..HostError::tab_not_found()
                }
            });
        }
        // Another session's tab is reused only when it was named.
        let existing =
            found.filter(|tab| request.tab_id_explicit || tab.control.agent_id() == Some(agent));
        let limit = request.timeout_ms.min(NAVIGATION_TIMEOUT);
        let new = existing.is_none();
        let tab = match existing {
            Some(tab) => tab,
            None => {
                let profile = self.profiles().resolve(input.profile_id.as_deref())?;
                self.make(thread, url.clone(), profile, agent).await?
            }
        };
        if !new && tab.dialog().is_some() {
            return Err(pending_dialog());
        }
        let reveal = input.open.or(input.show);
        let opening = async {
            self.in_time(deadline, request.timeout_ms)?;
            // A new tab's first page may already ask for a sign-in.
            if tab
                .dialog()
                .is_some_and(|dialog| !new || dialog.auth.is_none())
            {
                return Err(pending_dialog());
            }
            if new {
                if let Err(error) = self.arrive(&tab, url.as_deref(), limit).await {
                    // The agent gets no id for it; a hidden tab left behind
                    // would be in the way of the next call.
                    // A tab opened on a file keeps it for the agent.
                    if !tab.opened_a_file() {
                        self.drop_session(&tab).await;
                    }
                    return Err(error);
                }
            } else if let Some(url) = &url {
                self.go(&tab, url, Some("load"), limit).await?;
            }
            if reveal != Some(false) {
                let force = reveal == Some(true);
                self.sessions
                    .request_reveal(&tab.thread_id, &tab.tab_id, force)
                    .map_err(HostError::execution)?;
                // Only an explicit show is sure to reach a client.
                if force {
                    let left = deadline.saturating_sub(self.clock.monotonic());
                    match tab.drawn() {
                        Some(_) if visible(&tab) => {}
                        Some(drawn) => {
                            drawn.await_shown(left.min(REVEAL_DRAWN_WAIT)).await;
                        }
                        None => tab.await_viewer(left.min(REVEAL_WAIT)).await,
                    }
                }
            }
            Ok(self.status(Some(&tab), agent).await)
        };
        tab.control
            .agent(agent, opening)
            .await
            .map_err(interrupted)?
    }

    /// Closes the agents' tabs in the app that were left longest, as many as
    /// it takes for one more (`freeIdleAgentSlot`): nothing else closes them.
    async fn free_idle_slot(&self, agent: &str) {
        loop {
            let (server_full, agent_full) = self.full(Some(agent));
            if !server_full || agent_full {
                return;
            }
            let before = self.clock.now_millis() - AGENT_TAB_IDLE_MS;
            let left = self
                .tabs()
                .values()
                .filter_map(|slot| slot.tab.get().map(|(tab, _)| Arc::clone(tab)))
                .filter(|tab| {
                    tab.control.agent_id().is_some() && !visible(tab) && tab.used_at() < before
                })
                .min_by_key(|tab| tab.used_at());
            let Some(left) = left else { return };
            self.drop_session(&left).await;
        }
    }

    async fn make(
        &self,
        thread_id: &str,
        url: Option<String>,
        profile_id: Option<String>,
        agent: &str,
    ) -> Result<Arc<Tab>, HostError> {
        self.close_idle(self.clock.now_millis()).await;
        self.free_idle_slot(agent).await;
        let asked = Open {
            thread_id: thread_id.to_owned(),
            url,
            profile_id,
            runtime: Some(Runtime::Server),
            reveal: Some(false),
            automation_owner: Some(agent.to_owned()),
            ..Open::default()
        };
        let Some(opened) = self.open_one_more(asked, |_| {}) else {
            return Err(HostError::interrupted("tabLimit", TAB_LIMIT));
        };
        let snapshot = opened.map_err(HostError::execution)?;
        match self.ensure(&snapshot).await {
            Ok(tab) => Ok(tab),
            Err(error) => {
                self.sessions.close(thread_id, Some(&snapshot.tab_id));
                Err(HostError::execution(error))
            }
        }
    }

    /// The operations that act on the page, one at a time.
    async fn act(
        &self,
        tab: &Arc<Tab>,
        request: &Request,
        deadline: Duration,
    ) -> Result<Value, HostError> {
        let is_elsewhere = matches!(
            request.operation,
            Operation::Navigate
                | Operation::Resize
                | Operation::SetColorScheme
                | Operation::Snapshot
        );
        if !is_elsewhere && tab.has_failed() {
            assert_loaded(tab)?;
        }
        match request.operation {
            Operation::Navigate => {
                let input: NavigateInput = read(&request.input)?;
                let url = resolve_address(&input)?;
                let stage = match input.readiness.as_deref() {
                    Some("none") => None,
                    Some("domContentLoaded") => Some("DOMContentLoaded"),
                    _ => Some("load"),
                };
                let limit = input.timeout_ms.unwrap_or(request.timeout_ms);
                tab.recorded("navigate", self.go(tab, &url, stage, limit))
                    .await?;
                Ok(self.status(Some(tab), &request.agent_session_id).await)
            }
            Operation::Resize => {
                let setting = resolve_viewport(&request.input)?;
                self.sessions
                    .resize(&tab.thread_id, &tab.tab_id, setting.clone())
                    .map_err(HostError::execution)?;
                tab.set_viewport(setting.clone())
                    .await
                    .map_err(HostError::execution)?;
                let (width, height) = tab.layout_size();
                Ok(json!({
                    "tabId": tab.tab_id,
                    "setting": setting,
                    "viewport": { "width": width, "height": height },
                }))
            }
            Operation::SetColorScheme => {
                let input: ColorSchemeInput = read(&request.input)?;
                let snapshot = self
                    .sessions
                    .adjust(
                        &tab.thread_id,
                        &tab.tab_id,
                        Some(input.color_scheme),
                        None,
                        Adjustment::default(),
                    )
                    .map_err(HostError::execution)?;
                tab.apply_rendering(snapshot.color_scheme, snapshot.zoom_factor)
                    .await
                    .map_err(HostError::execution)?;
                Ok(json!({ "tabId": tab.tab_id, "colorScheme": input.color_scheme }))
            }
            Operation::Snapshot => {
                let input: SnapshotInput = read(&request.input)?;
                tab.snapshot(
                    input.full_screenshot == Some(true),
                    input.pixels_required != Some(false),
                )
                .await
            }
            Operation::Evaluate => {
                let input: EvaluateInput = read(&request.input)?;
                tab.evaluate(
                    &input.expression,
                    input.await_promise.unwrap_or(true),
                    request.timeout_ms,
                )
                .await
            }
            Operation::RecordingStart => tab.start_recording(self.profiles().frame_rate()).await,
            Operation::WaitFor => {
                let input: act::Input = read(&request.input)?;
                tab.wait_until(&input).await
            }
            Operation::Click
            | Operation::Hover
            | Operation::Select
            | Operation::Drag
            | Operation::Upload
            | Operation::Type
            | Operation::Press
            | Operation::Scroll => {
                let mut input: act::Input = read(&request.input)?;
                // Clicking and typing stop when their caller stops waiting.
                if matches!(request.operation, Operation::Click | Operation::Type) {
                    let left = deadline.saturating_sub(self.clock.monotonic());
                    input.timeout_ms = u64::try_from(left.as_millis()).ok().map(|ms| ms.max(1));
                }
                tab.action(request.operation.name(), &input).await
            }
            other => Err(HostError::execution(format!(
                "The preview cannot {} yet.",
                other.name()
            ))),
        }
    }

    async fn run(&self, request: &Request) -> Result<Value, HostError> {
        let deadline = self.clock.monotonic() + Duration::from_millis(request.timeout_ms);
        let agent = request.agent_session_id.as_str();
        match request.operation {
            Operation::Status => {
                let tab = match &request.tab_id {
                    None => self.latest(&request.thread_id, agent),
                    Some(tab_id) => {
                        (self.existing(&request.thread_id, tab_id)).filter(|tab| !tab.private())
                    }
                };
                Ok(self.status(tab.as_ref(), agent).await)
            }
            Operation::Open => self.open(request, deadline).await,
            // Not behind what is running: it may be what unblocks it.
            Operation::Close => {
                let tab = self.require(request).await?;
                if tab.control.agent_id().is_none() {
                    return Err(HostError::interrupted(
                        "unclaimedTab",
                        "This tab has no agent owner. Ask the user to close it in the browser panel.",
                    ));
                }
                if tab.control.viewer().is_some() {
                    return Err(HostError::interrupted(
                        "humanControl",
                        "A human controls this tab.",
                    ));
                }
                self.drop_session(&tab).await;
                Ok(json!({}))
            }
            // Apart from the rest: a dialog or a call that waited too long
            // must not leave the capture running.
            Operation::RecordingStop => {
                let tab = self.recording_tab(request)?;
                let directory = self.config.state_dir.join("attachments");
                tab.control
                    .agent(agent, tab.stop_recording(&directory))
                    .await
                    .map_err(interrupted)?
            }
            Operation::Dialog => {
                let tab = self.require(request).await?;
                if tab.control.viewer().is_some() {
                    return Err(HostError::interrupted(
                        "humanControl",
                        "A human controls this tab.",
                    ));
                }
                let input: DialogInput = read(&request.input)?;
                let signing_in = tab.dialog().is_some_and(|dialog| dialog.auth.is_some());
                if signing_in && input.accept {
                    return Err(HostError::interrupted(
                        "dialogPending",
                        "Enter HTTP sign-in credentials in the Browser panel.",
                    ));
                }
                tab.answer_dialog(DialogAnswer {
                    accept: input.accept,
                    prompt_text: input.prompt_text.as_deref(),
                    auth_challenge_id: input.auth_challenge_id.as_deref(),
                    ..DialogAnswer::default()
                })
                .await
                .map_err(HostError::execution)?;
                Ok(self.status(Some(&tab), agent).await)
            }
            _ => {
                let tab = self.require(request).await?;
                let reads = matches!(request.operation, Operation::Snapshot | Operation::WaitFor);
                let acting = async {
                    self.in_time(deadline, request.timeout_ms)?;
                    if tab.dialog().is_some() {
                        return Err(pending_dialog());
                    }
                    let _operates = (!reads).then(|| tab.operates());
                    self.act(&tab, request, deadline).await
                };
                // Reading a tab somebody else holds waits for nothing and
                // takes nothing.
                if reads && !tab.control.agent_can_act(agent) {
                    if tab.dialog().is_some() {
                        return Err(HostError::interrupted(
                            "dialogPending",
                            "A browser dialog is pending. Read preview_status.",
                        ));
                    }
                    return self.act(&tab, request, deadline).await;
                }
                tab.control
                    .agent(agent, acting)
                    .await
                    .map_err(interrupted)?
            }
        }
    }
}

#[async_trait]
impl Host for ServerBrowser {
    async fn answer(&self, request: Request) -> Result<Value, HostError> {
        let result = self.run(&request).await;
        for tab in self.tabs_of(&request.thread_id) {
            if tab.control.agent_id() == Some(&request.agent_session_id)
                || request.tab_id.as_ref() == Some(&tab.tab_id)
            {
                tab.mark_used();
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resize_asks_for_the_size_upstream_would() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/broker.json")).unwrap();
        let cases = recorded["viewports"].as_array().unwrap();
        assert!(cases.len() > 40);
        for case in cases {
            let ours = resolve_viewport(&case["input"]).unwrap();
            assert_eq!(json!(ours), case["setting"], "{case}");
        }
    }
}
