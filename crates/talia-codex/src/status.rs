//! What the provider list says about an instance: the main path of
//! `CodexProvider.ts`. A check starts an app-server of its own and asks it for
//! the account, the models and the skills. The account's limits, advice about
//! the version, and the settings that change a model's defaults are missing.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_codex_client::{Client, Error, Handler, RequestError};
use talia_kernel::ProviderStatus;
use talia_model::ProviderInstanceId;
use talia_prims::clock::timeout;
use talia_prims::js;

use crate::host::Host;
use crate::session::initialize_params;
use crate::settings::{Instance, NOT_YET};

mod managed;

/// `PREFERRED_DEFAULT_CODEX_MODELS`
const PREFERRED: [&str; 4] = [
    "gpt-6.3-astra",
    "gpt-6-astra",
    "gpt-5.6-sol",
    "gpt-5.6-terra",
];
/// `CODEX_AUTH_PROBE_TIMEOUT_MS`
const LIMIT: Duration = Duration::from_secs(20);
/// What is optional has to be there before the account is given up too.
const MARGIN: Duration = Duration::from_millis(250);

/// The models of an instance, which its adapter reads defaults from.
pub(crate) type Models = Arc<RwLock<Arc<Vec<Value>>>>;

pub(crate) struct Status {
    pub id: ProviderInstanceId,
    pub host: Host,
    pub instance: Instance,
    pub models: Models,
}

struct Found {
    installed: bool,
    version: Option<String>,
    status: &'static str,
    auth: Value,
    message: Option<String>,
    models: Vec<Value>,
    skills: Vec<Value>,
    modes: Option<Vec<&'static str>>,
}

impl Found {
    fn without_account(installed: bool, status: &'static str, message: String) -> Self {
        Self {
            installed,
            version: None,
            status,
            auth: json!({ "status": "unknown" }),
            message: Some(message),
            models: Vec::new(),
            skills: Vec::new(),
            modes: None,
        }
    }
}

/// The probe's app-server says nothing of interest unasked.
struct Deaf;

#[async_trait]
impl Handler for Deaf {
    async fn notification(&self, _method: &str, _params: Value) {}

    async fn request(&self, method: &str, _params: Value) -> Result<Value, Error> {
        Err(RequestError::method_not_found(method).into())
    }

    async fn terminated(&self, _error: &Error) {}
}

#[async_trait]
impl ProviderStatus for Status {
    fn pending(&self, _now: i64) -> Value {
        let message = "Codex provider status has not been checked in this session yet.";
        let mut snapshot =
            self.snapshot(Found::without_account(false, "warning", message.to_owned()));
        if self.runs_managed() {
            snapshot["auth"]["subscriptionSharing"] = true.into();
        }
        snapshot
    }

    async fn check(&self, now: i64) -> Value {
        if !self.instance.settings.enabled {
            return self.pending(now);
        }
        let is_managed = self.instance.settings.managed;
        let mut snapshot = match self.host.managed.as_ref().filter(|_| is_managed) {
            Some(managed) => self.check_managed(managed, now).await,
            None => self.snapshot(self.probe().await),
        };
        let listed = snapshot["models"].as_array().cloned().unwrap_or_default();
        *self.models.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(listed);
        snapshot["versionAdvisory"] = json!({
            "status": "unknown",
            "currentVersion": snapshot["version"],
            "latestVersion": null,
            "updateCommand": null,
            "canUpdate": false,
            "canInstallVersion": false,
            "checkedAt": talia_prims::datetime::DateTimeUtc::from_millis(now)
                .map(|at| at.format_iso())
                .unwrap_or_default(),
            "message": null,
        });
        snapshot
    }
}

impl Status {
    /// Whether the server keeps the login and has a Codex for it.
    fn runs_managed(&self) -> bool {
        self.instance.settings.managed && self.host.managed.is_some()
    }

