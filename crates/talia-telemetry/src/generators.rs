//! `server.listTextGeneratorModels`: the models of the API a text generator is
//! set up for, and a test of it with one tiny request. The key goes only to the
//! API's own address, and a saved key only to the address it was saved for.
//!
//! Upstream `textGeneration/TextGenerators.ts` and `textGeneratorDrivers.ts`.
//! A key named in a secret provider is read when the API is asked, and no
//! sooner.
//!
//! `writing` asks a generator for the texts the server writes.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE};
use hyper::{Method, Request};
use regex::Regex;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_contracts::{
    ServerSettings, TextGeneratorConfig, TextGeneratorConfigApiKey, TextGeneratorKind,
};
use talia_contracts_rpc::ListTextGeneratorModelsInput;
use talia_kernel::{SecretReader, read_secret};
use talia_prims::collate::locale_compare;
use talia_prims::{Clock, timeout};
use talia_settings::SECRET_REDACTED;
use url::Url;

use crate::http::client;

mod writing;
pub(crate) use writing::Writing;

const LIST_TIMEOUT: Duration = Duration::from_secs(25);
const GENERATE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_MODEL_PAGES: usize = 10;
const MAX_ERROR_DETAIL: usize = 300;
const MAX_REPLY: usize = 8 * 1024 * 1024;
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Where a generator's requests go and what they are called in messages.
struct Connection {
    base: String,
    key: String,
    label: String,
    kind: TextGeneratorKind,
}

#[derive(Clone)]
struct Model {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    /// `OpenAI`'s name for it, or Anthropic's `display_name`.
    name: Option<String>,
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct Page {
    data: Vec<Listed>,
    has_more: Option<bool>,
    last_id: Option<String>,
}

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    finish_reason: Option<String>,
    message: ChoiceMessage,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    content: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    stop_reason: Option<String>,
    content: Vec<Block>,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
}

fn saved_key(config: &TextGeneratorConfig) -> Option<&str> {
    match &config.api_key {
        TextGeneratorConfigApiKey::TrimmedString(key) => Some(key.as_ref()),
        TextGeneratorConfigApiKey::SecretReference(_) => None,
    }
}

/// What to connect with: the settings the client has not saved yet, or those it
/// has. A key shown redacted stands for the saved one, at the saved address.
fn chosen(
    given: Option<TextGeneratorConfig>,
    saved: Option<&TextGeneratorConfig>,
) -> Option<TextGeneratorConfig> {
    let Some(mut given) = given else {
        return saved.cloned();
    };
    if saved_key(&given) == Some(SECRET_REDACTED) {
        given.api_key = match saved {
            Some(saved) if saved.base_url == given.base_url => saved.api_key.clone(),
            _ => TextGeneratorConfigApiKey::TrimmedString(Default::default()),
        };
    }
    Some(given)
}

/// What messages call a generator: its label, or else the host it reaches.
fn label_of(config: &TextGeneratorConfig) -> String {
    match &config.label {
        Some(Some(label)) => label.as_ref().to_owned(),
        _ => Url::parse(config.base_url.as_ref())
            .ok()
            .and_then(|url| {
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            })
            .unwrap_or_else(|| "The model API".to_owned()),
    }
}

async fn connection(
    config: &TextGeneratorConfig,
    secrets: Option<&dyn SecretReader>,
) -> Result<Connection, String> {
    let base = config.base_url.as_ref().to_owned();
    let label = label_of(config);
    let key = match &config.api_key {
        TextGeneratorConfigApiKey::TrimmedString(key) => key.as_ref().to_owned(),
        TextGeneratorConfigApiKey::SecretReference(reference) => {
            let secret = read_secret(secrets, reference).await;
            secret
                .map_err(|unresolved| unresolved.to_string())?
                .reveal()
                .to_owned()
        }
    };
    Ok(Connection {
        base,
        key,
        label,
        kind: config.kind,
    })
}

/// What a refusal says, cut where upstream cuts it: at 300 UTF-16 units, without
/// splitting a character.
fn refusal(label: &str, status: u16, body: Option<&Value>) -> String {
    let reason = match status {
        401 | 403 => "rejected the API key".to_owned(),
        404 => "couldn't find that model or endpoint".to_owned(),
        429 => "is rate-limiting requests".to_owned(),
        _ => format!("returned HTTP {status}"),
    };
    let message = body
        .and_then(|body| body.pointer("/error/message")?.as_str())
        .map(str::trim)
        .unwrap_or_default();
    let mut units = 0;
    let detail: String = message
        .chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= MAX_ERROR_DETAIL
        })
        .collect();
    if detail.is_empty() {
        format!("{label} {reason}.")
    } else {
        format!("{label} {reason}: {detail}")
    }
}

