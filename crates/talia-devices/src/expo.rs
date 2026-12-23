//! Expo's GraphQL API (`ExpoApi.ts`): which credential is used, who it belongs
//! to, and the calls on simulator sessions. The credential is held here alone
//! and sent to the one address the caller gives, which is Expo's (a redirect is
//! not followed). What Expo says of a failure is passed on, cut off and with the
//! credential cut out of it.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_prims::Clock;

use crate::env::HostEnv;
use crate::http::Http;

pub(crate) const API_URL: &str = "https://api.expo.dev/graphql";
const TIMEOUT: Duration = Duration::from_secs(30);
const CREATE: &str = "mutation T3CreateEasSimulatorSession($input:CreateDeviceRunSessionInput!){\
deviceRunSession{createDeviceRunSession(deviceRunSessionInput:$input){id}}}";
const SESSION: &str = "query T3EasSimulatorSession($id:ID!){deviceRunSessions{\
byId(deviceRunSessionId:$id){id status remoteConfig{__typename...on \
AgentDeviceRunSessionRemoteConfig{agentDeviceRemoteSessionUrl agentDeviceRemoteSessionToken \
webPreviewToken previewApiUrl}}}}}";
const ACTIVE: &str = "query T3ActiveEasSimulatorSessions($appId:String!\
$filter:DeviceRunSessionFilterInput){app{byId(appId:$appId){deviceRunSessionsPaginated(first:50 \
filter:$filter){edges{node{id status name}}}}}}";
const STOP: &str = "mutation T3StopEasSimulatorSession($id:ID!){deviceRunSession{\
ensureDeviceRunSessionStopped(deviceRunSessionId:$id){id status}}}";
const VIEWER: &str = "query T3ExpoViewer{meActor{__typename...on UserActor{username}...on \
Robot{firstName}accounts{name appsPaginated(first:100){edges{node{id fullName}}}}}}";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Settings,
    Env,
    EasLogin,
}

impl Source {
    pub(crate) const fn wire(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Env => "env",
            Self::EasLogin => "eas-login",
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Settings => "The access token saved for this host",
            Self::Env => "EXPO_TOKEN",
            Self::EasLogin => "The eas login session",
        }
    }
}

/// A header that signs a request in. It is not `Debug`, so that it cannot be
/// logged.
pub(crate) struct Credential {
    pub(crate) source: Source,
    header: &'static str,
    value: String,
}

/// Why there is no credential to use, named as upstream's errors are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NoCredential {
    pub(crate) name: &'static str,
    pub(crate) message: String,
}

/// Expo credentials are printable ASCII: anything else is a placeholder or a
/// paste gone wrong.
fn usable(source: Source, header: &'static str, value: &str) -> Result<Credential, NoCredential> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(NoCredential {
            name: "ExpoInvalidCredentialError",
            message: format!(
                "{} is not a usable Expo credential. Replace it.",
                source.name()
            ),
        });
    }
    Ok(Credential {
        source,
        header,
        value: match header {
            "authorization" => format!("Bearer {value}"),
            _ => value.to_owned(),
        },
    })
}

/// The session `eas login` and `expo login` keep.
fn login_secret(env: &HostEnv) -> Option<String> {
    #[derive(Deserialize)]
    struct State {
        auth: Option<Auth>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Auth {
        session_secret: Option<String>,
    }
    let home = env.home();
    if home.is_empty() {
        return None;
    }
    let file = std::path::Path::new(&home).join(".expo/state.json");
    let state: State = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let secret = state.auth?.session_secret?.trim().to_owned();
    (!secret.is_empty()).then_some(secret)
}

/// A token saved for the host, then `EXPO_TOKEN`, then the `eas login` session.
pub(crate) fn resolve(saved: &str, env: &HostEnv) -> Result<Credential, NoCredential> {
    let saved = saved.trim();
    if !saved.is_empty() {
        return usable(Source::Settings, "authorization", saved);
    }
    if let Some(token) = env.var("EXPO_TOKEN")
        && !token.trim().is_empty()
    {
        return usable(Source::Env, "authorization", token.trim());
    }
    match login_secret(env) {
        Some(secret) => usable(Source::EasLogin, "expo-session", &secret),
        None => Err(NoCredential {
            name: "ExpoNotSignedInError",
            message: "No Expo credential on the server: save an access token for this \
                      host, set EXPO_TOKEN, or run `eas login`."
                .to_owned(),
        }),
    }
}

/// Why a call to Expo failed (`toExpoApiError`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub(crate) status: Option<u16>,
    /// Expo answered and refused, so nothing was done. Otherwise what was
    /// asked for may have happened.
    pub(crate) rejected: bool,
    detail: String,
}

