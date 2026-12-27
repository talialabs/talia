//! The words of the contract's errors. Most of them carry no `message`: upstream's classes make
//! it of their fields, so on the wire there are only the fields, and a person must not get to
//! read those as JSON.

use serde_json::Value;

use crate::rpc::Refusal;
use crate::{browser, link_request, secret, trackers};

/// Whether this app reads the fields of an error itself. Such a one stays the JSON of its fields
/// in [`Refusal::text`]; whoever shows it takes [`said`] or the words of its own page.
pub(crate) fn read(error: &Value) -> bool {
    match error["_tag"].as_str().unwrap_or_default() {
        // `issues::said`, `issues::why`; the cards of a secret and of a link, which say no other
        // words than their own.
        "IssueOperationError" | "SecretRequestError" | "PeerLinkRequestError" => true,
        // By these two `pull_sharing::route` knows where a call may go.
        "PullRequestOperationError" => error["operation"] == "routeIdentity",
        // The list leads to the settings where Bitbucket is signed out.
        "PullRequestUnavailableError" => {
            error["reason"] == "provider-unsupported"
                || crate::pull_list_rest::bitbucket_signed_out(error)
        }
        _ => false,
    }
}

/// An error, what its `reason` is (or the kind of its `resource`; empty: any), and what is said.
/// A `{field}` that is not there makes the next line of the same error count.
#[rustfmt::skip]
const SENTENCES: &[(&str, &str, &str)] = &[
    ("AgentFeedbackRequestError", "load_failed", "Could not load the feedback report."),
    ("AgentFeedbackRequestError", "not_found", "This feedback report no longer exists."),
    ("AgentFeedbackRequestError", "already_answered", "This feedback report was already answered."),
    ("AgentFeedbackRequestError", "feedback_off", "Agent feedback is off, so this report was not sent."),
    ("AgentFeedbackRequestError", "", "Could not record your answer."),
    ("AgentSessionImportProjectChangedError", "", "Project '{projectId}' changed directories. Scan for projects again before importing history."),
    ("AgentSessionImportProjectNotFoundError", "", "Project '{projectId}' does not exist."),
    ("AgentSessionScanError", "", "Failed to scan agent sessions during {operation}."),
    ("AssetAttachmentNotFoundError", "", "Attachment was not found."),
    ("AssetGitHubMediaUrlValidationError", "", "Only media a source control host keeps behind a credential can be fetched with one."),
    ("AssetPreviewTypeValidationError", "media-file", "Only images, videos, audio, HTML, and PDF files can be previewed."),
    ("AssetPreviewTypeValidationError", "draft-workspace-file", "Only images, videos, audio, HTML, and PDF files can be previewed."),
    ("AssetPreviewTypeValidationError", "", "Only browser documents and images can be previewed."),
    ("AssetProjectFaviconInspectionError", "", "Failed to inspect the project favicon."),
    ("AssetProjectFaviconNotFoundError", "", "Project favicon was not found."),
    ("AssetProjectFaviconResolutionError", "", "Failed to resolve project favicon."),
    ("AssetSigningKeyLoadError", "", "Failed to load the asset signing key."),
    ("AssetWorkspaceAssetInspectionError", "media-file", "Failed to inspect the media file."),
    ("AssetWorkspaceAssetInspectionError", "", "Failed to inspect the workspace asset."),
    ("AssetWorkspaceAssetNotFoundError", "media-file", "Media file was not found."),
    ("AssetWorkspaceAssetNotFoundError", "tool-output-image", "Tool output image was not found."),
    ("AssetWorkspaceAssetNotFoundError", "", "Workspace asset was not found."),
    ("AssetWorkspaceContextNotFoundError", "", "Workspace context was not found."),
    ("AssetWorkspaceContextResolutionError", "", "Failed to resolve workspace context."),
    ("AssetWorkspacePathValidationError", "", "Workspace file path must be relative to the project root."),
    ("AssetWorkspaceResolutionError", "", "Failed to resolve workspace."),
    ("AssetWorkspaceRootNormalizationError", "", "Failed to normalize the workspace root."),
    ("AttachmentUploadSigningKeyError", "", "Failed to load the attachment upload signing key."),
    ("DatabaseReclaimError", "", "{reason}"),
    ("DeviceActionUnavailableError", "helper_missing", "Device {operation} requires a helper missing from this install. Set up device support again."),
    ("DeviceActionUnavailableError", "", "Device {operation} is not supported on {platform}."),
    ("DeviceBootError", "disk_space", "Device {deviceId} failed to boot: There is not enough free disk space on its device host.\n\n{diagnostics}"),
    ("DeviceBootError", "disk_space", "Device {deviceId} failed to boot: There is not enough free disk space on its device host. The device host sent no details. Try again or open another device; if it keeps failing, check the device on that host."),
    ("DeviceBootError", "timeout", "Device {deviceId} failed to boot: The device did not become ready in time.\n\n{diagnostics}"),
    ("DeviceBootError", "timeout", "Device {deviceId} failed to boot: The device did not become ready in time. The device host sent no details. Try again or open another device; if it keeps failing, check the device on that host."),
    ("DeviceBootError", "launch_failed", "Device {deviceId} failed to boot: The simulator or emulator could not start.\n\n{diagnostics}"),
    ("DeviceBootError", "launch_failed", "Device {deviceId} failed to boot: The simulator or emulator could not start. The device host sent no details. Try again or open another device; if it keeps failing, check the device on that host."),
    ("DeviceBootError", "", "Device {deviceId} failed to boot."),
    ("DeviceEasAccountError", "", "{reason}"),
    ("DeviceHostUnavailableError", "", "{hostLabel} is unavailable: {reason}"),
    ("DeviceHostUnavailableError", "", "Device host {hostId} is unavailable: {reason}"),
    ("DeviceNotFoundError", "", "Device {deviceId} was not found on host {hostId}."),
    ("DeviceOperationError", "command_failed", "Device {operation} failed: The device command failed (exit code {exitCode})."),
    ("DeviceOperationError", "command_failed", "Device {operation} failed: The device command failed."),
    ("DeviceOperationError", "request_failed", "Device {operation} failed: Could not communicate with device support. Try refreshing devices."),
    ("DeviceOperationError", "invalid_payload", "Device {operation} failed: The device request could not be encoded."),
    ("DeviceOperationError", "settings_failed", "Device {operation} failed: Could not read or save device settings."),
    ("DeviceOperationError", "hub_rejected", "Device {operation} failed: The device hub could not complete the request."),
    ("DeviceOperationError", "package_manager_missing", "Device {operation} failed: Device support needs npm, which is not on the server's PATH. Install npm (it comes with Node.js from nodejs.org), restart the server, then retry."),
    ("DeviceOperationError", "", "Device {operation} failed."),
    ("DevicePlatformUnavailableError", "", "{platform} devices are unavailable on host {hostId}: {reason}"),
    ("DeviceSimlockIdentityError", "", "{reason}"),
    ("ExternalLauncherBrowserSpawnError", "", "Failed to launch browser target '{target}' with '{command}'"),
    ("ExternalLauncherCommandNotFoundError", "", "Editor command not found: {command}"),
    ("ExternalLauncherEditorSpawnError", "", "Failed to launch '{target}' in {editor} with '{command}'"),
    ("ExternalLauncherNoDesktopSessionError", "", "File Explorer cannot open because the server runs outside the Windows desktop session"),
    ("ExternalLauncherRevealTargetMissingError", "", "No file or folder exists at {target}"),
    ("ExternalLauncherUnknownEditorError", "", "Unknown editor: {editor}"),
    ("ExternalLauncherUnsupportedEditorError", "", "Unsupported editor: {editor}"),
    ("ExternalLauncherUnsupportedTargetError", "", "{editor} cannot open a path containing line breaks or double quotes"),
    ("GitCommandError", "", "{detail} ({reason})"),
    ("GitManagerError", "", "Git manager failed in {operation}: {detail}"),
    ("GitPullRequestMaterializationError", "", "Failed to materialize pull request #{pullRequestNumber} branch {headBranch} as {localBranch}."),
    ("GuestShareCreateError", "disabled", "Guest links are off. Turn them on in Settings > Labs."),
    ("GuestShareCreateError", "connect_unavailable", "Guest links need a running Talia Connect tunnel."),
    ("GuestShareCreateError", "read_failed", "Failed to read the shared thread."),
    ("GuestShareCreateError", "changed", "The guest link changed while it was being created."),
    ("GuestShareCreateError", "", "This thread cannot be shared."),
    ("IssueUnavailableError", "tool-missing", "The tool this tracker is read through is not installed or set up."),
    ("IssueUnavailableError", "unauthenticated", "This tracker has no working credentials."),
    ("IssueUnavailableError", "", "Issues cannot be browsed for this project yet."),
    ("KeybindingsConfigParseError", "", "Unable to parse keybindings config at {configPath}: {detail}"),
    ("McpAppRequestError", "not-an-app", "This tool call has no MCP app."),
    ("McpAppRequestError", "provider-unsupported", "This thread's provider cannot run MCP app requests."),
    ("McpAppRequestError", "session-stopped", "The app's thread is not running. Send a message in the thread that created it to use the app again."),
    ("McpAppRequestError", "tool-not-callable", "This app cannot call that tool."),
    ("McpAppRequestError", "unsupported-content", "Only text and structured content are supported."),
    ("McpAppRequestError", "", "The app's MCP server request failed."),
    ("OrchestrationGetWorkflowScriptError", "invalid-path", "Workflow scripts must be absolute .js paths."),
    ("OrchestrationGetWorkflowScriptError", "root-unavailable", "Script root unavailable."),
    ("OrchestrationGetWorkflowScriptError", "not-found", "Script not found."),
    ("OrchestrationGetWorkflowScriptError", "outside-root", "Script path is outside the workflow scripts root."),
    ("OrchestrationGetWorkflowScriptError", "not-js", "Resolved script is not a .js file."),
    ("OrchestrationGetWorkflowScriptError", "not-regular-file", "Script is not a regular file."),
    ("OrchestrationGetWorkflowScriptError", "changed-during-read", "Script changed between resolution and open."),
    ("OrchestrationGetWorkflowScriptError", "", "Script read failed."),
    ("OrchestrationV2ForceStopThreadError", "superseded", "A new turn started, so nothing was force stopped."),
    ("OrchestrationV2ForceStopThreadError", "", "Failed to force stop the agent."),
    ("OrchestrationV2GetNativeChildWorkError", "", "Failed to read the subagent's work."),
    ("OrchestrationV2SearchThreadError", "", "Could not search this thread. Please retry."),
    ("OrchestrationV2StopWorkflowError", "not-running", "This workflow is no longer running."),
    ("OrchestrationV2StopWorkflowError", "unsupported", "This provider cannot stop a workflow."),
    ("OrchestrationV2StopWorkflowError", "unavailable", "This workflow has no live provider task."),
    ("OrchestrationV2StopWorkflowError", "", "Failed to stop the workflow."),
    ("PreviewClearProfileError", "", "The environment could not delete this browser profile's data."),
    ("PreviewControlRequiredError", "", "Take control of the server browser and use its viewer controls."),
    ("PreviewInvalidUrlError", "", "Invalid preview URL ({reason}). Use an http(s) URL or a host such as localhost:5173."),
    ("PreviewSessionLookupError", "", "Unknown preview session: thread={threadId}, tab={tabId}"),
    ("ProviderUploadFeedbackError", "", "Failed to upload feedback for thread {threadId}."),
    ("ServerNpmReleaseError", "", "Could not check the configured npm registry: {reason}"),
    ("ServerPrepareTriageError", "", "Could not write the triage session files."),
    ("ServerProviderUpdateError", "", "Provider update failed for {provider}: {reason}"),
    ("ServerSelfUpdateError", "", "Server update failed: {reason}"),
    ("TerminalCwdNotDirectoryError", "", "Terminal cwd is not a directory: {cwd}"),
    ("TerminalCwdNotFoundError", "", "Terminal folder does not exist: {cwd}. Restore the folder at this path before retrying."),
    ("TerminalCwdStatError", "", "Failed to access terminal cwd: {cwd}"),
    ("TerminalHistoryError", "", "Failed to {operation} terminal history for thread: {threadId}, terminal: {terminalId}"),
    ("TerminalNotRunningError", "", "Terminal is not running for thread: {threadId}, terminal: {terminalId}"),
    // Upstream's class has no words for this one.
    ("TerminalProcessChangedError", "", "The terminal's process has changed. Try again."),
    ("TerminalProviderEnvironmentError", "", "Could not prepare the terminal environment for provider instance: {providerInstanceId}"),
    ("TerminalProviderInstanceNotFoundError", "", "Provider instance is not available: {providerInstanceId}"),
    ("TerminalResizeError", "", "Failed to resize terminal for thread: {threadId}, terminal: {terminalId}, PID: {terminalPid} to {cols}x{rows}"),
    ("TerminalSessionLookupError", "", "Unknown terminal thread: {threadId}, terminal: {terminalId}"),
    ("TerminalWriteError", "", "Failed to write to terminal for thread: {threadId}, terminal: {terminalId}, PID: {terminalPid}"),
    ("TextGenerationError", "", "Text generation failed in {operation}: {detail}"),
    ("UsageReadError", "", "Usage read failed ({reason}): {detail}"),
    ("VcsCheckpointStorageError", "", "Could not {stage} checkpoint objects."),
    ("VcsProcessMissingExitCodeError", "", "VCS process completed without an exit code in {operation}: {command} ({cwd})"),
    ("VcsProcessOutputLimitError", "", "VCS process {stream} produced {observedBytes} bytes in {operation}: {command} ({cwd}), exceeding the {maxBytes} byte limit"),
    ("VcsProcessOutputReadError", "", "VCS process failed to read {stream} in {operation}: {command} ({cwd})"),
    ("VcsProcessSpawnError", "", "VCS process failed to spawn in {operation}: {command} ({cwd})"),
    ("VcsProcessStdinWriteError", "", "VCS process failed to write {stdinBytes} bytes to stdin in {operation}: {command} ({cwd})"),
    ("VcsProcessTimeoutError", "", "VCS process timed out in {operation}: {command} ({cwd}) after {timeoutMs}ms"),
];

