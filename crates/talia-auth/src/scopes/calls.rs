//! Whether a session may make a call. Most methods need one scope; for some it
//! depends on what is asked. Upstream: `requiredScopesForRpcCall` in
//! `auth/RpcAuthorization.ts` and `clientRpcRequiredScopes`.
//!
//! The payload has not been decoded yet, so a rule that cannot tell what is
//! asked refuses, and one in doubt asks for more.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use talia_app::{ClientSession, RpcError};
use talia_contracts::{
    AuthEnvironmentScope as Scope, ClientServerSettingsPatch, ProviderInstanceMutation,
};
use talia_kernel::encode_update_secrets;
use talia_prims::js;

use super::{Required, table};

#[derive(Serialize)]
struct Refused {
    #[serde(rename = "_tag")]
    tag: &'static str,
    message: String,
    #[serde(flatten)]
    required: Required,
}

fn missing(scope: Scope) -> RpcError {
    let scope_name = scope.as_str();
    let message = format!("The authenticated token is missing required scope: {scope_name}.");
    refused(message, scope)
}

fn refused(message: String, scope: Scope) -> RpcError {
    let refused = Refused {
        tag: "EnvironmentAuthorizationError",
        message,
        required: scope.into(),
    };
    serde_json::to_value(&refused)
        .map_or_else(|error| RpcError::Die(error.to_string()), RpcError::Fail)
}

/// Whether the call can give somebody access to this server, or takes a guard away from that. All
/// of these need `access:write`, which to end a link needs too, but for the webhooks.
pub(crate) fn lets_in(method: &str, payload: &Value) -> bool {
    if opens_a_webhook(method, payload) {
        return true;
    }
    let needs = table::scope_of(method).and_then(|scope| required(method, scope, payload));
    method != "peerLinks.unlink" && needs.is_some_and(|needs| needs.contains(&Scope::AccessWrite))
}

/// Whether it can leave behind a webhook that works: an address that starts an agent for whoever
/// knows it, over the tunnel too, for as long as the task is there. What a task that is turned on
/// goes by is not said in the call, so none can be.
fn opens_a_webhook(method: &str, payload: &Value) -> bool {
    match method {
        "scheduledTasks.rotateWebhookToken" => true,
        "scheduledTasks.upsert" => {
            let kind = payload.pointer("/schedule/type").and_then(Value::as_str);
            !matches!(kind, Some("interval" | "fixed_time" | "once"))
        }
        "scheduledTasks.setEnabled" => payload.get("enabled") != Some(&Value::Bool(false)),
        _ => false,
    }
}

/// The refusal of such a call for a session that goes on without the account service (`outage.rs`).
/// It has the shape of a missing scope, the one refusal that every method's client can read.
pub(crate) fn without_service() -> RpcError {
    let message = "Talia Connect cannot be reached, and this device is let in without it for now. \
                   Until Talia Connect can be reached again it cannot give access, change a \
                   webhook or turn a scheduled task on.";
    refused(message.to_owned(), Scope::AccessWrite)
}

/// The refusal of such a call that came over the port at home, where nothing encrypts the answer: a
/// code, a link or the address of a webhook would be good for whoever reads it there.
pub(crate) fn unencrypted() -> RpcError {
    let message = "This device reaches the machine over the local network, where nothing encrypts \
                   what is sent. Access cannot be given, a webhook changed or a scheduled task \
                   turned on that way. Do it on the machine itself, or move Talia Connect to the \
                   top of the machine's routes and try again.";
    refused(message.to_owned(), Scope::AccessWrite)
}

pub(crate) fn authorize(
    session: &ClientSession,
    method: &str,
    payload: &Value,
) -> Result<(), RpcError> {
    let Some(scope) = table::scope_of(method) else {
        return Err(RpcError::Die(format!("No scope is known for {method}")));
    };
    let Some(required) = required(method, scope, payload) else {
        return Err(RpcError::Die(format!("Invalid payload for {method}")));
    };
    match required
        .into_iter()
        .find(|scope| !session.has_scope(scope.as_str()))
    {
        Some(scope) => Err(missing(scope)),
        None => Ok(()),
    }
}