impl ApiError {
    pub(crate) fn message(&self, operation: &str) -> String {
        format!("Expo could not {operation}: {}", self.detail)
    }

    fn new(detail: impl Into<String>, status: Option<u16>, rejected: bool) -> Self {
        Self {
            status,
            rejected,
            detail: detail.into(),
        }
    }

    /// An answer that is not what was asked for.
    fn unreadable() -> Self {
        Self::new("unexpected response", None, false)
    }
}

pub(crate) struct Viewer {
    pub(crate) name: String,
    pub(crate) apps: Vec<Value>,
}

#[derive(Deserialize)]
struct Account {
    #[serde(rename = "appsPaginated")]
    apps: Page,
}

#[derive(Deserialize)]
struct Page {
    edges: Vec<Edge>,
}

#[derive(Deserialize)]
struct Edge {
    node: App,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct App {
    id: String,
    full_name: String,
}

/// What Expo says, without the credential and no longer than a panel shows.
fn scrub(text: &str, credential: &Credential) -> String {
    let token = credential.value.trim_start_matches("Bearer ");
    let clean = text
        .replace(&credential.value, "[redacted]")
        .replace(token, "[redacted]");
    clean.chars().take(300).collect()
}

/// The `data` of an answer without errors, or why there is none.
fn data(status: u16, body: &[u8], credential: &Credential) -> Result<Value, ApiError> {
    let answer: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let errors = answer["errors"].as_array().filter(|list| !list.is_empty());
    let success = (200..300).contains(&status);
    if errors.is_none()
        && success
        && let Some(data) = answer.get("data").filter(|data| !data.is_null())
    {
        return Ok(data.clone());
    }
    let errors = errors.map(Vec::as_slice).unwrap_or_default();
    let kind = |error: &Value| error["extensions"]["errorType"].as_str().map(str::to_owned);
    // A fault of Expo's own may follow a request that ran.
    let fault = errors.iter().any(|error| {
        let extensions = &error["extensions"];
        extensions["isTransient"] == true
            || kind(error).is_some_and(|kind| kind != "USER")
            || extensions["errorCode"] == "INTERNAL_SERVER_ERROR"
    });
    let users = errors
        .iter()
        .all(|error| kind(error).as_deref() == Some("USER"));
    let uncertain = !errors.is_empty()
        && (fault
            || answer
                .get("data")
                .is_some_and(|data| !(data.is_null() && users)));
    let rejected = status < 500 && !uncertain && (status >= 400 || !errors.is_empty());
    if status == 401 || status == 403 {
        let what = if credential.source == Source::EasLogin {
            "eas login session"
        } else {
            "access token"
        };
        let detail = format!("the {what} was rejected (HTTP {status})");
        return Err(ApiError::new(detail, Some(status), rejected));
    }
    if !errors.is_empty() {
        let messages: Vec<&str> = errors
            .iter()
            .filter_map(|error| error["message"].as_str())
            .collect();
        let detail = scrub(&messages.join("; "), credential);
        return Err(ApiError::new(detail, Some(status), rejected));
    }
    if success && !answer.is_null() {
        return Err(ApiError::unreadable());
    }
    let detail = format!("unexpected response (HTTP {status})");
    Err(ApiError::new(detail, Some(status), rejected))
}

/// One operation, answered with its `data`.
async fn call(
    http: &Http,
    url: &str,
    credential: &Credential,
    operation: &str,
    query: &str,
    variables: Value,
) -> Result<Value, ApiError> {
    let body = talia_json::stringify(&json!({
        "query": query, "operationName": operation, "variables": variables
    }));
    let headers = [
        (credential.header, credential.value.as_str()),
        (
            "accept",
            "application/graphql-response+json, application/json",
        ),
        ("content-type", "application/json"),
    ];
    let sent = http.send(Method::POST, url, &headers, Some(body.into_bytes()));
    match sent.await {
        Ok(reply) => data(reply.status, &reply.body, credential),
        Err(_) => Err(ApiError::new("Expo's API is unreachable", None, false)),
    }
}

/// [`call`], given 30 s on `clock`.
async fn timed(
    clock: &dyn Clock,
    call: impl Future<Output = Result<Value, ApiError>>,
) -> Result<Value, ApiError> {
    talia_prims::clock::timeout(clock, TIMEOUT, call)
        .await
        .unwrap_or_else(|| {
            Err(ApiError::new(
                "Expo's API did not answer in time",
                None,
                false,
            ))
        })
}

/// The calls on simulator sessions.
#[derive(Clone)]
pub(crate) struct Api {
    pub(crate) http: Http,
    pub(crate) url: String,
    pub(crate) clock: Arc<dyn Clock>,
}

/// What a session is asked to be.
pub(crate) struct NewSession<'a> {
    pub(crate) app_id: &'a str,
    pub(crate) android: bool,
    pub(crate) name: &'a str,
    /// agent-device's daemon there must speak the protocol of the one here.
    pub(crate) agent_version: &'a str,
    pub(crate) max_run_minutes: u64,
    pub(crate) max_idle_minutes: u64,
}