/// What a refusal says to a person, whatever its text is.
pub(crate) fn said(refusal: &Refusal) -> String {
    let error = serde_json::from_str::<Value>(&refusal.text).ok();
    let Some(error) = error.filter(Value::is_object) else {
        return refusal.text.clone();
    };
    match known(&refusal.tag, &error) {
        Some(words) => words,
        None if error["_tag"].is_string() => plain(&refusal.tag),
        // Words of the server that happen to be JSON.
        None => refusal.text.clone(),
    }
}

/// The words of an error that has no `message`. Never its JSON.
pub(crate) fn words(tag: &str, error: &Value) -> String {
    known(tag, error).unwrap_or_else(|| plain(tag))
}

fn plain(tag: &str) -> String {
    if tag.is_empty() {
        "The server refused this and gave no reason.".to_owned()
    } else {
        format!("The server refused this ({tag}).")
    }
}

fn known(tag: &str, error: &Value) -> Option<String> {
    let field = |name: &str| error[name].as_str().filter(|word| !word.trim().is_empty());
    let kind = { field("reason") }
        .or_else(|| error["resource"]["_tag"].as_str())
        .unwrap_or_default();
    let own = match tag {
        "PeerLinkRequestError" => link_request::failure(&error.to_string()).map(str::to_owned),
        "PreviewStopLocalServerError" => {
            browser::not_stopped(&error.to_string()).map(str::to_owned)
        }
        "PullRequestUnavailableError" => Some(unavailable(error)),
        "SecretRequestError" => secret::failure(&error.to_string()),
        // The contract has no `detail` here; what a server says there is still the better answer.
        "ServerSettingsError" if field("detail").is_none() => Some(trackers::settings_error(error)),
        _ => { SENTENCES.iter() }
            .filter(|(of, when, _)| *of == tag && (when.is_empty() || *when == kind))
            .find_map(|(_, _, sentence)| filled(sentence, error)),
    };
    own.or_else(|| field("detail").map(str::to_owned))
        // A reason can be a sentence, or a word for programs.
        .or_else(|| { field("reason").filter(|reason| reason.contains(' ')) }.map(str::to_owned))
}

