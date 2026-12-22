//! The tools an agent has for the preview (`mcp/toolkits/preview` and
//! `previewControls`). Their names, descriptions and schemas are in
//! `talia-mcp`'s catalogue.

mod act;
pub mod broker;
mod recording;
mod snapshot;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Registry;
use talia_mcp::{Tool, ToolCall, ToolError, ToolOutput, add_acting_tool, add_tool};
use talia_prims::js;
use talia_provider::McpCapability;

use self::broker::{Ask, Failure, Operation, Scope};
use crate::feature::{Services, Shared};
use crate::model::Runtime;

const UNAVAILABLE: &str = "PreviewAutomationUnavailableError";
const UNAVAILABLE_MESSAGE: &str = "MCP credential does not grant the preview capability: browser preview tools are off for this thread. Do not retry them. To check a page, use a headless browser from the shell, such as Playwright, or curl. The user can turn on \"Agent browser access\" in Settings; it applies when the agent session next starts.";
const MAX_AREA: u64 = 3840 * 2160;
const DEFAULT_PAGE: usize = 20;
const MAX_PAGE: usize = 50;
const MAX_ICON_URL: usize = 4096;

#[derive(Clone, Copy)]
enum Which {
    Status,
    Open,
    Navigate,
    Resize,
    SetAppearance,
    Dialog,
    Evaluate,
    Snapshot,
    WaitFor,
    Act,
    RecordingStart,
    RecordingStop,
    List,
    Close,
}

struct PreviewTool {
    services: Shared,
    which: Which,
}

pub(crate) fn register(app: &mut Registry, services: &Shared) {
    let tool = |which| PreviewTool {
        services: services.clone(),
        which,
    };
    for (name, which) in [
        ("preview_status", Which::Status),
        ("preview_snapshot", Which::Snapshot),
        ("preview_wait_for", Which::WaitFor),
        ("t3_preview_list", Which::List),
    ] {
        add_tool(app, name, tool(which));
    }
    for (name, which) in [
        ("preview_open", Which::Open),
        ("preview_navigate", Which::Navigate),
        ("preview_resize", Which::Resize),
        ("preview_set_appearance", Which::SetAppearance),
        ("preview_dialog", Which::Dialog),
        ("preview_evaluate", Which::Evaluate),
        ("preview_act", Which::Act),
        ("preview_recording_start", Which::RecordingStart),
        ("preview_recording_stop", Which::RecordingStop),
        ("t3_preview_close", Which::Close),
    ] {
        add_acting_tool(app, name, tool(which));
    }
}

fn told(failure: Failure) -> ToolError {
    ToolError::Failure {
        tag: failure.tag,
        text: failure.message,
    }
}

/// A failed snapshot, as upstream shapes it (`previewSnapshotFailure`): some
/// clients show only the text and others only what is structured.
fn snapshot_failed(error: ToolError) -> ToolError {
    let ToolError::Failure { tag, text } = error else {
        return error;
    };
    // Some failures are written whole; their message is what is told.
    let written: Value = serde_json::from_str(&text).unwrap_or_default();
    let message = written["message"].as_str().map_or(text, str::to_owned);
    let text = format!("Preview snapshot failed: {message}");
    ToolError::Result(ToolOutput {
        content: vec![json!({ "type": "text", "text": text })],
        structured: Some(json!({ "error": {
            "_tag": tag,
            "operation": "snapshot",
            "failureCount": 1,
            "message": message,
        }})),
    })
}

fn refuse(problem: &str) -> ToolError {
    ToolError::InvalidArguments(problem.to_owned())
}

/// The named argument, with the ends trimmed as upstream's decoder trims it.
fn trim(arguments: &mut Map<String, Value>, name: &str) {
    if let Some(Value::String(text)) = arguments.get_mut(name) {
        *text = js::trim(text).to_owned();
    }
}

fn timeout_of(arguments: &Map<String, Value>) -> Option<u64> {
    arguments.get("timeoutMs").and_then(Value::as_u64)
}

/// The rules of `preview_resize` that its schema does not say.
fn check_resize(arguments: &Map<String, Value>) -> Result<(), ToolError> {
    let has = |name: &str| arguments.contains_key(name);
    let (preset, width, height) = (has("preset"), has("width"), has("height"));
    if width != height {
        return Err(refuse("Custom dimensions require both width and height."));
    }
    match arguments.get("mode").and_then(Value::as_str) {
        Some("fill") => {
            if preset || width || has("orientation") {
                return Err(refuse(
                    "Fill mode does not accept a preset, dimensions, or orientation.",
                ));
            }
        }
        Some("freeform") => {
            if !width || preset || has("orientation") {
                return Err(refuse(
                    "Freeform mode requires width and height and does not accept a preset or orientation.",
                ));
            }
        }
        _ => {
            if !preset || width {
                return Err(refuse(
                    "Preset mode requires a preset and does not accept custom dimensions.",
                ));
            }
        }
    }
    let side = |name: &str| arguments.get(name).and_then(Value::as_u64);
    if let (Some(width), Some(height)) = (side("width"), side("height"))
        && width.saturating_mul(height) > MAX_AREA
    {
        return Err(refuse(
            "Custom viewport area must not exceed 8294400 pixels.",
        ));
    }
    Ok(())
}

