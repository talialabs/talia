//! The budgets of a Console workspace (`v2/usageLimits.ts`), which only the
//! server knows, and which of its reading and the Go key's is shown
//! (`checkUsageLimits`, `driver.ts`).

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Deserializer, de};
use serde_json::{Value, json};
use talia_prims::{Clock, DateTimeUtc, collate, js, timeout};

use super::api::{Api, Failure};
use crate::adapter::Instance;

/// `probeFailedMessage`
const FAILED: &str = "OpenCode could not read workspace usage.";

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct Body {
    #[serde(rename = "location")]
    _location: Location,
    // Named so that it is required: the answer says `null` for no workspace.
    #[serde(deserialize_with = "Option::deserialize")]
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Location {
    #[serde(rename = "directory")]
    _directory: String,
}

#[derive(Deserialize)]
struct Data {
    workspace: Workspace,
    #[serde(default, deserialize_with = "present")]
    go: Option<Go>,
    budgets: Vec<Budget>,
}

#[derive(Deserialize)]
struct Workspace {
    id: String,
    #[serde(default, deserialize_with = "present")]
    name: Option<String>,
    #[serde(rename = "usageURL")]
    usage_url: String,
}

#[derive(Deserialize)]
struct Go {
    rolling: Meter,
    weekly: Meter,
    monthly: Meter,
}

#[derive(Deserialize)]
struct Meter {
    percent: f64,
    limited: bool,
    #[serde(rename = "resetsAt", deserialize_with = "instant")]
    resets_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Budget {
    id: String,
    limit: f64,
    spent: f64,
    scope: Scope,
    per: Per,
    coverage: Coverage,
    models: Vec<Model>,
    shared: bool,
    #[serde(deserialize_with = "instant")]
    resets_at: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Each,
    Combined,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Per {
    Set,
    Model,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Coverage {
    All,
    Models,
}

#[derive(Deserialize)]
struct Model {
    #[serde(rename = "providerID")]
    provider: String,
    #[serde(rename = "modelID")]
    model: String,
    name: String,
    #[serde(default, deserialize_with = "present")]
    spent: Option<f64>,
}

/// A key that may be left out, and is never `null`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

/// A time in milliseconds, as `new Date` takes it, written as text.
fn instant<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let millis = f64::deserialize(input)?;
    let bad = || de::Error::custom("not a time");
    if millis.abs() > 8_640_000_000_000_000.0 {
        return Err(bad());
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "`new Date` drops the fraction"
    )]
    let millis = millis as i64;
    DateTimeUtc::from_millis(millis)
        .map(DateTimeUtc::format_iso)
        .ok_or_else(bad)
}

/// A percentage as JavaScript writes it, between 0 and 100.
fn percent(value: f64) -> Value {
    let value = if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        0.0
    };
    if value.fract() == 0.0 {
        #[expect(clippy::cast_possible_truncation, reason = "between 0 and 100")]
        return json!(value as i64);
    }
    json!(value)
}

fn spent_of(spent: f64, limit: f64) -> Value {
    percent(if limit <= 0.0 {
        100.0
    } else {
        spent / limit * 100.0
    })
}

fn unavailable(checked_at: &str, reason: &str, message: Option<&str>) -> Value {
    let mut out = json!({
        "checkedAt": checked_at,
        "windows": [],
        "unavailable": { "reason": reason },
    });
    if let Some(message) = message {
        out["unavailable"]["message"] = message.into();
    }
    out
}

fn failed(checked_at: &str) -> Value {
    unavailable(checked_at, "probeFailed", Some(FAILED))
}

/// `readServerUsageLimits`. `None`: the server has no such route, and only the
/// Go key can tell.
async fn read(
    api: &Api,
    directory: Option<&str>,
    checked_at: &str,
    clock: &dyn Clock,
) -> Option<Value> {
    let asked = timeout(clock, LIMIT, ask(api, directory, checked_at)).await;
    match asked {
        Some(Ok(found)) => found,
        Some(Err(_)) | None => Some(failed(checked_at)),
    }
}

async fn ask(
    api: &Api,
    directory: Option<&str>,
    checked_at: &str,
) -> Result<Option<Value>, Failure> {
    let (status, media, bytes) = api
        .answer("/api/experimental/usage/limits", directory)
        .await?;
    if status == 404 || status == 405 || (status == 200 && media == "text/html") {
        return Ok(None);
    }
    // OpenCode names the cause, such as a Console login that ran out.
    if !(200..300).contains(&status) {
        let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let message = body["message"].as_str().map(js::trim);
        let message = message.filter(|message| !message.is_empty());
        let message = message.unwrap_or(FAILED);
        return Ok(Some(unavailable(checked_at, "probeFailed", Some(message))));
    }
    let body: Body = serde_json::from_slice(&bytes).map_err(|_| Failure::Unreadable)?;
    // OpenCode needs no Console workspace, so its absence is not worth a notice.
    let Some(data) = body.data else {
        return Ok(Some(unavailable(checked_at, "unsupported", None)));
    };
    Ok(Some(limits(api, directory, checked_at, data).await))
}

async fn limits(api: &Api, directory: Option<&str>, checked_at: &str, data: Data) -> Value {
    let Data {
        workspace,
        go,
        budgets,
    } = data;
    // A workspace with no budgets still tells that the Console was read.
    let fingerprint = format!("workspace:{}", workspace.id);
    let external = url::Url::parse(&workspace.usage_url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|url| {
            let name = workspace.name.as_deref().map(js::trim);
            let label = name.filter(|name| !name.is_empty());
            json!({ "label": label.unwrap_or(&workspace.id), "url": url.as_str() })
        });
    let mut out = if go.is_none() && budgets.is_empty() {
        // A Zen-only workspace has neither a Go subscription nor spend limits.
        unavailable(checked_at, "unsupported", None)
    } else {
        let every = budgets
            .iter()
            .any(|budget| budget.coverage == Coverage::All && budget.per == Per::Set);
        let providers = if every {
            console_providers(api, directory).await
        } else {
            Vec::new()
        };
        json!({ "checkedAt": checked_at, "windows": windows(go, &budgets, &providers) })
    };
    out["credentialFingerprint"] = fingerprint.into();
    if let Some(external) = external {
        out["externalUsage"] = external;
    }
    out
}

/// The providers the Console pays for, Go apart. None when they cannot be read.
async fn console_providers(api: &Api, directory: Option<&str>) -> Vec<String> {
    #[derive(Deserialize)]
    struct Providers {
        data: Vec<Provider>,
    }
    #[derive(Deserialize)]
    struct Provider {
        id: String,
        #[serde(rename = "integrationID", default, deserialize_with = "present")]
        integration: Option<String>,
    }
    let Ok((status, _, bytes)) = api.answer("/api/provider", directory).await else {
        return Vec::new();
    };
    if !(200..300).contains(&status) {
        return Vec::new();
    }
    let Ok(page) = serde_json::from_slice::<Providers>(&bytes) else {
        return Vec::new();
    };
    page.data
        .into_iter()
        .filter(|provider| {
            provider.integration.as_deref() == Some("opencode") && provider.id != "opencode-go"
        })
        .map(|provider| provider.id)
        .collect()
}

fn windows(go: Option<Go>, budgets: &[Budget], providers: &[String]) -> Vec<Value> {
    // The order of the kinds, then of the ids.
    let mut windows: Vec<(u8, String, Value)> = Vec::new();
    if let Some(go) = go {
        for (name, rank, kind, minutes, meter) in [
            ("rolling", 0, "session", Some(300), go.rolling),
            ("weekly", 1, "weekly", Some(10_080), go.weekly),
            ("monthly", 2, "monthly", None, go.monthly),
        ] {
            let id = format!("go_{name}");
            let used = if meter.limited { 100.0 } else { meter.percent };
            let mut window = json!({
                "id": id,
                "kind": kind,
                "label": format!("Go {kind}"),
                "usedPercent": percent(used),
                "resetsAt": meter.resets_at,
            });
            if let Some(minutes) = minutes {
                window["windowDurationMins"] = json!(minutes);
            }
            windows.push((rank, id, window));
        }
    }
    let mut budget_window = |id: String, label: String, used: Value, resets: &str| {
        let window = json!({
            "id": id,
            "kind": "other",
            "label": label,
            "usedPercent": used,
            "resetsAt": resets,
        });
        windows.push((3, id, window));
        windows.len() - 1
    };
    let mut targets = Vec::new();
    for budget in budgets {
        let shared = budget.shared || budget.scope == Scope::Combined;
        let scope = if shared { "Shared" } else { "Individual" };
        let suffix = format!("on the {} Console budget", scope.to_lowercase());
        let each = budget.per == Per::Model
            && budget.coverage == Coverage::Models
            && !budget.models.is_empty()
            && budget.models.iter().all(|model| model.spent.is_some());
        if each {
            for model in &budget.models {
                let name = format!("{}/{}", model.provider, model.model);
                let at = budget_window(
                    format!("budget_{}_{}_{}", budget.id, model.provider, model.model),
                    format!("{} {suffix}", model.name),
                    spent_of(model.spent.unwrap_or(budget.spent), budget.limit),
                    &budget.resets_at,
                );
                targets.push((at, "modelIds", vec![name]));
            }
            continue;
        }
        let covered = if budget.coverage == Coverage::All {
            "all spend".to_owned()
        } else {
            let names: Vec<&str> = budget.models.iter().map(|m| m.name.as_str()).collect();
            let names = names.join(", ");
            if names.is_empty() {
                "selected models".to_owned()
            } else {
                names
            }
        };
        let label = if budget.per == Per::Model {
            format!("Most used model across {covered} {suffix}")
        } else if budget.coverage == Coverage::All {
            format!("{scope} Console budget for all spend")
        } else {
            format!("{covered} {suffix}")
        };
        let at = budget_window(
            format!("budget_{}", budget.id),
            label,
            spent_of(budget.spent, budget.limit),
            &budget.resets_at,
        );
        // Spend per model added up cannot tell which model is used up.
        targets.push(if budget.per == Per::Model {
            (at, "modelIds", Vec::new())
        } else if budget.coverage == Coverage::Models {
            let models = budget.models.iter();
            let models = models.map(|m| format!("{}/{}", m.provider, m.model));
            (at, "modelIds", models.collect())
        } else {
            (at, "providerIds", providers.to_vec())
        });
    }
    for (at, key, ids) in targets {
        windows[at].2[key] = json!(ids);
    }
    windows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| collate::locale_compare(&a.1, &b.1))
    });
    windows.into_iter().map(|(_, _, window)| window).collect()
}