/// The sentence with the error's fields in it; none if one of them is missing.
fn filled(sentence: &str, error: &Value) -> Option<String> {
    let mut words = String::new();
    let mut rest = sentence;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, after) = after.split_once('}')?;
        words.push_str(before);
        match &error[name] {
            Value::String(text) if !text.is_empty() => words.push_str(text),
            Value::Number(number) => words.push_str(&number.to_string()),
            _ => return None,
        }
        rest = after;
    }
    words.push_str(rest);
    Some(words)
}

/// The words of a `PullRequestUnavailableError`, which the wire has no words of.
fn unavailable(error: &Value) -> String {
    let field = |name: &str| error[name].as_str().filter(|word| !word.is_empty());
    let requirement = field("requirement");
    match field("reason").unwrap_or_default() {
        "cli-missing" => requirement
            .unwrap_or("The tool this host is read through is not installed or set up.")
            .to_owned(),
        "cli-unauthenticated" => requirement
            .unwrap_or("This host has no working credentials.")
            .to_owned(),
        "provider-unsupported" => {
            "Change requests cannot be browsed for this project's host yet.".to_owned()
        }
        "repository-without-project" => match field("host") {
            Some(host) => format!(
                "No project here is on {host}. Add any {host} project to read its change requests."
            ),
            None => format!(
                "{} is not a project here. Add it as a project to read its change requests.",
                field("repository").unwrap_or("This repository")
            ),
        },
        // A reason of a newer server.
        _ => requirement
            .unwrap_or("This pull request cannot be read now.")
            .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::commits::refusal_words;
    use crate::rpc::{Conversation, Message};

    /// Said otherwise than upstream says it: git and its hosts by their own detail, as the web
    /// app's pages do, and what names the product, a tool of agents or nothing at all.
    const OWN: [&str; 16] = [
        "DeviceOperationError",
        "ExternalLauncherNoDesktopSessionError",
        "GitCommandError",
        "IssueOperationError",
        "IssueTrackerConnectionError",
        "PreviewInvalidUrlError",
        "PreviewStopLocalServerError",
        "PullRequestOperationError",
        "PullRequestUnavailableError",
        "SecretRequestError",
        "SourceControlProviderError",
        "SourceControlRepositoryError",
        "TerminalProcessChangedError",
        "VcsProcessExitError",
        "VcsRepositoryDetectionError",
        "VcsUnsupportedOperationError",
    ];

    /// What a call is refused with that the server ends with `error`.
    fn refused(error: &Value) -> Refusal {
        let mut conversation = Conversation::new(Some(4));
        let (id, _) = conversation.request("server.getConfig", &serde_json::json!({}));
        let frame = serde_json::json!({"_tag": "Exit", "requestId": id.to_string(), "exit": {
            "_tag": "Failure", "cause": [{"_tag": "Fail", "error": error}]}});
        let received = conversation.receive(&frame.to_string()).expect("a frame");
        match received.message {
            Some(Message::Exit(_, Err(refusal))) => refusal,
            _ => panic!("no refusal: {error}"),
        }
    }

    /// Every error of the contract that has no `message`, in all its shapes, as upstream says it.
    #[test]
    fn no_error_without_a_message_is_shown_as_json() {
        let text = include_str!("../tests/upstream/expected/refusals.json");
        let recorded: Value = serde_json::from_str(text).expect("the recorded answers");
        let (mut tags, mut wrong) = (BTreeSet::new(), Vec::new());
        for one in recorded.as_array().expect("cases") {
            let (error, message) = (&one["error"], &one["message"]);
            let tag = error["_tag"].as_str().expect("a tag");
            tags.insert(tag);
            let refusal = refused(error);
            assert_eq!(refusal.tag, tag);
            if refusal.text.starts_with('{') != read(error) {
                wrong.push(format!("{tag}: {}", refusal.text));
            }
            let words = refusal_words(&refusal);
            // The one reason only an agent gets to read.
            let plain = words.starts_with("The server refused") && tag != "SecretRequestError";
            // The service has another name here.
            let named = message
                .as_str()
                .map(|said| said.replace("T3 Connect", "Talia Connect"));
            let same = OWN.contains(&tag) || named.as_deref() == Some(words.as_str());
            if words.is_empty() || words.contains('{') || plain || !same {
                wrong.push(format!("{tag}: {words} / {message}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(tags.len(), 97);
    }

    /// What the router of shared pull requests asks a refusal for (`pull_sharing::route`).
    #[test]
    fn the_two_fields_that_route_a_pull_request_are_still_there() {
        for (tag, name, value) in [
            ("PullRequestOperationError", "operation", "routeIdentity"),
            (
                "PullRequestUnavailableError",
                "reason",
                "provider-unsupported",
            ),
        ] {
            let refusal = refused(&serde_json::json!({"_tag": tag, name: value, "detail": "No."}));
            let error: Value = serde_json::from_str(&refusal.text).expect("its fields");
            assert_eq!(error[name], value);
            let other = refused(&serde_json::json!({"_tag": tag, name: "else", "detail": "No."}));
            assert!(!other.text.contains('{'), "{}", other.text);
        }
    }

    /// Two that testers met as JSON. What is shown is the text itself: `client/receive.rs` for a
    /// branch, `app/tools.rs` for a sign-in.
    #[test]
    fn a_refused_vcs_switch_ref_says_gits_detail() {
        let refusal = refused(&serde_json::json!({"_tag": "GitCommandError",
            "operation": "GitVcsDriver.switchRef", "command": "git checkout", "cwd": "/code/lamps",
            "detail": "git checkout failed"}));
        assert_eq!(refusal.tag, "GitCommandError");
        assert_eq!(refusal.text, "git checkout failed");
    }

    #[test]
    fn a_wrong_address_in_the_mcp_sign_in_is_refused_in_one_sentence() {
        let refusal = refused(&serde_json::json!({"_tag": "ProviderMcpSignInError",
            "server": "lamps", "detail": "That address isn't from this sign-in."}));
        assert_eq!(refusal.tag, "ProviderMcpSignInError");
        assert_eq!(refusal.text, "That address isn't from this sign-in.");
    }

    #[test]
    fn an_error_of_a_later_server_says_its_detail_its_reason_or_its_name() {
        let said = |error: Value| refused(&error).text;
        let json = |text: &str| serde_json::from_str(text).expect("JSON");
        assert_eq!(
            said(json(
                r#"{"_tag":"ServerSettingsError","operation":"write-file","detail":"The disk is full."}"#
            )),
            "The disk is full."
        );
        assert_eq!(
            said(json(r#"{"_tag":"LampError","detail":"No oil."}"#)),
            "No oil."
        );
        assert_eq!(
            said(json(r#"{"_tag":"LampError","reason":"No oil."}"#)),
            "No oil."
        );
        assert_eq!(
            said(json(
                r#"{"_tag":"LampError","reason":"no-oil","cause":{"key":"s3cret"}}"#
            )),
            "The server refused this (LampError)."
        );
        assert_eq!(
            said(json("{}")),
            "The server refused this and gave no reason."
        );
        assert_eq!(
            said(json(r#"{"_tag":"LampError","message":"Out."}"#)),
            "Out."
        );
    }
}