fn check_navigate(arguments: &Map<String, Value>) -> Result<(), ToolError> {
    if arguments.contains_key("url") == arguments.contains_key("target") {
        return Err(refuse("Provide exactly one of url or target."));
    }
    Ok(())
}

fn check_open(arguments: &Map<String, Value>, tab_id: Option<&str>) -> Result<(), ToolError> {
    if tab_id.is_some() && arguments.get("reuseExistingTab") == Some(&Value::Bool(false)) {
        return Err(refuse(
            "tabId cannot be combined with reuseExistingTab=false.",
        ));
    }
    Ok(())
}

/// One call of a tool by one agent.
struct Calling<'a> {
    services: &'a Services,
    scope: Scope,
}

impl Calling<'_> {
    async fn invoke(
        &self,
        operation: Operation,
        input: Map<String, Value>,
        tab_id: Option<String>,
        timeout_ms: Option<u64>,
    ) -> Result<(Value, Option<String>), Failure> {
        let ask = Ask {
            timeout_ms,
            ..Ask::new(operation, input.into(), tab_id)
        };
        let outcome = self.services.broker.invoke(&self.scope, ask).await;
        Ok((outcome.result?, outcome.tab_id))
    }

    /// The page a call ended on, whose icon the app draws beside it.
    async fn icon(
        &self,
        operation: Operation,
        result: &Value,
        target: Option<String>,
    ) -> Option<Value> {
        let named = result
            .get("tabId")
            .and_then(Value::as_str)
            .filter(|_| operation != Operation::Evaluate);
        let ask = Ask {
            timeout_ms: Some(500),
            keeps_tab: false,
            ..Ask::new(
                Operation::Status,
                json!({}),
                named.map(str::to_owned).or(target),
            )
        };
        let page = self.services.broker.invoke(&self.scope, ask).await;
        let page = page.result.ok()?;
        let url = page.get("url")?.as_str()?;
        let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        let web = lower.starts_with("http://") || lower.starts_with("https://");
        (web && js::utf16_len(url) <= MAX_ICON_URL)
            .then(|| json!({ "_tag": "website", "pageUrl": url }))
    }

    async fn snapshot(
        &self,
        mut input: Map<String, Value>,
        tab_id: Option<String>,
    ) -> Result<ToolOutput, ToolError> {
        let flag = |value: Option<Value>| value == Some(Value::Bool(true));
        let include_image = flag(input.shift_remove("includeImage"));
        let keep = flag(input.shift_remove("save"));
        // The saved file is for people, so it keeps the size the agent's
        // picture is capped below.
        if keep {
            input.insert("fullScreenshot".to_owned(), true.into());
        } else if !include_image {
            input.insert("pixelsRequired".to_owned(), false.into());
        }
        let (page, _) = self
            .invoke(Operation::Snapshot, input, tab_id, None)
            .await
            .map_err(told)?;
        let saving = snapshot::Saving {
            state_dir: &self.services.state_dir,
            now: u64::try_from(self.services.clock.now_millis()).unwrap_or_default(),
            id: self.services.uuids.v4(),
        };
        snapshot::answer(page, include_image, keep, saving).await
    }

    /// A call whose answer is an object, with the page's icon beside.
    async fn act(
        &self,
        operation: Operation,
        input: Map<String, Value>,
        tab_id: Option<String>,
    ) -> Result<Value, ToolError> {
        let timeout_ms = timeout_of(&input);
        let (mut result, target) = self
            .invoke(operation, input, tab_id, timeout_ms)
            .await
            .map_err(told)?;
        if let Some(icon) = self.icon(operation, &result, target).await {
            result["toolIcon"] = icon;
        }
        Ok(result)
    }

    async fn recording_stop(
        &self,
        mut input: Map<String, Value>,
        tab_id: Option<String>,
    ) -> Result<Value, ToolError> {
        input.insert("transferToEnvironment".to_owned(), true.into());
        let (saved, target) = self
            .invoke(
                Operation::RecordingStop,
                input,
                tab_id,
                Some(recording::STOP_TIMEOUT_MS),
            )
            .await
            .map_err(told)?;
        let directory = self.services.state_dir.join("attachments");
        let mut claimed =
            recording::claim(&directory, &self.scope.thread_id, saved.clone()).await?;
        if let Some(icon) = self.icon(Operation::RecordingStop, &saved, target).await {
            claimed["toolIcon"] = icon;
        }
        Ok(claimed)
    }

    async fn open(
        &self,
        mut input: Map<String, Value>,
        tab_id: Option<String>,
    ) -> Result<Value, ToolError> {
        check_open(&input, tab_id.as_deref())?;
        trim(&mut input, "profileId");
        // Models often pass a dev server as both; the target knows the machine.
        let target = input.shift_remove("target");
        if target.is_some() {
            input.shift_remove("url");
        }
        if let Some(open) = input.get("open").or_else(|| input.get("show")).cloned() {
            input.insert("open".to_owned(), open.clone());
            input.insert("show".to_owned(), open);
        }
        input.entry("reuseExistingTab").or_insert(Value::Bool(true));
        let (opened, _) = self
            .invoke(Operation::Open, input, tab_id, None)
            .await
            .map_err(told)?;
        let (Some(target), Some(tab)) = (target, opened.get("tabId").and_then(Value::as_str))
        else {
            return Ok(opened);
        };
        let mut navigate = Map::new();
        navigate.insert("target".to_owned(), target);
        let (there, _) = self
            .invoke(Operation::Navigate, navigate, Some(tab.to_owned()), None)
            .await
            .map_err(told)?;
        Ok(there)
    }

    fn list(&self, input: &Map<String, Value>) -> Value {
        let number = |name: &str| {
            let number = input.get(name).and_then(Value::as_u64)?;
            usize::try_from(number).ok()
        };
        let mut listed = self
            .services
            .sessions
            .list(&self.scope.thread_id)
            .to_value();
        let start = number("cursor").unwrap_or(0);
        let limit = number("limit").map_or(DEFAULT_PAGE, |limit| limit.clamp(1, MAX_PAGE));
        let end = start.saturating_add(limit);
        let sessions = listed["sessions"].as_array().cloned().unwrap_or_default();
        let next = (end < sessions.len()).then_some(end);
        let page: Vec<Value> = sessions.into_iter().skip(start).take(limit).collect();
        listed["sessions"] = page.into();
        listed["nextCursor"] = json!(next);
        listed
    }

    async fn close(&self, tab_id: String) -> Result<Value, ToolError> {
        let thread = self.scope.thread_id.as_str();
        let server = self
            .services
            .sessions
            .get(thread, &tab_id)
            .is_some_and(|session| session.runtime == Some(Runtime::Server));
        if server {
            self.invoke(Operation::Close, Map::new(), Some(tab_id), None)
                .await
                .map_err(|failure| ToolError::returned(&failure.tag, &failure.wire))?;
        } else {
            self.services.sessions.close(thread, Some(&tab_id));
        }
        Ok(json!({}))
    }
}

