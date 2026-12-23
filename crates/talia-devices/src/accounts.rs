//! Checking a credential before a host is saved: `device.easAccount` and
//! `device.simlockIdentity`. Which token goes to which gateway is decided here.

use std::time::Duration;

use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use url::Url;

use crate::env::HostEnv;
use crate::expo;
use crate::http::Http;

const GATEWAY_TIMEOUT: Duration = Duration::from_secs(15);
const AGENT_DEVICE_PATH: &str = "/v1/agent-device";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EasAccountInput {
    host_id: Option<String>,
    /// A token or a reference to one.
    access_token: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SimlockIdentityInput {
    gateway_url: Option<String>,
    host_id: Option<String>,
    agent_token: Option<Value>,
}

/// The saved host of `list` called `id`, as the settings file writes it.
fn saved_host(list: impl serde::Serialize, id: Option<&str>) -> Option<Value> {
    let id = id?;
    let list = serde_json::to_value(list).ok()?;
    let found = list.as_array()?.iter().find(|host| host["id"] == id)?;
    Some(found.clone())
}

/// The secret a credential setting holds. One that names a secret provider is
/// refused rather than passed over, so that no other account is used in its
/// place: talia reads no secret providers yet.
pub(crate) fn required(settings: &ServerSettings, value: &Value) -> Result<String, String> {
    if let Some(text) = value.as_str() {
        return Ok(text.to_owned());
    }
    let provider = value["provider"].as_str().unwrap_or_default();
    let providers = serde_json::to_value(&settings.secret_providers).unwrap_or(Value::Null);
    let label = providers[provider]["label"]
        .as_str()
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .unwrap_or(provider);
    Err(format!(
        "Could not read the credential from the secret provider \"{label}\". Unlock or fix it in \
         Settings, then try again."
    ))
}

/// Whether a setting holds or names anything.
fn set(value: &Value) -> bool {
    value.is_object() || value.as_str().is_some_and(|text| !text.is_empty())
}

pub(crate) async fn eas_account(
    env: &HostEnv,
    http: &Http,
    api_url: &str,
    settings: &ServerSettings,
    input: EasAccountInput,
) -> Result<Value, String> {
    let saved = saved_host(&settings.eas_device_hosts, input.host_id.as_deref())
        .map(|host| host["accessToken"].clone());
    let token = input
        .access_token
        .or(saved)
        .filter(|token| !token.is_null());
    let token = match &token {
        Some(token) => required(settings, token)?,
        None => String::new(),
    };
    let credential = expo::resolve(&token, env).map_err(|none| none.message)?;
    match expo::viewer(http, api_url, &credential).await {
        Ok(viewer) => Ok(json!({
            "signedInAs": viewer.name,
            "credentialSource": credential.source.wire(),
            "apps": viewer.apps,
        })),
        Err(error) => Err(match error.status {
            Some(status @ (401 | 403)) => {
                format!("Expo rejected the credential (HTTP {status}).")
            }
            _ if error.rejected => "Expo refused the account check.".to_owned(),
            _ => "Could not complete the Expo account check.".to_owned(),
        }),
    }
}

/// Whether two addresses are the same scheme, host and port. Addresses without
/// an origin of their own are the same as none.
fn same_origin(left: &str, right: &str) -> bool {
    match (Url::parse(left), Url::parse(right)) {
        (Ok(left), Ok(right)) => left.origin() == right.origin(),
        _ => false,
    }
}

/// The gateway and token this machine's own `agent-device` is set up with.
fn machine_token(env: &HostEnv) -> Option<(String, String)> {
    let base = env.var("AGENT_DEVICE_DAEMON_BASE_URL")?;
    let token = env.var("AGENT_DEVICE_DAEMON_AUTH_TOKEN")?;
    let gateway = base
        .trim()
        .trim_end_matches('/')
        .strip_suffix(AGENT_DEVICE_PATH)?;
    let token = token.trim();
    (!token.is_empty() && Url::parse(gateway).is_ok())
        .then(|| (gateway.to_owned(), token.to_owned()))
}

/// Why a Simlock gateway gave no usable answer, without its own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GatewayFailure {
    Unreachable,
    Status(u16),
    Unreadable,
}

impl GatewayFailure {
    /// `describeGatewayFailure`.
    pub(crate) fn describe(self, gateway: &str, owner: &str) -> String {
        match self {
            Self::Unreachable => format!("Could not reach the Simlock gateway at {gateway}."),
            Self::Status(401 | 403) => {
                format!("The Simlock gateway refused the agent token for {owner}.")
            }
            Self::Status(status) => {
                format!("The Simlock gateway at {gateway} answered HTTP {status}.")
            }
            Self::Unreadable => {
                format!("The Simlock gateway at {gateway} sent an answer T3 could not read.")
            }
        }
    }
}

