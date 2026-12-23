//! Bitbucket Cloud, over its REST API (`BitbucketApi`) with the token of
//! Settings or of the `T3CODE_BITBUCKET_*` variables. The token goes to the
//! API's address and nowhere else; a redirect to another origin loses it.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hyper::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;
use talia_kernel::{SecretReader, read_secret, secret_reference};

use super::{Hosted, Unanswered, Urls, text};
use crate::github::Method;
use crate::remote::encode_component;

pub(crate) const DEFAULT_API: &str = "https://api.bitbucket.org/2.0";
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// What `fetch` follows.
const MAX_REDIRECTS: usize = 20;
const TIMEOUT: Duration = Duration::from_secs(30);
const LOCATOR: &str = "Bitbucket repositories must be specified as workspace/repository.";

/// A token, which is only ever written into a header.
pub(crate) struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// Whose account asks.
#[derive(Debug)]
pub(crate) enum Credential {
    Access(Secret),
    Api { email: String, token: Secret },
}

impl Credential {
    pub(crate) fn header(&self) -> Option<HeaderValue> {
        let value = match self {
            Self::Access(token) => format!("Bearer {}", token.0),
            Self::Api { email, token } => {
                format!("Basic {}", STANDARD.encode(format!("{email}:{}", token.0)))
            }
        };
        let mut value = HeaderValue::from_str(&value).ok()?;
        value.set_sensitive(true);
        Some(value)
    }
}

/// `HEADER_SAFE`: another value could make an error that holds it, so it counts
/// as not set.
fn safe(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
}

fn held(access: &str, email: &str, token: &str) -> Option<Credential> {
    if safe(access) {
        return Some(Credential::Access(Secret(access.to_owned())));
    }
    (safe(email) && safe(token)).then(|| Credential::Api {
        email: email.to_owned(),
        token: Secret(token.to_owned()),
    })
}

/// The name of the secret provider that could not give a token of Settings.
#[derive(Debug)]
pub(crate) struct Unreadable(pub(crate) String);

/// A credential field of Settings: the text it holds, or the secret it names.
async fn held_in(value: &Value, secrets: Option<&dyn SecretReader>) -> Result<String, Unreadable> {
    match value {
        Value::String(value) => Ok(value.clone()),
        Value::Object(_) => {
            let provider = value["provider"].as_str().unwrap_or_default();
            let reference =
                secret_reference(value).ok_or_else(|| Unreadable(provider.to_owned()))?;
            let secret = read_secret(secrets, &reference).await;
            let secret = secret.map_err(|unresolved| Unreadable(unresolved.provider))?;
            Ok(secret.reveal().to_owned())
        }
        _ => Ok(String::new()),
    }
}

/// `resolveCredential`: the tokens of Settings, else those of the environment.
///
/// # Errors
///
/// A secret of Settings that its provider could not give: it never passes for
/// a missing token, which would let another account answer.
pub(crate) async fn credential(
    settings: &Value,
    env: &HashMap<String, String>,
    secrets: Option<&dyn SecretReader>,
) -> Result<Option<Credential>, Unreadable> {
    let access = held_in(&settings["accessToken"], secrets).await?;
    let token = if safe(&access) {
        String::new()
    } else {
        held_in(&settings["apiToken"], secrets).await?
    };
    let email = settings["email"].as_str().unwrap_or_default();
    let variable = |name: &str| env.get(name).map(String::as_str).unwrap_or_default();
    Ok(held(&access, email, &token).or_else(|| {
        held(
            variable("T3CODE_BITBUCKET_ACCESS_TOKEN"),
            variable("T3CODE_BITBUCKET_EMAIL"),
            variable("T3CODE_BITBUCKET_API_TOKEN"),
        )
    }))
}

/// The account that is set up, without its token.
pub(crate) enum Configured {
    Access,
    Api(String),
    Nothing,
    /// A token of Settings names a secret this provider could not give.
    Unreadable(String),
}

pub(crate) async fn configured(
    settings: &Value,
    env: &HashMap<String, String>,
    secrets: Option<&dyn SecretReader>,
) -> Configured {
    match credential(settings, env, secrets).await {
        Ok(Some(Credential::Access(_))) => Configured::Access,
        Ok(Some(Credential::Api { email, .. })) => Configured::Api(email),
        Ok(None) => Configured::Nothing,
        Err(Unreadable(provider)) => Configured::Unreadable(provider),
    }
}

/// `parseBitbucketRepositorySlug`: the last two parts of a name or a URL.
fn slug(value: &str) -> Option<(&str, &str)> {
    let value = talia_prims::js::trim(value);
    let value = value.strip_suffix(".git").unwrap_or(value);
    let mut parts = value.rsplit('/').filter(|part| !part.is_empty());
    let repository = parts.next()?;
    Some((parts.next()?, repository))
}

impl Hosted {
    /// The answer to one request for `path` of the API.
    async fn api(&self, path: &str) -> Result<(u16, Vec<u8>), Unanswered> {
        let (settings, _) = self.settings.bitbucket();
        let secrets = self.settings.secrets();
        let credential = credential(&settings, &self.env, secrets.as_deref()).await;
        let credential = credential.map_err(|_| Unanswered::default())?;
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(value) = credential.as_ref().and_then(Credential::header) {
            headers.insert(AUTHORIZATION, value);
        }
        let base = self.env.get("T3CODE_BITBUCKET_API_BASE_URL");
        let base = base.map_or(DEFAULT_API, String::as_str);
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let asked = self.http.send_following(
            MAX_REDIRECTS,
            Method::GET,
            &url,
            headers,
            None,
            MAX_BYTES,
            None,
        );
        let answer = talia_prims::timeout(self.clock.as_ref(), TIMEOUT, asked)
            .await
            .and_then(Result::ok)
            .ok_or_else(Unanswered::default)?;
        Ok((answer.status, answer.body))
    }

    pub(super) async fn bitbucket(&self, repository: &str) -> Result<Urls, Unanswered> {
        let (workspace, name) = slug(repository).ok_or_else(|| Unanswered::told(LOCATOR))?;
        let path = format!(
            "/repositories/{}/{}",
            encode_component(workspace),
            encode_component(name)
        );
        let (status, body) = self.api(&path).await?;
        match status {
            200..300 => {}
            404 => return Err(Unanswered::not_found(&format!("{workspace}/{name}"))),
            _ => return Err(Unanswered::default()),
        }
        let found: Value = serde_json::from_slice(&body).map_err(|_| Unanswered::default())?;
        cloned_from(&found).ok_or_else(Unanswered::default)
    }
}

/// `normalizeRepositoryCloneUrls`.
fn cloned_from(found: &Value) -> Option<Urls> {
    let name_with_owner = text(&found["full_name"])?;
    let html = text(&found["links"]["html"]["href"]);
    let named = |wanted: &str| {
        let clones = found["links"]["clone"].as_array()?;
        let named = clones.iter().find(|each| {
            each["name"]
                .as_str()
                .is_some_and(|name| name.trim().eq_ignore_ascii_case(wanted))
        })?;
        text(&named["href"])
    };
    let https = named("https").or_else(|| html.clone());
    let url = https.clone().unwrap_or_else(|| name_with_owner.clone());
    let ssh_url = named("ssh")
        .or(https)
        .unwrap_or_else(|| name_with_owner.clone());
    Some(Urls {
        name_with_owner,
        url,
        ssh_url,
    })
}