#[async_trait]
impl Tool for PreviewTool {
    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let grant = call.caller.agent()?;
        let services = self.services.get();
        let scope = Scope {
            environment_id: services.environment_id().await?,
            thread_id: grant.thread_id.as_str().to_owned(),
            provider_session_id: grant.credential_id.clone(),
            provider_instance_id: grant.instance_id.as_str().to_owned(),
        };
        if !call.caller.may(McpCapability::Preview) {
            let refused = match self.which {
                Which::List | Which::Close => ToolError::returned(
                    UNAVAILABLE,
                    &json!({
                        "_tag": UNAVAILABLE,
                        "capability": "preview",
                        "environmentId": scope.environment_id,
                        "threadId": scope.thread_id,
                        "providerSessionId": scope.provider_session_id,
                        "providerInstanceId": scope.provider_instance_id,
                    }),
                ),
                _ => ToolError::Failure {
                    tag: UNAVAILABLE.to_owned(),
                    text: UNAVAILABLE_MESSAGE.to_owned(),
                },
            };
            return Err(match self.which {
                Which::Snapshot => snapshot_failed(refused),
                _ => refused,
            });
        }
        let calling = Calling { services, scope };
        let mut input = call.arguments;
        let tab_id = match input.shift_remove("tabId") {
            Some(Value::String(tab)) => Some(tab),
            _ => None,
        };
        let value = match self.which {
            Which::Status => {
                calling
                    .invoke(Operation::Status, input, tab_id, None)
                    .await
                    .map_err(told)?
                    .0
            }
            Which::Open => calling.open(input, tab_id).await?,
            Which::Navigate => {
                check_navigate(&input)?;
                let timeout_ms = timeout_of(&input);
                calling
                    .invoke(Operation::Navigate, input, tab_id, timeout_ms)
                    .await
                    .map_err(told)?
                    .0
            }
            Which::Resize => {
                check_resize(&input)?;
                calling.act(Operation::Resize, input, tab_id).await?
            }
            Which::SetAppearance => {
                calling
                    .act(Operation::SetColorScheme, input, tab_id)
                    .await?
            }
            Which::Dialog => {
                calling
                    .invoke(Operation::Dialog, input, tab_id, None)
                    .await
                    .map_err(told)?
                    .0
            }
            Which::Evaluate => {
                trim(&mut input, "expression");
                let (result, target) = calling
                    .invoke(Operation::Evaluate, input, tab_id, None)
                    .await
                    .map_err(told)?;
                let mut answer = Map::new();
                if let Some(icon) = calling.icon(Operation::Evaluate, &result, target).await {
                    answer.insert("toolIcon".to_owned(), icon);
                }
                answer.insert("value".to_owned(), result);
                answer.into()
            }
            Which::Snapshot => {
                return calling
                    .snapshot(input, tab_id)
                    .await
                    .map_err(snapshot_failed);
            }
            Which::WaitFor => {
                let input = act::check_wait(input).map_err(|problem| refuse(&problem))?;
                calling.act(Operation::WaitFor, input, tab_id).await?
            }
            Which::Act => {
                let action = input.shift_remove("action");
                let action = action.as_ref().and_then(Value::as_str).unwrap_or_default();
                let (operation, input) = act::check_act(action, input)
                    .map_err(|problem| ToolError::orchestrator("invalid_request", problem))?;
                calling.act(operation, input, tab_id).await?
            }
            Which::RecordingStart => {
                let mut started = calling
                    .act(Operation::RecordingStart, input, tab_id)
                    .await?;
                started["maxSizeBytes"] = recording::MAX_BYTES.into();
                started
            }
            Which::RecordingStop => calling.recording_stop(input, tab_id).await?,
            Which::List => calling.list(&input),
            Which::Close => calling.close(tab_id.unwrap_or_default()).await?,
        };
        Ok(value.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/broker.json")).unwrap()
    }