/// An address and the token for it, which grants full control of a device.
/// Not `Debug`, so that it cannot be logged.
#[derive(Clone)]
pub(crate) struct Endpoint {
    pub(crate) url: String,
    pub(crate) token: String,
}

/// A session as Expo tells of it.
pub(crate) struct Session {
    pub(crate) status: String,
    /// Once the simulator is ready: its agent-device daemon, and the preview
    /// server if there is one.
    pub(crate) endpoints: Option<(Endpoint, Option<Endpoint>)>,
}

impl Session {
    /// Expo ends sessions on its own at their limits.
    pub(crate) fn ended(&self) -> bool {
        matches!(self.status.as_str(), "STOPPED" | "ERRORED")
    }
}

/// A session of an app that is running or about to.
pub(crate) struct Active {
    pub(crate) id: String,
    /// Expo's sessions need no name, and others' may have none.
    pub(crate) name: Option<String>,
}

fn endpoint(remote: &Value, url: &str, token: &str) -> Option<Endpoint> {
    let text = |key: &str| remote[key].as_str().filter(|text| !text.is_empty());
    Some(Endpoint {
        url: text(url)?.to_owned(),
        token: text(token)?.to_owned(),
    })
}

impl Api {
    async fn ask(
        &self,
        credential: &Credential,
        operation: &str,
        query: &str,
        variables: Value,
    ) -> Result<Value, ApiError> {
        let call = call(
            &self.http, &self.url, credential, operation, query, variables,
        );
        timed(&*self.clock, call).await
    }

    /// Starts a session, which bills the account until it is stopped.
    pub(crate) async fn create(
        &self,
        credential: &Credential,
        new: &NewSession<'_>,
    ) -> Result<String, ApiError> {
        let input = json!({
            "appId": new.app_id,
            "platform": if new.android { "ANDROID" } else { "IOS" },
            "type": "AGENT_DEVICE",
            "packageVersion": new.agent_version,
            "name": new.name,
            "maxRunTimeMinutes": new.max_run_minutes,
            "maxIdleTimeMinutes": new.max_idle_minutes,
            // Expo issues the preview's address only when preview access is
            // configured.
            "corsOrigins": ["http://localhost"],
        });
        let operation = "T3CreateEasSimulatorSession";
        let data = self
            .ask(credential, operation, CREATE, json!({ "input": input }))
            .await?;
        let id = data["deviceRunSession"]["createDeviceRunSession"]["id"].as_str();
        id.map(str::to_owned).ok_or_else(ApiError::unreadable)
    }