/// `None` when the payload is not one the method takes, as far as the rule for
/// it looks.
fn required(method: &str, scope: Scope, payload: &Value) -> Option<Vec<Scope>> {
    let and = |other: bool, more: Scope| {
        let mut scopes = vec![scope];
        scopes.extend(other.then_some(more));
        Some(scopes)
    };
    let text = |key: &str| payload.get(key).and_then(Value::as_str);
    let has = |key: &str| payload.get(key).is_some();
    match method {
        // It can restart what it reads from.
        "server.retryResourceTelemetry" => {
            Some(vec![Scope::EnvironmentMaintain, Scope::DiagnosticsRead])
        }
        // The second of them puts the keys of another server into the accounts.
        "server.checkSecretSource" | "appImport.allowKeys" => {
            Some(vec![Scope::SettingsWrite, Scope::ProvidersManage])
        }
        "guestShare.create" => Some(vec![Scope::AccessWrite, Scope::OrchestrationRead]),
        "server.updateSettings" => settings_update(payload),
        "assets.createUrl" => asset(payload.get("resource")?).map(|scope| vec![scope]),
        // Looking at versions changes nothing; installing and trying a host
        // again do (`requiredScopeForDeviceList`, `ws.ts`).
        "device.list" => {
            let inspects =
                payload.get("inspectOnly") == Some(&Value::Bool(true)) && !has("updateTool");
            let retries = text("retryHostId").is_some_and(|host| !host.is_empty());
            and(
                !inspects && (retries || has("updateTool")),
                Scope::OrchestrationOperate,
            )
        }
        // These send a credential to an address the caller names.
        "device.simlockIdentity" | "device.easAccount" | "server.listTextGeneratorModels" => {
            if names_a_secret(payload) {
                Some(vec![Scope::SettingsWrite, Scope::ProvidersManage])
            } else {
                Some(vec![scope])
            }
        }
        // The server reads the secret a reference names, wherever it is kept.
        "secrets.answerRequest" => {
            let kind = payload.get("answer")?.get("type")?.as_str()?;
            and(kind == "reference", Scope::ProvidersManage)
        }
        "secrets.storePasted" => {
            if !has("value") && !has("reference") {
                return None;
            }
            and(has("reference"), Scope::ProvidersManage)
        }
        // The host runs a project's scripts.
        "projects.mutate" => match text("type")? {
            "project.delete" => Some(vec![scope]),
            "project.create" | "project.update" => and(has("scripts"), Scope::SettingsWrite),
            _ => None,
        },
        "git.preparePullRequestThread" => match text("mode")? {
            "local" => Some(vec![scope]),
            "worktree" => and(has("threadId"), Scope::OrchestrationOperate),
            _ => None,
        },
        "git.runStackedAction" => {
            let opens = ["create_pr", "commit_push_pr"].contains(&text("action")?);
            and(opens && has("threadId"), Scope::OrchestrationRead)
        }
        // Whoever hands out access must hold it.
        "peerLinks.pairLink" => {
            let mut scopes = vec![scope, Scope::OrchestrationRead];
            match text("access")? {
                "read-only" => {}
                "approval-required" | "auto-accept-edits" | "auto" => {
                    scopes.push(Scope::OrchestrationOperate);
                }
                "full-access" => scopes.extend([
                    Scope::OrchestrationOperate,
                    Scope::SettingsWrite,
                    Scope::SourceControlWrite,
                ]),
                _ => return None,
            }
            Some(scopes)
        }
        "orchestration.launchThread" => {
            let message = payload.get("initialMessage");
            and(message.is_some_and(signs_out), Scope::ProvidersManage)
        }
        "orchestration.dispatchCommand" => {
            let signs_out = match text("type")? {
                "message.dispatch" => signs_out(payload),
                // Without `attachments` the queued ones stay. Whoever handles
                // the command knows them and decides.
                "queued-run.edit" => has("attachments") && signs_out(payload),
                "delegated_task.request" => text("task").is_some_and(is_logout),
                _ => false,
            };
            and(signs_out, Scope::ProvidersManage)
        }
        _ => Some(vec![scope]),
    }
}