/// A request to a gateway with a token, and the JSON it answers. A redirect is
/// not followed, so the token goes nowhere else.
pub(crate) async fn gateway_request(
    http: &Http,
    method: Method,
    url: &str,
    token: &str,
    body: Option<Value>,
) -> Result<Value, GatewayFailure> {
    let bearer = format!("Bearer {token}");
    let mut headers = vec![("authorization", bearer.as_str())];
    let body = body.map(|body| talia_json::stringify(&body).into_bytes());
    if body.is_some() {
        headers.push(("content-type", "application/json"));
    }
    let sent = http.send(method, url, &headers, body);
    let Ok(Ok(reply)) = tokio::time::timeout(GATEWAY_TIMEOUT, sent).await else {
        return Err(GatewayFailure::Unreachable);
    };
    if !reply.ok() {
        return Err(GatewayFailure::Status(reply.status));
    }
    serde_json::from_slice(&reply.body).map_err(|_| GatewayFailure::Unreadable)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenSource {
    Entered,
    Settings,
    Env,
}

impl TokenSource {
    const fn wire(self) -> &'static str {
        match self {
            Self::Entered => "entered",
            Self::Settings => "settings",
            Self::Env => "env",
        }
    }
}

/// The saved token, else this machine's; each only for the gateway it belongs
/// to, so that an address being typed is sent neither.
pub(crate) fn token_for(
    env: &HostEnv,
    settings: &ServerSettings,
    gateway: &str,
    saved: Option<&Value>,
) -> Result<Option<(String, TokenSource)>, String> {
    if let Some(host) = saved
        && set(&host["agentToken"])
        && same_origin(host["gatewayUrl"].as_str().unwrap_or_default(), gateway)
    {
        let token = required(settings, &host["agentToken"])?;
        return Ok(Some((token, TokenSource::Settings)));
    }
    Ok(machine_token(env)
        .filter(|(own, _)| same_origin(own, gateway))
        .map(|(_, token)| (token, TokenSource::Env)))
}

#[derive(Deserialize)]
struct Identity {
    name: String,
    role: String,
}

pub(crate) async fn simlock_identity(
    env: &HostEnv,
    http: &Http,
    settings: &ServerSettings,
    input: SimlockIdentityInput,
) -> Result<Value, String> {
    let gateway = input
        .gateway_url
        .filter(|url| !url.is_empty())
        .or_else(|| machine_token(env).map(|(gateway, _)| gateway))
        .map(|url| url.strip_suffix('/').map(str::to_owned).unwrap_or(url))
        .filter(|url| !url.is_empty())
        .ok_or("This machine's agent-device does not point at a Simlock gateway.")?;
    let saved = saved_host(&settings.simlock_device_hosts, input.host_id.as_deref());
    let found = match input.agent_token.filter(set) {
        Some(entered) => Some((required(settings, &entered)?, TokenSource::Entered)),
        None => token_for(env, settings, &gateway, saved.as_ref())?,
    };
    let Some((token, source)) = found else {
        return Err(match saved {
            Some(host) if set(&host["agentToken"]) => {
                "The saved token is for another gateway. Enter one for this gateway."
            }
            _ => "No agent token for this gateway on this machine.",
        }
        .to_owned());
    };

    let owner = match source {
        TokenSource::Env => "this machine",
        _ => "this environment",
    };
    let url = format!(
        "{}/v1/identity",
        gateway.strip_suffix('/').unwrap_or(&gateway)
    );
    let answer = gateway_request(http, Method::GET, &url, &token, None)
        .await
        .map_err(|failure| failure.describe(&gateway, owner))?;
    let identity: Identity = serde_json::from_value(answer)
        .map_err(|_| GatewayFailure::Unreadable.describe(&gateway, owner))?;
    if identity.role != "agent" {
        return Err(format!(
            "That is a {} token. Create one with --role agent.",
            identity.role
        ));
    }
    Ok(json!({
        "gatewayUrl": gateway,
        "signedInAs": identity.name,
        "tokenSource": source.wire(),
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use anyhow::Context as _;
    use serde_json::{Value, json};

    use super::{machine_token, token_for};
    use crate::env::{HostEnv, Os};

    /// Which token goes where, as upstream decides it.
    #[test]
    fn a_token_is_chosen_as_upstream_chooses_it() -> anyhow::Result<()> {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/expected/accounts.json"))?;
        let settings = serde_json::from_value(json!({}))?;
        for case in expected["tokens"].as_array().context("no cases")? {
            let variables = &expected["environments"][case["env"].as_u64().unwrap_or(0) as usize];
            let env = HostEnv {
                os: Os::Linux,
                vars: variables
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(name, value)| (name.into(), value.as_str().unwrap_or_default().into()))
                    .collect::<BTreeMap<_, _>>(),
                cwd: PathBuf::new(),
            };
            let machine = machine_token(&env)
                .map(|(gateway, token)| json!({ "gatewayUrl": gateway, "agentToken": token }));
            assert_eq!(machine.unwrap_or(Value::Null), case["machine"], "{case}");
            let url = case["url"].as_str().context("no url")?;
            let found = token_for(&env, &settings, url, case.get("saved"))
                .map_err(anyhow::Error::msg)?
                .map(|(token, source)| json!({ "agentToken": token, "source": source.wire() }));
            assert_eq!(found.unwrap_or(Value::Null), case["found"], "{case}");
        }
        Ok(())
    }
}
