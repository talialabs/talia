//! The preview's calls, as `ws.ts` answers them.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest, RpcSink, Streaming};
use talia_contracts::TrimmedNonEmptyString as Name;
use url::{Position, Url};

use crate::browser::ServerBrowser;
use crate::browser::reported::{Catalog, Profile};
use crate::feature::Shared;
use crate::model::{
    Adjustment, Clear, ColorScheme, NavStatus, PreviewError, Runtime, Viewport, ZOOM_LEVELS,
};
use crate::sessions::{Open, Sessions, Status};

const URL_MOST: usize = 2048;
const TAB_ID_MOST: usize = 128;
const PROFILE_ID_MOST: usize = 64;
const PROFILE_NAME_MOST: usize = 48;
const PROFILES_MOST: usize = 24;

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn refused(error: &PreviewError) -> RpcError {
    RpcError::Fail(error.to_value())
}

fn encode(value: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(die)
}

/// What the contract's schemas check beyond the shape.
trait Input: DeserializeOwned {
    fn valid(&self) -> bool;
}

fn decode<T: Input>(payload: Value) -> Result<T, RpcError> {
    let input: T = serde_json::from_value(payload).map_err(die)?;
    if input.valid() {
        Ok(input)
    } else {
        Err(die("the payload is outside the contract's limits"))
    }
}

/// The length as JavaScript counts it.
fn fits(text: &str, most: usize) -> bool {
    text.encode_utf16().count() <= most
}

fn profile_id_allowed(id: &str) -> bool {
    fits(id, PROFILE_ID_MOST) && !id.chars().any(char::is_control)
}