/// A prompt that signs the provider out, for every thread that uses it.
fn signs_out(message: &Value) -> bool {
    let is_empty = |attachments: &Value| attachments.as_array().is_none_or(Vec::is_empty);
    message.get("attachments").is_none_or(is_empty)
        && message
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(is_logout)
}

fn is_logout(text: &str) -> bool {
    js::trim(text).to_lowercase() == "/logout"
}

fn asset(resource: &Value) -> Option<Scope> {
    let tag = |value: &Value| Some(value.get("_tag")?.as_str()?.to_owned());
    match tag(resource)?.as_str() {
        "workspace-file" | "media-file" | "draft-workspace-file" => Some(Scope::FilesystemRead),
        "native-app-icon" => match tag(resource.get("app")?)?.as_str() {
            "app-path" => Some(Scope::FilesystemRead),
            "app-id" | "display-name" => Some(Scope::OrchestrationRead),
            _ => None,
        },
        "attachment"
        | "tool-output-image"
        | "project-favicon"
        | "environment-theme-background"
        | "github-media" => Some(Scope::OrchestrationRead),
        _ => None,
    }
}

/// Whether a secret reference is anywhere in `value`.
fn names_a_secret(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            let is_text = |key: &str| object.get(key).is_some_and(Value::is_string);
            (is_text("provider") && is_text("reference")) || object.values().any(names_a_secret)
        }
        Value::Array(items) => items.iter().any(names_a_secret),
        _ => false,
    }
}

/// Settings are of three kinds. Decoded first, because a key that no setting
/// has does not count.
fn settings_update(payload: &Value) -> Option<Vec<Scope>> {
    // The contract's types read the wire's form, not the decoded one.
    let mut payload = payload.clone();
    encode_update_secrets(&mut payload);
    let patch = ClientServerSettingsPatch::deserialize(payload.get("patch")?).ok()?;
    let Value::Object(patch) = serde_json::to_value(patch).ok()? else {
        return None;
    };
    let scopes = settings_patch(&patch);
    let Some(mutation) = payload.get("providerInstanceMutation") else {
        return Some(scopes);
    };
    ProviderInstanceMutation::deserialize(mutation).ok()?;
    if patch.is_empty() {
        return Some(vec![Scope::ProvidersManage]);
    }
    let mut scopes = scopes;
    if !scopes.contains(&Scope::ProvidersManage) {
        scopes.push(Scope::ProvidersManage);
    }
    Some(scopes)
}

