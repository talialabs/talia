//! What the provider list says about an account whose login the server keeps:
//! `check` of `CodexManagedProvider.ts` and `CodexChatGptModels.ts`.

use serde::Deserialize;
use serde_json::{Value, json};

use talia_claude_cli::executable::compare_versions;

use super::{Status, descriptors, iso};
use crate::managed::{Account, Managed, Program};

#[derive(Deserialize)]
struct Catalog {
    models: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    slug: String,
    display_name: String,
    visibility: String,
    default_reasoning_level: Option<String>,
    supported_reasoning_levels: Option<Vec<Level>>,
}

#[derive(Deserialize)]
struct Level {
    effort: String,
}

impl Listed {
    /// `chatGptModels`: the models of the account, with what Codex says of those
    /// that it knows.
    fn model(&self, native: &[Value]) -> Value {
        let native = native.iter().find(|native| native["slug"] == self.slug);
        // An older Codex does not know the newest models.
        let own = |default: &String, levels: &Vec<Level>| {
            let effort = |level: &Level| json!({ "reasoningEffort": level.effort });
            let descriptors = descriptors(&json!({
                "model": self.slug,
                "defaultReasoningEffort": default,
                "supportedReasoningEfforts": levels.iter().map(effort).collect::<Vec<_>>(),
            }));
            json!({ "optionDescriptors": descriptors })
        };
        let default = self.default_reasoning_level.as_ref();
        let known = default.zip(self.supported_reasoning_levels.as_ref());
        let own = known.map(|(default, levels)| own(default, levels));
        let mut model = native.cloned().unwrap_or_else(|| json!({}));
        if model["capabilities"].is_null() {
            model["capabilities"] = own.unwrap_or_default();
        }
        // OpenAI refuses one with a shared subscription.
        let options = model.pointer_mut("/capabilities/optionDescriptors");
        if let Some(options) = options.and_then(Value::as_array_mut) {
            options.retain(|option| option["id"] != "serviceTier");
        }
        model["supportsAudioInput"] = false.into();
        model["slug"] = json!(self.slug);
        model["name"] = json!(self.display_name);
        model["isCustom"] = false.into();
        model
    }
}

fn models(catalog: Value, native: &[Value]) -> Option<Vec<Value>> {
    let catalog = Catalog::deserialize(catalog).ok()?;
    let is_filled = |model: &Listed| {
        let levels = model.supported_reasoning_levels.iter().flatten();
        let mut names = levels.map(|level| &level.effort);
        let default = model.default_reasoning_level.as_ref();
        let own = [Some(&model.slug), Some(&model.display_name), default];
        names.all(|name| !name.is_empty()) && own.iter().flatten().all(|name| !name.is_empty())
    };
    let shown = catalog
        .models
        .iter()
        .filter(|model| model.visibility == "list");
    let shown = shown.map(|model| model.model(native)).collect();
    catalog.models.iter().all(is_filled).then_some(shown)
}

/// What the page says of who is signed in.
fn signed_in(account: &Account) -> Value {
    let mut auth = json!({
        "subscriptionSharing": true,
        "profileId": account.client_id,
        "status": "authenticated",
        "type": "chatgpt",
        "label": "ChatGPT",
    });
    if let Some(email) = &account.email {
        auth["email"] = json!(email);
    }
    auth
}

/// The same of who has not allowed Codex to use the subscription.
fn not_shared(account: Option<&Account>) -> Value {
    let mut auth = json!({ "status": "unauthenticated", "label": "ChatGPT" });
    if let Some(email) = account.and_then(|account| account.email.as_ref()) {
        auth["email"] = json!(email);
    }
    auth
}

/// What the list says of an update of the Codex the server installed
/// (`withVersionAdvisory`). Upstream says that it `canUpdate`; here
/// `server.updateProvider` does not install it yet, so the page is not to offer
/// that.
fn advisory(program: &Program, latest: &str, now: i64) -> Value {
    let behind = compare_versions(&program.version, latest).is_lt();
    json!({
        "status": if behind { "behind_latest" } else { "current" },
        "currentVersion": program.version,
        "latestVersion": latest,
        "updateCommand": null,
        "canUpdate": false,
        "canInstallVersion": false,
        "checkedAt": iso(now),
        "message": behind.then(|| {
            format!("Version {latest} is out. Use Update Codex in this provider's settings.")
        }),
    })
}