/// As `fetch` sends a header: a secret may end in a newline.
fn header_value(text: &str) -> &str {
    text.trim_matches(['\t', '\n', '\r', ' '])
}

impl Connection {
    /// The API's address with `path` below it.
    fn endpoint(&self, path: &str) -> Option<Url> {
        let mut url = Url::parse(&self.base).ok()?;
        url.set_query(None);
        url.set_fragment(None);
        let below = format!("{}{path}", url.path().trim_end_matches('/'));
        url.set_path(&below);
        // Upstream's `fetch` refuses an address with a user name.
        (url.username().is_empty() && url.password().is_none()).then_some(url)
    }

    /// Sends one request and reads a 2xx JSON reply; anything else becomes a
    /// message for a person. A redirect is not followed: it could carry the key
    /// elsewhere.
    async fn send<T: DeserializeOwned>(
        &self,
        url: Option<Url>,
        body: Option<Value>,
    ) -> Result<T, String> {
        let label = &self.label;
        let unreachable =
            || format!("Couldn't reach {label}. Check the base URL and your connection.");
        let url = url.ok_or_else(unreachable)?;
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut request = Request::builder().method(method).uri(url.as_str());
        match self.kind {
            TextGeneratorKind::Anthropic => {
                request = request
                    .header("x-api-key", header_value(&self.key))
                    .header("anthropic-version", ANTHROPIC_VERSION);
            }
            TextGeneratorKind::OpenaiCompatible if !self.key.is_empty() => {
                let bearer = format!("Bearer {}", self.key);
                request = request.header(AUTHORIZATION, header_value(&bearer));
            }
            TextGeneratorKind::OpenaiCompatible => {}
        }
        let body = match body {
            Some(body) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Full::from(talia_json::to_string(&body).map_err(|_| unreachable())?)
            }
            None => Full::<Bytes>::default(),
        };
        let request = request.body(body).map_err(|_| unreachable())?;
        let response = client()
            .ok_or_else(unreachable)?
            .request(request)
            .await
            .map_err(|_| unreachable())?;
        let status = response.status();
        if status.is_redirection() {
            return Err(unreachable());
        }
        let body = Limited::new(response.into_body(), MAX_REPLY);
        let body: Option<Value> = match body.collect().await {
            Ok(body) => serde_json::from_slice(&body.to_bytes()).ok(),
            Err(_) => None,
        };
        if !status.is_success() {
            return Err(refusal(label, status.as_u16(), body.as_ref()));
        }
        body.and_then(|body| serde_json::from_value(body).ok())
            .ok_or_else(|| format!("{label} returned a reply T3 Code couldn't read."))
    }

    async fn models(&self) -> Result<Vec<Model>, String> {
        let anthropic = self.kind == TextGeneratorKind::Anthropic;
        let mut models: Vec<Model> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_MODEL_PAGES {
            let mut url = self.endpoint("/models");
            if let Some(url) = url.as_mut().filter(|_| anthropic) {
                let mut query = url.query_pairs_mut();
                query.append_pair("limit", "1000");
                if let Some(after) = &after {
                    query.append_pair("after_id", after);
                }
            }
            let page: Page = self.send(url, None).await?;
            for listed in page.data {
                let id = listed.id.trim().to_owned();
                if id.is_empty() {
                    continue;
                }
                let name = if anthropic {
                    listed.display_name
                } else {
                    listed.name
                };
                let name = name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty());
                let model = Model {
                    name: name.unwrap_or(&id).to_owned(),
                    id,
                };
                // Anthropic's pages can name a model twice: the later one counts.
                match places.get(&model.id) {
                    Some(&place) if anthropic => models[place] = model,
                    _ => {
                        places.insert(model.id.clone(), models.len());
                        models.push(model);
                    }
                }
            }
            let more = anthropic && page.has_more == Some(true);
            match page.last_id.filter(|last| !last.is_empty()) {
                Some(last) if more && after.as_ref() != Some(&last) => after = Some(last),
                _ => break,
            }
        }
        models.sort_by(|left, right| locale_compare(&left.id, &right.id));
        Ok(models)
    }

    /// What the model says to `prompt`, trimmed and never empty.
    async fn generate(&self, model: &str, prompt: &str) -> Result<String, String> {
        let label = &self.label;
        let messages = json!([{"role": "user", "content": prompt}]);
        let limit = || format!("{label} reached its output limit.");
        let text = match self.kind {
            TextGeneratorKind::OpenaiCompatible => {
                let body = json!({"model": model, "messages": messages});
                let url = self.endpoint("/chat/completions");
                let reply: Completion = self.send(url, Some(body)).await?;
                let choice = reply.choices.into_iter().next();
                if choice
                    .as_ref()
                    .is_some_and(|c| c.finish_reason.as_deref() == Some("length"))
                {
                    return Err(limit());
                }
                choice.and_then(|c| c.message.content).unwrap_or_default()
            }
            TextGeneratorKind::Anthropic => {
                let body = json!({"model": model, "max_tokens": 8192, "messages": messages});
                let reply: Message = self.send(self.endpoint("/messages"), Some(body)).await?;
                if reply.stop_reason.as_deref() == Some("max_tokens") {
                    return Err(limit());
                }
                let texts = reply.content.into_iter().filter(|b| b.kind == "text");
                texts.filter_map(|block| block.text).collect()
            }
        };
        let text = talia_prims::js::trim(&text);
        if text.is_empty() {
            return Err(format!("{label} returned no text."));
        }
        Ok(text.to_owned())
    }

    /// Asks the model for a word, which tries the key too.
    async fn try_model(&self, model: &str) -> Result<(), String> {
        self.generate(model, "Reply with OK.").await.map(drop)
    }
}