fn settings_patch(patch: &Map<String, Value>) -> Vec<Scope> {
    let entries = |key: &str| {
        let map = patch.get(key).and_then(Value::as_object);
        map.into_iter().flat_map(Map::values)
    };
    let mut settings = false;
    let mut access = false;
    // A reference can name any secret the store holds.
    let mut providers = names_a_secret(&Value::Object(patch.clone()));
    for key in patch.keys() {
        match key.as_str() {
            "requireConnectDeviceApproval" | "enablePreviewTunnel" => access = true,
            "providers"
            | "providerInstances"
            | "usageLimitSources"
            | "textGenerators"
            | "secretProviders"
            | "autoUpdateProviders"
            | "mcpServers" => providers = true,
            "removeProjectMcpServer" => {
                providers = true;
                settings = true;
            }
            _ => settings = true,
        }
    }
    // Removing a secret provider also clears the settings that read from it.
    settings |= entries("secretProviders").any(Value::is_null);
    let overrides = || entries("projectSettingsOverrides");
    // A project's own MCP server is a command. Switching one off is a setting.
    providers |= overrides()
        .filter_map(|project| project.get("mcpServers")?.as_object())
        .flat_map(Map::values)
        .any(|server| server.get("transport").is_some());
    // The host runs saved scripts, some without anyone asking.
    let scripts = patch.contains_key("defaultProjectScripts")
        || entries("projectScriptOverrides").any(|scripts| !scripts.is_null())
        || overrides().any(|project| project.get("defaultProjectScripts").is_some());

    let mut scopes = Vec::new();
    if settings || !(providers || access) {
        scopes.push(Scope::SettingsWrite);
    }
    if providers {
        scopes.push(Scope::ProvidersManage);
    }
    if access {
        scopes.push(Scope::AccessWrite);
    }
    if scripts {
        scopes.push(Scope::OrchestrationOperate);
    }
    scopes
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Recorded {
        methods: BTreeMap<String, Scope>,
        without_payload: BTreeMap<String, Option<Vec<Scope>>>,
        standard: Vec<Scope>,
        administrative: Vec<Scope>,
        errors: BTreeMap<String, Value>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        method: String,
        payload: Value,
        scopes: Option<Vec<Scope>>,
    }

    fn recorded() -> Recorded {
        serde_json::from_str(include_str!("../../tests/upstream/expected/scopes.json")).unwrap()
    }

    fn needed(method: &str, payload: &Value) -> Option<Vec<Scope>> {
        required(method, table::scope_of(method).unwrap(), payload)
    }

    fn holding<'a>(scopes: impl IntoIterator<Item = &'a Scope>) -> ClientSession {
        ClientSession {
            scopes: scopes
                .into_iter()
                .map(|scope| scope.as_str().to_owned())
                .collect(),
            ..ClientSession::default()
        }
    }

    #[test]
    fn every_method_has_upstreams_scope() {
        let recorded = recorded();
        for method in talia_contracts::METHODS {
            assert!(
                recorded.methods.contains_key(method.method),
                "{}",
                method.method
            );
        }
        assert_eq!(recorded.methods.len(), table::METHODS.len());
        assert!(table::METHODS.is_sorted_by_key(|(method, _)| method));
        for (method, scope) in &recorded.methods {
            assert_eq!(table::scope_of(method), Some(*scope), "{method}");
        }
    }

    #[test]
    fn payloads_change_the_scopes_as_upstream() {
        for case in recorded().cases {
            let got = needed(&case.method, &case.payload);
            assert_eq!(got, case.scopes, "{} {}", case.method, case.payload);
        }
    }

    #[test]
    fn a_device_list_that_installs_or_retries_needs_operate() {
        let read = Some(vec![Scope::OrchestrationRead]);
        let both = Some(vec![Scope::OrchestrationRead, Scope::OrchestrationOperate]);
        for (payload, needs) in [
            (json!({}), &read),
            (
                json!({ "inspectOnly": true, "retryHostId": "local" }),
                &read,
            ),
            (json!({ "retryHostId": "local" }), &both),
            (json!({ "updateTool": "hub" }), &both),
            (json!({ "inspectOnly": true, "updateTool": "agent" }), &both),
        ] {
            assert_eq!(needed("device.list", &payload), *needs, "{payload}");
        }
    }

    #[test]
    fn a_call_that_says_nothing_needs_what_upstream_needs() {
        for (method, scopes) in recorded().without_payload {
            // Upstream looks at these only when there is a payload.
            if [
                "git.preparePullRequestThread",
                "git.runStackedAction",
                "peerLinks.pairLink",
            ]
            .contains(&method.as_str())
            {
                assert_eq!(needed(&method, &Value::Null), None);
                continue;
            }
            if let Some(scopes) = scopes {
                assert_eq!(needed(&method, &Value::Null), Some(scopes), "{method}");
            }
        }
    }

    #[test]
    fn codes_give_upstreams_scopes() {
        assert_eq!(super::super::standard(), recorded().standard);
        assert_eq!(super::super::administrative(), recorded().administrative);
    }

    #[test]
    fn a_missing_scope_is_reported_as_upstream_does() {
        for (scope, error) in recorded().errors {
            let scope: Scope = serde_json::from_value(scope.into()).unwrap();
            let RpcError::Fail(got) = missing(scope) else {
                panic!("not an error of the method");
            };
            assert_eq!(got.to_string(), error.to_string());
        }
    }

    /// talia's own: the keys of another server come into the settings by it, and
    /// to the accounts.
    #[test]
    fn keys_of_another_server_need_both_scopes() {
        let (method, payload) = (
            "appImport.allowKeys",
            json!({"threadId": "one", "allow": true}),
        );
        let both = [Scope::SettingsWrite, Scope::ProvidersManage];
        assert_eq!(authorize(&holding(&both), method, &payload), Ok(()));
        for lost in both {
            let everything = recorded().administrative;
            let rest = everything.iter().filter(|scope| **scope != lost);
            assert_eq!(
                authorize(&holding(rest), method, &payload),
                Err(missing(lost))
            );
        }
    }

    /// For every call upstream has a rule for: all scopes but one are refused,
    /// for each of the scopes it needs.
    #[test]
    fn one_missing_scope_is_enough_to_refuse() {
        let recorded = recorded();
        let everything = &recorded.administrative;
        for case in &recorded.cases {
            let (method, payload) = (case.method.as_str(), &case.payload);
            let answer = |session: &ClientSession| authorize(session, method, payload);
            let Some(scopes) = &case.scopes else {
                assert!(matches!(
                    answer(&holding(everything)),
                    Err(RpcError::Die(_))
                ));
                continue;
            };
            assert_eq!(answer(&holding(scopes)), Ok(()));
            for lost in scopes {
                let rest = everything.iter().filter(|scope| *scope != lost);
                assert_eq!(
                    answer(&holding(rest)),
                    Err(missing(*lost)),
                    "{method} {payload}"
                );
            }
        }
        for (method, scope) in &recorded.methods {
            let payload = json!({});
            let rest = everything.iter().filter(|one| *one != scope);
            assert!(
                authorize(&holding(rest), method, &payload).is_err(),
                "{method}"
            );
            assert!(
                authorize(&holding([]), method, &payload).is_err(),
                "{method}"
            );
        }
    }

    /// The server authorizes the decoded payload, where a variable that names a
    /// secret holds the reference as its value.
    #[test]
    fn a_variable_that_names_a_secret_takes_managing_providers() {
        let reference = json!({ "provider": "vault", "reference": "op://a/b/c" });
        let variable = json!({ "name": "K", "value": reference, "sensitive": true });
        let instance = json!({ "driver": "claudeAgent", "environment": [variable] });
        let mutation = json!({
            "patch": {},
            "providerInstanceMutation": {
                "operation": "upsert",
                "instanceId": "claudeAgent",
                "instance": instance,
            },
        });
        let patch = json!({ "patch": { "providerInstances": { "claudeAgent": instance } } });
        for payload in [mutation, patch] {
            let answer =
                |scope: Scope| authorize(&holding([&scope]), "server.updateSettings", &payload);
            assert_eq!(answer(Scope::ProvidersManage), Ok(()), "{payload}");
            let refused = Err(missing(Scope::ProvidersManage));
            assert_eq!(answer(Scope::SettingsWrite), refused, "{payload}");
        }
    }

    /// The sign-in terminal shows a login command and takes a password.
    #[test]
    fn seeing_and_typing_into_a_sign_in_terminal_takes_managing_providers() {
        let typed = json!({
            "instanceId": "agent", "flowId": "f", "interactionId": "terminal",
            "response": { "type": "terminal", "data": "secret\r" },
        });
        let all = super::super::administrative();
        let others = holding(all.iter().filter(|one| **one != Scope::ProvidersManage));
        for (method, payload) in [
            ("provider.auth.subscribe", json!({ "instanceId": "agent" })),
            ("provider.auth.respond", typed),
        ] {
            let refused = Err(missing(Scope::ProvidersManage));
            assert_eq!(authorize(&others, method, &payload), refused, "{method}");
            let manages = holding([&Scope::ProvidersManage]);
            assert_eq!(authorize(&manages, method, &payload), Ok(()), "{method}");
        }
    }

    #[test]
    fn a_method_nobody_knows_is_refused() {
        let all = holding(&super::super::administrative());
        for method in ["", "server.", "server.updateSettings ", "SERVER.GETCONFIG"] {
            assert!(authorize(&all, method, &json!({})).is_err(), "{method}");
        }
    }
}