    fn snapshot(&self, mut found: Found) -> Value {
        let settings = &self.instance.settings;
        if !settings.enabled {
            let message = "Codex is disabled in T3 Code settings.";
            found = Found::without_account(false, "disabled", message.to_owned());
        }
        let mut out = json!({
            "displayName": "Codex",
            "continuation": { "groupKey": self.instance.continuation_key() },
            "showInteractionModeToggle": true,
            "reportsContextWindow": true,
            "investigatesCheckout": true,
            // Installing a `codex` for the others is not built yet. An account that
            // cannot be used has no sign-in either, but only with this does the
            // app show why.
            "setup": { "canAuthenticate": true, "canInstall": self.runs_managed() },
            "enabled": settings.enabled,
            "installed": found.installed,
            "version": found.version,
            "status": found.status,
            "auth": found.auth,
            "models": with_custom(found.models, &settings.custom_models),
            // `/compact`, `/goal` and `/feedback` are missing.
            "slashCommands": [],
            "skills": found.skills,
        });
        if self.runs_managed() {
            let home = &self.instance.home;
            out["runtimePaths"] = json!({ "homePath": home.shared, "shadowHomePath": home.own });
        }
        if let Some(message) = found.message {
            out["message"] = message.into();
        }
        if let Some(modes) = found.modes {
            out["supportedRuntimeModes"] = json!(modes);
        }
        out
    }

    async fn probe(&self) -> Found {
        if self.instance.settings.managed {
            return Found::without_account(false, "error", NOT_YET.to_owned());
        }
        self.probe_with(&self.instance).await
    }

    async fn probe_with(&self, instance: &Instance) -> Found {
        let locks = match instance.prepare().await {
            Ok(locks) => locks,
            Err(error) => return Found::without_account(false, "error", error.to_string()),
        };
        let mut found = self.ask_codex(instance).await;
        if !locks.is_empty() && found.status != "error" {
            found.status = "warning";
            let message = found.message.into_iter().chain([own_locks(&locks)]);
            found.message = Some(message.collect::<Vec<_>>().join(" "));
        }
        found
    }

    async fn ask_codex(&self, instance: &Instance) -> Found {
        let settings = &instance.settings;
        // The catalog is the machine's, so no project's settings may join in.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let folder = cwd.display().to_string();
        let marker = self.host.env.uuids.v4();
        let command = instance.app_server(cwd, marker);
        let connection = match (self.host.spawn)(&command) {
            Ok(connection) => connection,
            Err(error) => {
                // Most often it is not installed. The page says so; upstream logs nothing.
                tracing::info!(%error, "Codex did not start");
                let hint = if settings.binary_path == "codex" {
                    " Installing ChatGPT or Codex desktop may not add codex to PATH."
                } else {
                    " Make sure the configured executable exists and can be run."
                };
                let message = format!(
                    "Could not start Codex CLI (`{}`). Check Settings → Providers → Codex → Binary path on the server.{hint}",
                    settings.binary_path
                );
                return Found::without_account(false, "error", message);
            }
        };
        let client = Client::open(connection, Arc::new(Deaf));
        let clock = &self.host.env.clock;
        let asked = timeout(&**clock, LIMIT, self.ask(&client, &folder)).await;
        client.close().await;
        match asked {
            None => {
                let message = "Timed out while checking Codex app-server provider status.";
                Found::without_account(true, "error", message.to_owned())
            }
            Some(Err(error)) => {
                let message = format!("Codex app-server provider probe failed: {error}.");
                Found::without_account(true, "error", message)
            }
            Some(Ok(found)) => found,
        }
    }