/// How many readings are remembered: a check that is not published must not
/// take the place of the one that is.
const KEPT: usize = 4;

/// The Console's readings that came beside limits of a Go key, by the time of
/// those (`workspaceUsage`).
#[derive(Default)]
pub(crate) struct Workspaces(Mutex<VecDeque<(String, Value)>>);

impl Workspaces {
    fn keep(&self, go: &Value, console: &Value) {
        let Some(at) = go["checkedAt"].as_str() else {
            return;
        };
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push_front((at.to_owned(), console.clone()));
        kept.truncate(KEPT);
    }

    /// The Console's reading beside `whole`, when those are a Go key's.
    pub fn beside(&self, whole: &Value) -> Option<Value> {
        let credential = whole["credentialFingerprint"].as_str();
        if credential.is_some_and(|credential| credential.starts_with("workspace:")) {
            return None;
        }
        let at = whole["checkedAt"].as_str()?;
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let found = kept.iter().find(|(checked, _)| checked == at);
        found.map(|(_, console)| console.clone())
    }
}

/// Whether the server of this version has no route for budgets.
pub(crate) fn is_unknown(instance: &Instance) -> bool {
    let version = instance.probed_version();
    let kept = instance.budgetless.lock();
    version.is_some() && *kept.unwrap_or_else(PoisonError::into_inner) == version
}