fn zoom_allowed(zoom: Option<f64>) -> bool {
    zoom.is_none_or(|zoom| ZOOM_LEVELS.iter().any(|level| (level - zoom).abs() < 1e-9))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenInput {
    thread_id: Name,
    url: Option<Name>,
    viewport: Option<Viewport>,
    profile_id: Option<Name>,
    runtime: Option<Runtime>,
    color_scheme: Option<ColorScheme>,
    zoom_factor: Option<f64>,
    reveal: Option<bool>,
    /// talia's own: the native app says that a tab stays with the server's browser.
    #[serde(default)]
    headless: Option<bool>,
}

impl Input for OpenInput {
    fn valid(&self) -> bool {
        self.url.as_deref().is_none_or(|url| fits(url, URL_MOST))
            && self.viewport.as_ref().is_none_or(Viewport::is_valid)
            && self.profile_id.as_deref().is_none_or(profile_id_allowed)
            && zoom_allowed(self.zoom_factor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadInput {
    thread_id: Name,
}

impl Input for ThreadInput {
    fn valid(&self) -> bool {
        true
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloseInput {
    thread_id: Name,
    tab_id: Option<Name>,
}

impl Input for CloseInput {
    fn valid(&self) -> bool {
        self.tab_id
            .as_deref()
            .is_none_or(|id| fits(id, TAB_ID_MOST))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeInput {
    thread_id: Name,
    tab_id: Name,
    viewport: Viewport,
}

impl Input for ResizeInput {
    fn valid(&self) -> bool {
        fits(&self.tab_id, TAB_ID_MOST) && self.viewport.is_valid()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdjustInput {
    thread_id: Name,
    tab_id: Name,
    color_scheme: Option<ColorScheme>,
    zoom_factor: Option<f64>,
    hard_reload: Option<bool>,
    clear: Option<Clear>,
}

impl Input for AdjustInput {
    fn valid(&self) -> bool {
        fits(&self.tab_id, TAB_ID_MOST) && zoom_allowed(self.zoom_factor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportInput {
    thread_id: Name,
    tab_id: Name,
    nav_status: NavStatus,
    can_go_back: bool,
    can_go_forward: bool,
}

impl Input for ReportInput {
    fn valid(&self) -> bool {
        fits(&self.tab_id, TAB_ID_MOST)
            && self
                .nav_status
                .url()
                .is_none_or(|url| !url.trim().is_empty() && fits(url, URL_MOST))
    }
}

#[derive(Deserialize)]
struct ProfileInput {
    id: Name,
    name: Name,
    kind: crate::browser::reported::Kind,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesInput {
    profiles: Vec<ProfileInput>,
    default_profile_id: Name,
    /// For an agent's recordings.
    recording_frame_rate: Option<u8>,
}

impl Input for ProfilesInput {
    fn valid(&self) -> bool {
        self.profiles.len() <= PROFILES_MOST
            && self.profiles.iter().all(|profile| {
                profile_id_allowed(&profile.id) && fits(&profile.name, PROFILE_NAME_MOST)
            })
            && profile_id_allowed(&self.default_profile_id)
            && matches!(self.recording_frame_rate, None | Some(30 | 60))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClearProfileInput {
    profile_id: Name,
}

impl Input for ClearProfileInput {
    fn valid(&self) -> bool {
        profile_id_allowed(&self.profile_id)
    }
}

/// `preview.clearProfile`: deletes the profile's cookies and stored data.
async fn clear_profile(browser: &ServerBrowser, payload: Value) -> Result<Value, RpcError> {
    let input: ClearProfileInput = decode(payload)?;
    let profile = input.profile_id.to_string();
    match browser.clear_profile(&profile).await {
        Ok(()) => Ok(Value::Null),
        Err(error) => Err(RpcError::Fail(json!({
            "_tag": "PreviewClearProfileError",
            "profileId": profile,
            "cause": { "name": "Error", "message": error.to_string() },
        }))),
    }
}

fn report_profiles(services: &Shared, request: RpcRequest) -> Result<Value, RpcError> {
    let input: ProfilesInput = decode(request.payload)?;
    let profiles = input
        .profiles
        .into_iter()
        .map(|profile| Profile {
            id: profile.id.to_string(),
            name: profile.name.to_string(),
            kind: profile.kind,
        })
        .collect();
    let catalog = Catalog {
        profiles,
        default_profile_id: input.default_profile_id.to_string(),
    };
    let browser = &services.get().browser;
    let frame_rate = input.recording_frame_rate.map(u32::from);
    browser
        .profiles()
        .report(&request.session, catalog, frame_rate);
    Ok(Value::Null)
}

/// A page held out of sight is asked for by the address its client reaches
/// this server at, which the browser here may not reach, as behind a forwarded
/// port. The browser asks this server itself.
fn nearer(url: String, near: &str) -> String {
    match Url::parse(&url) {
        Ok(asked) if asked.path().starts_with("/api/assets/") => {
            format!("{near}{}", &asked[Position::BeforePath..])
        }
        _ => url,
    }
}

fn open(sessions: &Sessions, near: &str, payload: Value) -> Result<Value, RpcError> {
    let input: OpenInput = decode(payload)?;
    let snapshot = sessions
        .open(Open {
            thread_id: input.thread_id.to_string(),
            url: input.url.map(|url| match input.reveal {
                // Only the native app opens a person's tab out of sight.
                Some(false) => nearer(url.to_string(), near),
                _ => url.to_string(),
            }),
            viewport: input.viewport,
            profile_id: input.profile_id.map(|id| id.to_string()),
            runtime: input.runtime,
            color_scheme: input.color_scheme,
            zoom_factor: input.zoom_factor,
            reveal: input.reveal,
            headless: input.headless == Some(true),
            automation_owner: None,
            opener_tab_id: None,
        })
        .map_err(|error| refused(&error))?;
    encode(snapshot)
}

fn list(sessions: &Sessions, payload: Value) -> Result<Value, RpcError> {
    let input: ThreadInput = decode(payload)?;
    Ok(sessions.list(&input.thread_id).to_value())
}

fn close(sessions: &Sessions, payload: Value) -> Result<Value, RpcError> {
    let input: CloseInput = decode(payload)?;
    sessions.close(&input.thread_id, input.tab_id.as_deref());
    Ok(Value::Null)
}

fn resize(sessions: &Sessions, payload: Value) -> Result<Value, RpcError> {
    let input: ResizeInput = decode(payload)?;
    let snapshot = sessions
        .resize(&input.thread_id, &input.tab_id, input.viewport)
        .map_err(|error| refused(&error))?;
    encode(snapshot)
}

fn adjust(sessions: &Sessions, payload: Value) -> Result<Value, RpcError> {
    let input: AdjustInput = decode(payload)?;
    let snapshot = sessions
        .adjust(
            &input.thread_id,
            &input.tab_id,
            input.color_scheme,
            input.zoom_factor,
            Adjustment {
                hard_reload: input.hard_reload == Some(true),
                clear: input.clear,
            },
        )
        .map_err(|error| refused(&error))?;
    encode(snapshot)
}

fn report_status(sessions: &Sessions, payload: Value) -> Result<Value, RpcError> {
    let input: ReportInput = decode(payload)?;
    let status = Status {
        nav_status: input.nav_status,
        can_go_back: input.can_go_back,
        can_go_forward: input.can_go_forward,
    };
    sessions
        // A client never speaks for the server's own browser.
        .report_status(&input.thread_id, &input.tab_id, status, false)
        .map_err(|error| refused(&error))?;
    Ok(Value::Null)
}

type Call = fn(&Sessions, Value) -> Result<Value, RpcError>;

struct Events(Shared);

#[async_trait]
impl Streaming for Events {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let mut events = self.0.get().sessions.subscribe();
        loop {
            let event = tokio::select! {
                event = events.recv() => event,
                () = request.cancelled.cancelled() => return Ok(()),
            };
            let Some(event) = event else { return Ok(()) };
            sink.send(vec![encode(event)?]).await?;
        }
    }
}

pub(crate) fn register(app: &mut Registry, services: &Shared) {
    let opening = services.clone();
    app.unary("preview.open", move |request: RpcRequest| {
        let services = opening.get();
        let answer = open(&services.sessions, &services.near, request.payload);
        std::future::ready(answer)
    });
    let calls: [(&str, Call); 5] = [
        ("preview.list", list),
        ("preview.close", close),
        ("preview.resize", resize),
        ("preview.adjust", adjust),
        ("preview.reportStatus", report_status),
    ];
    for (method, call) in calls {
        let services = services.clone();
        app.unary(method, move |request: RpcRequest| {
            let answer = call(&services.get().sessions, request.payload);
            std::future::ready(answer)
        });
    }
    let clearing = services.clone();
    app.unary("preview.clearProfile", move |request: RpcRequest| {
        let browser = Arc::clone(&clearing.get().browser);
        async move { clear_profile(&browser, request.payload).await }
    });
    let reporting = services.clone();
    app.unary("preview.reportProfiles", move |request: RpcRequest| {
        std::future::ready(report_profiles(&reporting, request))
    });
    app.stream("subscribePreviewEvents", Events(services.clone()));
}