    async fn ask(&self, client: &Client, folder: &str) -> Result<Found, Error> {
        let clock = &self.host.env.clock;
        let deadline = clock.sleep(LIMIT.saturating_sub(MARGIN));
        let initialized = client
            .request("initialize", Some(initialize_params()))
            .await?;
        client.notify("initialized", None)?;
        regex!(VERSION, r"/([^\s]+)");
        let agent = initialized["userAgent"].as_str().unwrap_or_default();
        let version = VERSION.captures(agent).map(|found| found[1].to_owned());

        let answer = client.request("account/read", Some(json!({}))).await?;
        let account = &answer["account"];
        let mut found = Found {
            installed: true,
            version,
            status: "ready",
            auth: auth(account),
            message: None,
            models: Vec::new(),
            skills: Vec::new(),
            modes: None,
        };
        let is_managed = self.instance.settings.managed;
        if account.is_null() && answer["requiresOpenaiAuth"] == true && !is_managed {
            found.status = "error";
            found.auth = json!({ "status": "unauthenticated" });
            found.message = Some(self.signed_out());
            return Ok(found);
        }
        let mut models = None;
        let rest = async {
            tokio::join!(
                async { models = all_models(client).await.ok() },
                async {
                    let params = json!({ "cwds": [folder] });
                    if let Ok(answer) = client.request("skills/list", Some(params)).await {
                        found.skills = skills(&answer, folder);
                    }
                },
                async {
                    let answer = client.request("configRequirements/read", None).await;
                    found.modes = answer.ok().and_then(|answer| modes(&answer));
                },
            );
        };
        tokio::select! {
            () = rest => {}
            () = deadline => {}
        }
        match models {
            Some(models) => found.models = models,
            None => {
                found.status = "warning";
                let message = "Codex did not return its model catalog in time.";
                found.message = Some(message.to_owned());
            }
        }
        Ok(found)
    }

    fn signed_out(&self) -> String {
        let Some(home) = self.instance.home.effective() else {
            return "Codex CLI is not signed in. Sign in from Codex's provider settings, or run `codex login`.".to_owned();
        };
        let home = Value::from(home.display().to_string());
        format!(
            "Codex CLI is not signed in. Sign in from Codex's provider settings, or run `codex login` with CODEX_HOME set to {}.",
            talia_json::stringify(&home)
        )
    }
}

/// Upstream would have removed them.
fn own_locks(locks: &[PathBuf]) -> String {
    let locks = locks.iter().map(|path| format!("'{}'", path.display()));
    format!(
        "This Codex account does not share these locks with the other accounts: {}. Quit the Codex programs that use this account, then remove them. They are replaced by links.",
        locks.collect::<Vec<_>>().join(", ")
    )
}

/// `accountProbeStatus`.
fn auth(account: &Value) -> Value {
    let Some(kind) = account["type"].as_str() else {
        return json!({ "status": "unknown" });
    };
    let mut auth = json!({ "status": "authenticated", "type": kind });
    let label = match kind {
        "apiKey" => Some("OpenAI API Key"),
        "amazonBedrock" => Some("Amazon Bedrock"),
        "gcp" => Some("Google Cloud Vertex AI"),
        "chatgpt" => plan_label(account["planType"].as_str().unwrap_or_default()),
        _ => None,
    };
    if let Some(label) = label {
        auth["label"] = label.into();
    }
    if kind == "chatgpt"
        && let Some(email) = account["email"].as_str().filter(|email| !email.is_empty())
    {
        auth["email"] = email.into();
    }
    auth
}

/// `codexPlanLabel`.
fn plan_label(plan: &str) -> Option<&'static str> {
    Some(match plan {
        "free" => "ChatGPT Free Subscription",
        "go" => "ChatGPT Go Subscription",
        "plus" => "ChatGPT Plus Subscription",
        "pro" => "ChatGPT Pro 200 Subscription",
        "prolite" => "ChatGPT Pro 100 Subscription",
        "promax" => "ChatGPT Pro 500 Subscription",
        "self_serve_business_prolite" => "ChatGPT Business Premium Subscription",
        "team" | "self_serve_business_usage_based" | "business" => "ChatGPT Business Subscription",
        "ent26" | "enterprise_cbp_automation" | "enterprise_cbp_usage_based" | "enterprise" => {
            "ChatGPT Enterprise Subscription"
        }
        "edu" | "edu_plus" | "edu_pro" => "ChatGPT Edu Subscription",
        "unknown" => "ChatGPT Subscription",
        _ => return None,
    })
}