/// The limits of an instance of an OpenCode 2: the Console's when it has any,
/// else what `legacy`, the Go key's reader, finds.
pub(crate) async fn limits_of(
    instance: &Instance,
    checked_at: &str,
    legacy: impl Future<Output = Value>,
) -> Value {
    if is_unknown(instance) {
        return legacy.await;
    }
    let version = instance.probed_version();
    let cwd = instance.host.cwd.display().to_string();
    let connection = match instance.v2.connect(&cwd, &instance.env).await {
        Ok(connection) => connection,
        // Its sentence is not logged: it may quote what the server said.
        Err(_) => return failed(checked_at),
    };
    let directory = (!connection.external).then_some(cwd.as_str());
    let clock: &Arc<dyn Clock> = &instance.host.env.clock;
    let found = read(&connection.api, directory, checked_at, &**clock).await;
    drop(connection);
    if found.is_none() {
        let mut kept = instance
            .budgetless
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *kept = version;
    }
    if let Some(found) = &found
        && found["unavailable"]["reason"] != "unsupported"
    {
        return found.clone();
    }
    // With no Console workspace the server reports nothing, but a Go key on
    // this machine still has usage.
    let mut legacy = legacy.await;
    let fingerprint = found
        .as_ref()
        .and_then(|found| found.get("credentialFingerprint"));
    if let Some(fingerprint) = fingerprint {
        if legacy["needsUsageAccess"] == true {
            legacy["credentialFingerprint"] = fingerprint.clone();
            return legacy;
        }
        // The page shows the Go windows; every other pool is judged by these.
        let shown = legacy["windows"].as_array();
        if let Some(found) = &found
            && shown.is_some_and(|windows| !windows.is_empty())
        {
            instance.workspaces.keep(&legacy, found);
        }
    }
    match found {
        Some(found) if legacy["unavailable"]["reason"] == "unsupported" => found,
        _ => legacy,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::extract::{Request, State};
    use axum::http::header::CONTENT_TYPE;
    use axum::response::IntoResponse as _;
    use talia_prims::ManualClock;

    use super::*;
    use crate::client::Http;

    #[derive(Clone)]
    struct Scripted {
        answers: Value,
        asked: Arc<Mutex<Vec<String>>>,
    }

    async fn answer(State(it): State<Scripted>, request: Request) -> axum::response::Response {
        let asked = request.uri().to_string();
        let which = if asked.starts_with("/api/provider") {
            "providers"
        } else {
            "limits"
        };
        it.asked.lock().unwrap().push(asked);
        let what = it.answers[which].clone();
        if what.is_null() {
            return std::future::pending().await;
        }
        let status = u16::try_from(what["status"].as_u64().unwrap()).unwrap();
        let status = axum::http::StatusCode::from_u16(status).unwrap();
        let kind = what["type"].as_str().unwrap().to_owned();
        let body = what["body"].as_str().unwrap().to_owned();
        (status, [(CONTENT_TYPE, kind)], body).into_response()
    }

    /// The path and what its query says, however it is encoded.
    fn parts(url: &str) -> (String, Vec<(String, String)>) {
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        let query = url::form_urlencoded::parse(query.as_bytes());
        (path.to_owned(), query.into_owned().collect())
    }

    #[tokio::test]
    async fn reads_budgets_as_upstream() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/fixtures/usage2.json")).unwrap();
        let now = DateTimeUtc::from_millis(recorded["now"].as_i64().unwrap());
        let checked_at = now.unwrap().format_iso();
        for case in recorded["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let asked = Arc::new(Mutex::new(Vec::new()));
            let scripted = Scripted {
                answers: case["answers"].clone(),
                asked: Arc::clone(&asked),
            };
            let router = axum::Router::new().fallback(answer).with_state(scripted);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, router).await });
            let clock = ManualClock::at(0);
            let api = Api::new(
                Http::default(),
                &base,
                "parity-password",
                Arc::new(clock.clone()),
            );
            let directory = case["directory"].as_str();
            let reading = read(&api, directory, &checked_at, &clock);
            tokio::pin!(reading);
            let requests = case["requests"].as_array().unwrap();
            let late = case["answers"]
                .as_object()
                .unwrap()
                .iter()
                .any(|(which, what)| what.is_null() && (which == "limits" || requests.len() > 1));
            let found = if late {
                let all_asked = async {
                    while asked.lock().unwrap().len() < requests.len() {
                        tokio::task::yield_now().await;
                    }
                };
                tokio::select! {
                    found = &mut reading => panic!("{name}: answered early: {found:?}"),
                    () = all_asked => {}
                }
                clock.advance(LIMIT).await;
                reading.await
            } else {
                reading.await
            };
            assert_eq!(found.unwrap_or(Value::Null), case["read"], "{name}");
            let asked: Vec<_> = asked.lock().unwrap().iter().map(|url| parts(url)).collect();
            let expected: Vec<_> = requests
                .iter()
                .map(|url| parts(url.as_str().unwrap()))
                .collect();
            assert_eq!(asked, expected, "{name}");
        }
    }

    #[test]
    fn the_consoles_reading_goes_with_the_go_keys_of_the_same_check() {
        let workspaces = Workspaces::default();
        let at = |time: u32| json!({"checkedAt": time.to_string()});
        let console = |of: u32| json!({"credentialFingerprint": "workspace:1", "of": of});
        for time in 0..6 {
            workspaces.keep(&at(time), &console(time));
        }
        assert_eq!(workspaces.beside(&at(5)), Some(console(5)));
        assert_eq!(workspaces.beside(&at(2)), Some(console(2)));
        // Older ones are dropped, and the Console's own limits have none beside.
        assert_eq!(workspaces.beside(&at(1)), None);
        let own = json!({"checkedAt": "5", "credentialFingerprint": "workspace:1"});
        assert_eq!(workspaces.beside(&own), None);
    }
}