    pub(crate) async fn session(
        &self,
        credential: &Credential,
        id: &str,
    ) -> Result<Session, ApiError> {
        let data = self
            .ask(
                credential,
                "T3EasSimulatorSession",
                SESSION,
                json!({ "id": id }),
            )
            .await?;
        let found = &data["deviceRunSessions"]["byId"];
        let status = found["status"].as_str().ok_or_else(ApiError::unreadable)?;
        let remote = &found["remoteConfig"];
        let mut endpoints = None;
        if remote["__typename"] == "AgentDeviceRunSessionRemoteConfig" {
            // Upstream's schema requires both of the daemon's: an answer without
            // them is refused, not waited on while the session bills.
            let text = |key: &str| remote[key].as_str().map(str::to_owned);
            let (Some(url), Some(token)) = (
                text("agentDeviceRemoteSessionUrl"),
                text("agentDeviceRemoteSessionToken"),
            ) else {
                return Err(ApiError::unreadable());
            };
            let preview = endpoint(remote, "previewApiUrl", "webPreviewToken");
            endpoints = Some((Endpoint { url, token }, preview));
        }
        Ok(Session {
            status: status.to_owned(),
            endpoints,
        })
    }

    pub(crate) async fn active_sessions(
        &self,
        credential: &Credential,
        app_id: &str,
    ) -> Result<Vec<Active>, ApiError> {
        let variables = json!({
            "appId": app_id,
            "filter": { "statuses": ["NEW", "QUEUED", "STARTING", "IN_PROGRESS"] },
        });
        let operation = "T3ActiveEasSimulatorSessions";
        let data = self.ask(credential, operation, ACTIVE, variables).await?;
        let edges = data["app"]["byId"]["deviceRunSessionsPaginated"]["edges"]
            .as_array()
            .ok_or_else(ApiError::unreadable)?;
        edges
            .iter()
            .map(|edge| {
                let node = &edge["node"];
                Some(Active {
                    id: node["id"].as_str()?.to_owned(),
                    name: node["name"].as_str().map(str::to_owned),
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(ApiError::unreadable)
    }

    pub(crate) async fn stop(&self, credential: &Credential, id: &str) -> Result<(), ApiError> {
        let operation = "T3StopEasSimulatorSession";
        let data = self
            .ask(credential, operation, STOP, json!({ "id": id }))
            .await?;
        let stopped = &data["deviceRunSession"]["ensureDeviceRunSessionStopped"];
        match stopped["status"].as_str() {
            Some(_) => Ok(()),
            None => Err(ApiError::unreadable()),
        }
    }
}

/// Who `credential` signs in as, and the projects they can run sessions under.
pub(crate) async fn viewer(
    http: &Http,
    url: &str,
    credential: &Credential,
) -> Result<Viewer, ApiError> {
    let sent = call(http, url, credential, "T3ExpoViewer", VIEWER, json!({}));
    let data = tokio::time::timeout(TIMEOUT, sent)
        .await
        .unwrap_or_else(|_| {
            Err(ApiError::new(
                "Expo's API did not answer in time",
                None,
                false,
            ))
        })?;
    let actor = &data["meActor"];
    let typename = actor["__typename"]
        .as_str()
        .ok_or_else(ApiError::unreadable)?;
    let accounts: Vec<Account> =
        Deserialize::deserialize(&actor["accounts"]).map_err(|_| ApiError::unreadable())?;
    // A user has a name, a robot a first name, which it may not have been given.
    let name = actor["username"]
        .as_str()
        .or_else(|| actor["firstName"].as_str())
        .unwrap_or(typename)
        .to_owned();
    let apps = accounts
        .into_iter()
        .flat_map(|account| account.apps.edges)
        .map(|edge| json!({ "id": edge.node.id, "fullName": edge.node.full_name }))
        .collect();
    Ok(Viewer { name, apps })
}