/// `requestAllCodexModels`.
async fn all_models(client: &Client) -> Result<Vec<Value>, Error> {
    let mut models = Vec::new();
    let mut params = json!({});
    loop {
        let page = client.request("model/list", Some(params)).await?;
        models.extend(page["data"].as_array().into_iter().flatten().map(model));
        match page["nextCursor"]
            .as_str()
            .filter(|cursor| !cursor.is_empty())
        {
            Some(cursor) => params = json!({ "cursor": cursor }),
            None => return Ok(with_preferred(models)),
        }
    }
}

/// `codexDefaultReasoningEffortOverride`.
pub(crate) fn default_effort(model: &str) -> Option<&'static str> {
    (family(model) == "gpt-6-astra").then_some("medium")
}

/// `codexModelFamily`.
fn family(slug: &str) -> &str {
    match slug.strip_prefix("openai.") {
        Some(rest) if rest.starts_with("gpt-") => rest,
        _ => slug,
    }
}

/// `applyPreferredCodexDefaultModel`.
fn with_preferred(mut models: Vec<Value>) -> Vec<Value> {
    let slug = |model: &Value| model["slug"].as_str().unwrap_or_default().to_owned();
    let preferred = PREFERRED.iter().find_map(|wanted| {
        let found = models.iter().find(|model| family(&slug(model)) == *wanted);
        found.map(slug)
    });
    if let Some(preferred) = preferred {
        for model in &mut models {
            let is_it = slug(model) == preferred;
            if let Some(model) = model.as_object_mut() {
                model.shift_remove("isDefault");
                if is_it {
                    model.insert("isDefault".into(), true.into());
                }
            }
        }
    }
    models
}

/// One of `parseCodexModelListResponse`.
fn model(native: &Value) -> Value {
    let mut out = json!({
        "slug": native["model"],
        "name": native["displayName"],
        "isCustom": false,
    });
    if native["isDefault"] == true {
        out["isDefault"] = true.into();
    }
    let mut modalities = native["inputModalities"].as_array().into_iter().flatten();
    if modalities.any(|modality| modality == "audio") {
        out["supportsAudioInput"] = true.into();
    }
    out["capabilities"] = json!({ "optionDescriptors": descriptors(native) });
    out
}

fn option(id: &str, label: &str, is_default: bool) -> Value {
    let mut out = json!({ "id": id, "label": label });
    if is_default {
        out["isDefault"] = true.into();
    }
    out
}

/// `mapCodexModelCapabilities`.
fn descriptors(native: &Value) -> Vec<Value> {
    let list = |key: &str| native[key].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();

    let slug = native["model"].as_str().unwrap_or_default();
    let default = default_effort(slug).or_else(|| native["defaultReasoningEffort"].as_str());
    let efforts: Vec<String> = list("supportedReasoningEfforts")
        .iter()
        .filter_map(|it| it["reasoningEffort"].as_str().map(str::to_owned))
        .collect();
    if !efforts.is_empty() {
        let options = efforts.iter().map(|effort| {
            let label = match effort.as_str() {
                "none" => "None",
                "minimal" => "Minimal",
                "low" => "Low",
                "medium" => "Medium",
                "high" => "High",
                "xhigh" => "Extra High",
                "max" => "Max",
                "ultra" => "Ultra",
                "persistent" => "Persistent",
                other => other,
            };
            option(effort, label, Some(effort.as_str()) == default)
        });
        let mut descriptor = json!({
            "id": "reasoningEffort",
            "label": "Reasoning",
            "type": "select",
            "options": options.collect::<Vec<_>>(),
        });
        if let Some(default) = default.filter(|it| efforts.iter().any(|effort| effort == it)) {
            descriptor["currentValue"] = default.into();
        }
        out.push(descriptor);
    }

    let mut tiers = list("serviceTiers");
    if tiers.is_empty() {
        let speeds = list("additionalSpeedTiers");
        let speeds = speeds.iter().filter_map(Value::as_str);
        tiers = speeds
            .map(|id| {
                let name = if id == "fast" { "Fast" } else { id };
                json!({ "id": id, "name": name, "description": "" })
            })
            .collect();
    }
    if !tiers.is_empty() {
        let known = native["defaultServiceTier"].as_str();
        let default = known
            .filter(|id| tiers.iter().any(|tier| tier["id"] == *id))
            .unwrap_or("default");
        let mut options = vec![option("default", "Standard", default == "default")];
        options.extend(tiers.iter().map(|tier| {
            let id = tier["id"].as_str().unwrap_or_default();
            let description = match id {
                "ultrafast" => "Even faster, more expensive",
                _ => tier["description"].as_str().unwrap_or_default(),
            };
            let mut out = json!({ "id": id, "label": tier["name"] });
            if !description.is_empty() {
                out["description"] = description.into();
            }
            if default == id {
                out["isDefault"] = true.into();
            }
            out
        }));
        out.push(json!({
            "id": "serviceTier",
            "label": "Service Tier",
            "type": "select",
            "options": options,
            "currentValue": default,
        }));
    }
    out
}

