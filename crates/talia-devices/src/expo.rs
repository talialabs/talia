//! Expo's GraphQL API (`ExpoApi.ts`): which credential is used, and who it
//! belongs to. Nothing Expo says, and nothing of the credential, is passed on in
//! an error.

use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::env::HostEnv;
use crate::http::Http;

pub(crate) const API_URL: &str = "https://api.expo.dev/graphql";
const TIMEOUT: Duration = Duration::from_secs(30);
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

/// Expo credentials are printable ASCII: anything else is a placeholder or a
/// paste gone wrong.
fn usable(source: Source, header: &'static str, value: &str) -> Result<Credential, String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(format!(
            "{} is not a usable Expo credential. Replace it.",
            source.name()
        ));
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
pub(crate) fn resolve(saved: &str, env: &HostEnv) -> Result<Credential, String> {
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
        None => Err(
            "No Expo credential on the server: save an access token for this \
                     host, set EXPO_TOKEN, or run `eas login`."
                .to_owned(),
        ),
    }
}

/// What kind of failure an answer was (`toExpoApiError`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ApiError {
    pub(crate) status: Option<u16>,
    /// Expo answered and refused, so nothing was done.
    pub(crate) rejected: bool,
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

/// The `data` of an answer without errors, or what kind of failure it was.
fn data(status: u16, body: &[u8]) -> Result<Value, ApiError> {
    let failed = |rejected: bool| ApiError {
        status: Some(status),
        rejected,
    };
    let refused = (400..500).contains(&status);
    if status == 401 || status == 403 {
        return Err(failed(true));
    }
    let answer: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let errors = answer["errors"].as_array().filter(|list| !list.is_empty());
    if let Some(errors) = errors {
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
        let uncertain = fault
            || answer
                .get("data")
                .is_some_and(|data| !(data.is_null() && users));
        return Err(failed(status < 500 && !uncertain));
    }
    if !(200..300).contains(&status) {
        return Err(failed(refused));
    }
    match answer.get("data") {
        Some(data) => Ok(data.clone()),
        None => Err(failed(false)),
    }
}

/// Who `credential` signs in as, and the projects they can run sessions under.
pub(crate) async fn viewer(
    http: &Http,
    url: &str,
    credential: &Credential,
) -> Result<Viewer, ApiError> {
    let body = talia_json::stringify(&json!({
        "query": VIEWER, "operationName": "T3ExpoViewer", "variables": {}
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
    let Ok(Ok(reply)) = tokio::time::timeout(TIMEOUT, sent).await else {
        return Err(ApiError::default());
    };
    let data = data(reply.status, &reply.body)?;
    let unreadable = ApiError {
        status: Some(reply.status),
        rejected: false,
    };
    let actor = &data["meActor"];
    let typename = actor["__typename"].as_str().ok_or(unreadable)?;
    let accounts: Vec<Account> =
        Deserialize::deserialize(&actor["accounts"]).map_err(|_| unreadable)?;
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