/// The model a test asks when the client names none: a small one by its name.
fn small_one(models: &[Model]) -> Option<&str> {
    let small = Regex::new(r"(?i)(?:^|[^a-z])(?:haiku|mini|flash|nano)(?:$|[^a-z])").ok();
    let found = models.iter().find(|model| {
        small
            .as_ref()
            .is_some_and(|small| small.is_match(&model.id))
    });
    found
        .or_else(|| models.first())
        .map(|model| model.id.as_str())
}

fn listed(models: &[Model]) -> Value {
    let models = models
        .iter()
        .map(|model| json!({"id": model.id, "name": model.name}));
    Value::Array(models.collect())
}

#[derive(Default)]
pub(crate) struct Generators {
    /// By generator: the settings it was asked with and what it listed.
    held: Mutex<HashMap<String, (TextGeneratorConfig, Value)>>,
}

impl Generators {
    /// The result, or upstream's `TextGeneratorError.detail`.
    pub(crate) async fn list(
        &self,
        clock: &dyn Clock,
        settings: &ServerSettings,
        secrets: Option<&dyn SecretReader>,
        input: ListTextGeneratorModelsInput,
    ) -> Result<Value, String> {
        let id: &str = input.id.as_ref();
        let saved = serde_json::to_value(&settings.text_generators)
            .ok()
            .and_then(|all| all.get(id).cloned())
            .and_then(|one| serde_json::from_value::<TextGeneratorConfig>(one).ok());
        let given = input.config.flatten();
        let test = input.test.flatten() == Some(true);
        let fresh = given.is_some() || test || input.refresh.flatten() == Some(true);
        let config = chosen(given, saved.as_ref())
            .ok_or_else(|| "That text generator no longer exists.".to_owned())?;
        if !fresh {
            let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((with, models)) = held.get(id)
                && *with == config
            {
                return Ok(json!({"models": models}));
            }
        }
        let connection = connection(&config, secrets).await?;
        let late = || format!("{} took too long to respond.", connection.label);
        let models = timeout(clock, LIST_TIMEOUT, connection.models())
            .await
            .ok_or_else(late)??;
        if test {
            let model = input.model.flatten().map(|model| model.as_ref().to_owned());
            let model = model
                .or_else(|| small_one(&models).map(str::to_owned))
                .ok_or_else(|| format!("{} lists no models to test with.", connection.label))?;
            timeout(clock, GENERATE_TIMEOUT, connection.try_model(&model))
                .await
                .ok_or_else(late)??;
            return Ok(json!({"models": listed(&models), "testedModel": model}));
        }
        let models = listed(&models);
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(id.to_owned(), (config, models.clone()));
        Ok(json!({"models": models}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_ends_in_a_newline_fits_a_header() {
        assert_eq!(header_value("made-up\n"), "made-up");
        assert_eq!(header_value("Bearer made-up\r\n"), "Bearer made-up");
    }
}