/// `providerModelsFromSettings` with the first model's options for a slug
/// that has none of its own.
fn with_custom(mut models: Vec<Value>, custom: &[Value]) -> Vec<Value> {
    let known = { models.iter().map(|it| &it["capabilities"]) }.find(|it| !it.is_null());
    let known = known.cloned().unwrap_or_default();
    for entry in custom {
        let text = |value: &Value| {
            let text = value.as_str().map(js::trim).unwrap_or_default();
            Some(text.to_owned()).filter(|text| !text.is_empty())
        };
        let Some(slug) = text(entry).or_else(|| text(&entry["slug"])) else {
            continue;
        };
        let name = text(&entry["name"]).unwrap_or_else(|| slug.clone());
        if let Some(model) = models.iter_mut().find(|it| it["slug"] == slug.as_str()) {
            if name != slug {
                model["name"] = name.into();
            }
            continue;
        }
        let own = &entry["capabilities"];
        models.push(json!({
            "slug": slug,
            "name": name,
            "isCustom": true,
            "capabilities": if own.is_null() { &known } else { own },
        }));
    }
    models
}

/// `parseCodexSkillsListResponse`.
fn skills(answer: &Value, cwd: &str) -> Vec<Value> {
    let entries = answer["data"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let own = entries.iter().find(|entry| entry["cwd"] == cwd);
    let entries = own.map_or(entries, std::slice::from_ref);
    let skills = entries
        .iter()
        .filter_map(|entry| entry["skills"].as_array());
    skills
        .flatten()
        .map(|skill| {
            let mut out = json!({
                "name": skill["name"],
                "path": skill["path"],
                "enabled": skill["enabled"],
            });
            let interface = &skill["interface"];
            let short = match &skill["shortDescription"] {
                Value::Null => &interface["shortDescription"],
                short => short,
            };
            for (key, value) in [
                ("description", &skill["description"]),
                ("scope", &skill["scope"]),
                ("displayName", &interface["displayName"]),
                ("shortDescription", short),
            ] {
                if value.as_str().is_some_and(|text| !text.is_empty()) {
                    out[key] = value.clone();
                }
            }
            out
        })
        .collect()
}

/// `codexSupportedRuntimeModes`.
fn modes(answer: &Value) -> Option<Vec<&'static str>> {
    let allowed = answer["requirements"]["allowedSandboxModes"].as_array()?;
    let modes: Vec<_> = [
        ("approval-required", "read-only"),
        ("auto-accept-edits", "workspace-write"),
        ("auto", "workspace-write"),
        ("full-access", "danger-full-access"),
    ]
    .into_iter()
    .filter(|(_, sandbox)| allowed.iter().any(|it| it == sandbox))
    .map(|(mode, _)| mode)
    .collect();
    Some(modes).filter(|modes| !modes.is_empty())
}