    /// The rules the schemas do not say, against what upstream's decoder said.
    #[test]
    fn what_the_schemas_do_not_say_is_refused_in_upstreams_words() {
        for case in recorded()["refusals"].as_array().unwrap() {
            let input = case["input"].as_object().unwrap().clone();
            let refused = match case["name"].as_str().unwrap() {
                "PreviewAutomationResizeInput" => check_resize(&input),
                "PreviewAutomationNavigateInput" => check_navigate(&input),
                "PreviewAutomationOpenInput" => {
                    let tab = input.get("tabId").and_then(Value::as_str);
                    check_open(&input, tab)
                }
                // An act's and a wait's are checked below.
                _ => continue,
            };
            let said = match refused {
                Ok(()) => None,
                Err(ToolError::InvalidArguments(problem)) => Some(problem),
                Err(other) => panic!("{other}"),
            };
            assert_eq!(said.as_deref(), case["message"].as_str(), "{case}");
        }
    }

    #[test]
    fn a_failed_snapshot_is_told_in_the_text_and_beside_it() {
        let written = ToolError::orchestrator("invalid_request", "No pixels.");
        let ToolError::Result(output) = snapshot_failed(written) else {
            panic!("not shaped");
        };
        assert_eq!(
            output.content,
            [json!({ "type": "text", "text": "Preview snapshot failed: No pixels." })]
        );
        assert_eq!(
            output.structured,
            Some(json!({ "error": {
                "_tag": "OrchestratorMcpFailure",
                "operation": "snapshot",
                "failureCount": 1,
                "message": "No pixels.",
            }}))
        );
    }

    #[test]
    fn an_act_or_a_wait_is_refused_in_upstreams_words() {
        let mut checked = 0;
        for case in recorded()["refusals"].as_array().unwrap() {
            let input = case["input"].as_object().unwrap().clone();
            let name = case["name"].as_str().unwrap();
            let name = name
                .strip_prefix("PreviewAutomation")
                .and_then(|name| name.strip_suffix("Input"))
                .unwrap();
            let said = match name {
                "WaitFor" => act::check_wait(input).err(),
                "Click" | "Hover" | "Select" | "Drag" | "Upload" | "Type" | "Press" | "Scroll" => {
                    act::check_act(&name.to_lowercase(), input).err()
                }
                _ => continue,
            };
            checked += 1;
            assert_eq!(said.as_deref(), case["message"].as_str(), "{case}");
        }
        assert!(checked > 35, "{checked}");
    }

    #[test]
    fn an_agent_without_browser_access_reads_upstreams_words() {
        assert_eq!(recorded()["unavailable"]["message"], UNAVAILABLE_MESSAGE);
    }
}