impl Status {
    /// The snapshot, and what it says of an update where the server has one to
    /// say.
    pub(super) async fn check_managed(
        &self,
        managed: &Managed,
        now: i64,
    ) -> (Value, Option<Value>) {
        let Some(program) = managed.programs.acquire().await else {
            let text = "Set up Codex to get started.";
            let auth = json!({ "status": "unauthenticated" });
            return (self.without(None, text, auth), None);
        };
        let snapshot = self.check_program(managed, &program, now).await;
        let offered = managed.programs.offered(&program);
        (
            snapshot,
            offered.map(|latest| advisory(&program, &latest, now)),
        )
    }

    async fn check_program(&self, managed: &Managed, program: &Program, now: i64) -> Value {
        let is_out = |text: &str, auth: Value| self.without(Some(program), text, auth);
        let Some(account) = managed.logins.account(&self.id).await else {
            let text = "Sign in with ChatGPT to use Codex.";
            return is_out(text, json!({ "status": "unauthenticated" }));
        };
        if !account.shares {
            let text = "Signed in with ChatGPT, but token sharing is disabled. Sign in again and enable token sharing, or use another provider.";
            return is_out(text, not_shared(Some(&account)));
        }
        let mut snapshot = match self.ask_managed(managed, &account, &iso(now)).await {
            Some(mut snapshot) => {
                if snapshot["version"].is_null() {
                    snapshot["version"] = json!(program.version);
                }
                snapshot["auth"] = signed_in(&account);
                snapshot
            }
            None => {
                let text =
                    "Could not check Codex right now. Retry, or reconnect in provider settings.";
                // It can have changed meanwhile.
                match managed.logins.account(&self.id).await {
                    Some(account) if account.shares => {
                        let mut auth = signed_in(&account);
                        if let Some(auth) = auth.as_object_mut() {
                            auth.shift_remove("type");
                        }
                        is_out(text, auth)
                    }
                    other => return is_out(text, not_shared(other.as_ref())),
                }
            }
        };
        snapshot["usageLimits"] = json!({
            "checkedAt": iso(now),
            "windows": [],
            "unavailable": {
                "reason": "unsupported",
                "message": "T3 Code cannot show limits for ChatGPT connections. View your usage in ChatGPT, or use a Codex CLI subscription login to see limits here.",
            },
            "externalUsage": {
                "label": "ChatGPT usage",
                "url": "https://chatgpt.com/#settings/Usage",
            },
        });
        snapshot
    }

    fn without(&self, program: Option<&Program>, text: &str, auth: Value) -> Value {
        let mut snapshot = self.snapshot(super::Found::without_account(
            program.is_some(),
            "warning",
            text.to_owned(),
        ));
        snapshot["version"] = json!(program.map(|program| &program.version));
        snapshot["auth"] = auth;
        snapshot
    }

    /// `None` if the login or the list of models could not be had, or are no
    /// longer those of `account`.
    async fn ask_managed(
        &self,
        managed: &Managed,
        account: &Account,
        checked_at: &str,
    ) -> Option<Value> {
        let ready = self.host.ready(&self.id, &self.instance).await;
        let ready = ready
            .inspect_err(|error| tracing::info!(%error, "Codex could not be checked"))
            .ok()?;
        if account.key != ready.key {
            return None;
        }
        let found = self.probe_with(&ready.instance, checked_at).await;
        // `None` too if somebody else has signed in meanwhile.
        let catalog = managed.logins.catalog(&self.id, &ready.key).await?;
        let mut snapshot = self.snapshot(found);
        let native = snapshot["models"].as_array().cloned().unwrap_or_default();
        snapshot["models"] = models(catalog, &native)?.into();
        Some(snapshot)
    }
}
