//! What is right although the schema of the pin does not have it: the redesign's additions
//! (`docs/upstream/redesign-delta.md`, the section is named at each). Everything else that the
//! schema does not name is refused. Each line goes when the pin has it.
//!
//! The server decodes a request with the pin's schema, which drops these without a word: one that
//! a request has needs its line in the server's `keep_added` and its example in
//! `crates/talia-server/tests/added_fields.json`. The tests of both sides say so.

use serde_json::{Map, Value, json};

const NUMBER: &str = r#"{"type":"integer","minimum":0}"#;
const TEXT: &str = r#"{"type":"string"}"#;
const FLAG: &str = r#"{"type":"boolean"}"#;
/// A field whose shape the delta describes in words only.
const ANY: &str = "{}";

/// Definition, field, what it holds. All of them may be left out.
const FIELDS: &[(&str, &str, &str)] = &[
    // §2 `retryOfRunId`
    (
        "OrchestrationV2CommandMessageDispatch",
        "retryOfRunId",
        TEXT,
    ),
    ("OrchestrationV2ConversationMessage", "retryOfRunId", TEXT),
    ("OrchestrationV2TurnItemUserMessage", "retryOfRunId", TEXT),
    // talia's own: what the user has to do for background work, and that they did it
    (
        "OrchestrationV2CommandMessageDispatch",
        "doneTaskIds",
        r#"{"type":"array","items":{"type":"string"}}"#,
    ),
    (
        "OrchestrationV2PendingBackgroundTaskBackgroundTask",
        "userAction",
        ANY,
    ),
    (
        "OrchestrationV2PendingBackgroundTaskCommand",
        "userAction",
        ANY,
    ),
    (
        "OrchestrationV2PendingBackgroundTaskMonitor",
        "userAction",
        ANY,
    ),
    (
        "OrchestrationV2PendingBackgroundTaskSubagent",
        "userAction",
        ANY,
    ),
    // §2 `messageCount` on the thread shell
    ("OrchestrationV2ThreadShell", "messageCount", NUMBER),
    ("OrchestrationV2ThreadShellPatch", "messageCount", NUMBER),
    // §2 `breakdown` on token usage
    ("ThreadTokenUsageSnapshot", "breakdown", BREAKDOWN),
    (
        "OrchestrationV2ProviderTurnTokenUsage",
        "breakdown",
        BREAKDOWN,
    ),
    // §2 what the wire projection derives
    (
        "OrchestrationV2TurnItemCommandExecution",
        "failedTestCount",
        NUMBER,
    ),
    // §3 Terminal
    (
        "TerminalSummary",
        "lastCommandExitCode",
        r#"{"type":"integer"}"#,
    ),
    (
        "TerminalAttachStreamEventActivity",
        "lastCommandExitCode",
        r#"{"type":"integer"}"#,
    ),
    // §4 Git and source control
    (
        "VcsStatusLocalResultWorkingTreeFilesItem",
        "status",
        FILE_STATUS,
    ),
    ("VcsRef", "lastCommitAt", NUMBER),
    ("PullRequestCheck", "startedAt", TEXT),
    ("PullRequestCheck", "completedAt", TEXT),
    ("PullRequestReviewThread", "snippet", ANY),
    ("PullRequestReviewerCandidate", "suggestion", SUGGESTION),
    ("PullRequestReviewerCandidate", "requestedAt", TEXT),
    ("PullRequestCommit", "checks", ANY),
    ("PullRequestActivity", "reviewRequests", ANY),
    // §5 server settings
    ("ServerSettings", "layout", ANY),
    // Upstream's 82b9c8121, after the pin: old tool calls are deleted (`talia-log`, `steps.rs`)
    ("ServerSettings", "deleteOldToolCalls", FLAG),
    ("ServerSettingsFullWire", "deleteOldToolCalls", FLAG),
    ("ServerSettingsUpdateResult", "deleteOldToolCalls", FLAG),
    ("ClientServerSettingsPatch", "deleteOldToolCalls", FLAG),
    (
        "ExecutionEnvironmentCapabilities",
        "deleteOldToolCalls",
        FLAG,
    ),
    ("OrchestrationV2TurnItemDynamicTool", "outputExpired", FLAG),
    // Upstream's 7d8f43233, after the pin: which log a place in it is of (`talia-log`, `log_runs.rs`)
    ("OrchestrationV2SubscribeShellInput", "eventLogId", TEXT),
    ("OrchestrationV2SubscribeThreadInput", "eventLogId", TEXT),
    ("OrchestrationV2ShellSnapshot", "eventLogId", TEXT),
    (
        "OrchestrationV2ShellStreamItemSynchronized",
        "eventLogId",
        TEXT,
    ),
    (
        "OrchestrationV2ThreadStreamItemSnapshot",
        "eventLogId",
        TEXT,
    ),
    (
        "OrchestrationV2ThreadStreamItemSynchronized",
        "eventLogId",
        TEXT,
    ),
    // §1 the capability of the new method
    (
        "ExecutionEnvironmentCapabilities",
        "agentSessionImportProgress",
        FLAG,
    ),
    // talia's own: it lists sessions one by one (`talia-projects`)
    ("ExecutionEnvironmentCapabilities", "agentSessionList", FLAG),
    // and imports from the other app (`talia-import`)
    ("ExecutionEnvironmentCapabilities", "appImport", FLAG),
    ("ExecutionEnvironmentCapabilities", "appImportKeys", FLAG),
    // and reads GitHub's issues together (`talia-issues`)
    (
        "ExecutionEnvironmentCapabilities",
        "gitHubIssueSummaries",
        FLAG,
    ),
    // and keeps the picture that is a project's icon (`talia-projects`)
    (
        "ExecutionEnvironmentCapabilities",
        "projectIconUploads",
        FLAG,
    ),
    ("ProjectMutationProjectUpdate", "faviconUpload", TEXT),
    // §8 Relay client installation
    (
        "RelayClientInstallProgressEventSchemaProgress",
        "downloadedBytes",
        NUMBER,
    ),
    (
        "RelayClientInstallProgressEventSchemaProgress",
        "checksumVerified",
        FLAG,
    ),
    // talia's own: what an update of it says while it runs (`talia-service`, its as-built note)
    ("ServerSelfUpdateProgressEventProgress", "updateId", TEXT),
    (
        "ServerSelfUpdateProgressEventProgress",
        "targetVersion",
        TEXT,
    ),
    // talia's own: the content a save expects to replace (`talia-files`)
    ("ProjectWriteFileInput", "expected", TEXT),
    // talia's own: a tab that stays with the server's browser (`talia-preview`)
    ("PreviewOpenInput", "headless", FLAG),
    // talia's own: a page in the short form that the stream has (`talia-peers`)
    (
        "PeerLinkThreadHistoryInput",
        "acceptCompactItemBodies",
        FLAG,
    ),
    // talia's own: when a project's icon file last changed (`talia-files`)
    ("AssetCreateUrlResult", "sourceChangedAt", NUMBER),
    // and the size a copy of a picture is shown in
    ("AssetCreateUrlInput", "fit", SIZE),
];

/// Each definition with a field of these.
pub(crate) fn fields() -> impl Iterator<Item = (&'static str, &'static str)> {
    FIELDS
        .iter()
        .map(|(definition, field, _)| (*definition, *field))
}

const SIZE: &str = r#"{"type":"object","additionalProperties":false,"required":["width","height"],
    "properties":{"width":{"type":"number"},"height":{"type":"number"}}}"#;

const BREAKDOWN: &str = r#"{"type":"array","maxItems":16,"items":{"type":"object",
    "additionalProperties":false,"required":["kind","tokens"],"properties":{
    "tokens":{"type":"integer","minimum":0},
    "kind":{"enum":["system_prompt","system_tools","mcp_tools","t3_tools","memory_files",
    "skills","custom_agents","messages","other"]}}}}"#;
const FILE_STATUS: &str = r#"{"enum":["added","modified","deleted","renamed","untracked"]}"#;
const SUGGESTION: &str =
    r#"{"enum":["touched these files","commented on these files","suggested by GitHub"]}"#;

/// §5 Keybindings: the commands added to `KeybindingCommandVariant0`, `layout.*` apart.
const COMMANDS: &[&str] = &[
    "pullRequests.toggle",
    "tab.new",
    "tab.next",
    "tab.previous",
    "tab.close",
    "git.commitPush",
];
/// §5 the `layout.*` commands.
const LAYOUT: &[&str] = &[
    "centerColumn",
    "cycleColumnWidth",
    "fill",
    "focusDown",
    "focusFirstColumn",
    "focusLastColumn",
    "focusLeft",
    "focusRight",
    "focusUp",
    "focusWorkspaceDown",
    "focusWorkspaceUp",
    "moveDown",
    "moveLeft",
    "moveRight",
    "moveToWorkspaceDown",
    "moveToWorkspaceUp",
    "moveUp",
    "moveWorkspaceDown",
    "moveWorkspaceUp",
    "overview",
    "pullLeft",
    "pullRight",
    "shortcutSheet",
    "splitDown",
    "splitRight",
];

#[expect(
    clippy::expect_used,
    reason = "written here: it parses or no test passes"
)]
pub(crate) fn add(methods: &mut Vec<Value>, definitions: &mut Map<String, Value>) {
    for (definition, field, schema) in FIELDS {
        let schema: Value = serde_json::from_str(schema).expect("a schema");
        let properties = definitions
            .get_mut(*definition)
            .and_then(|found| found.get_mut("properties"))
            .and_then(Value::as_object_mut)
            .expect(definition);
        properties.insert((*field).to_owned(), schema);
    }
    let commands = definitions
        .get_mut("KeybindingCommandVariant0")
        .and_then(|found| found.get_mut("enum"))
        .and_then(Value::as_array_mut)
        .expect("the commands of the keybindings");
    commands.extend(COMMANDS.iter().map(|one| Value::from(*one)));
    commands.extend(
        LAYOUT
            .iter()
            .map(|one| Value::from(format!("layout.{one}"))),
    );
    // §1: the import that says how far it is.
    let plain = methods
        .iter()
        .find(|method| method["method"] == "agentSessions.import")
        .expect("the plain import")
        .clone();
    let progress = json!({"anyOf": [
        {"type": "object", "additionalProperties": false, "required": ["type", "processedCount"],
         "properties": {"type": {"const": "progress"},
                        "processedCount": {"type": "integer", "minimum": 0}}},
        {"type": "object", "additionalProperties": false, "required": ["type", "result"],
         "properties": {"type": {"const": "complete"}, "result": plain["success"]}},
    ]});
    file_changed(methods);
    diff_route(methods, definitions);
    report_routes(methods);
    sessions(methods, &plain["error"]);
    import_keys(methods);
    methods.push(json!({
        "method": "agentSessions.importWithProgress",
        "stream": true,
        "payload": plain["payload"],
        "success": progress,
        "error": plain["error"],
    }));
}

/// talia's own error of a save over a file that changed since it was read (`talia-files`).
#[expect(
    clippy::expect_used,
    reason = "written here: it parses or no test passes"
)]
fn file_changed(methods: &mut [Value]) {
    let write = methods
        .iter_mut()
        .find(|method| method["method"] == "projects.writeFile")
        .expect("the save");
    let changed = json!({"type": "object", "additionalProperties": false,
        "required": ["_tag", "cwd", "relativePath", "message"], "properties": {
        "_tag": {"const": "ProjectFileChangedError"}, "cwd": {"type": "string"},
        "relativePath": {"type": "string"}, "message": {"type": "string"}}});
    write["error"] = json!({"anyOf": [write["error"].take(), changed]});
}

/// "Also copy API keys" of the import from T3 Code (`talia-import`).
fn import_keys(methods: &mut Vec<Value>) {
    let of = json!({"type": "object", "additionalProperties": false,
        "required": ["threadId", "allow"],
        "properties": {"threadId": {"type": "string"}, "allow": {"type": "boolean"}}});
    methods.push(json!({
        "method": "appImport.allowKeys",
        "stream": false,
        "payload": of,
        "success": of,
        "error": {"not": {}},
    }));
}

/// A request of the app that goes over HTTP by a `Call`, with its path as the name: upstream has
/// its types in `packages/contracts/src/pullRequest.ts`, which the export does not reach. Its
/// refusals are HTTP's and are not held against a list.
#[expect(
    clippy::expect_used,
    reason = "written here: it parses or no test passes"
)]
fn diff_route(methods: &mut Vec<Value>, definitions: &Map<String, Value>) {
    let mut input = definitions
        .get("PullRequestRef")
        .expect("a reference to a pull request")
        .clone();
    for name in ["cursor", "commit", "path"] {
        input["properties"][name] =
            json!({"type": "string", "minLength": 1, "x-talia-undefined-or": true});
    }
    let omitted = json!({"type": "object", "additionalProperties": false,
    "required": ["path", "additions", "deletions"], "properties": {
        "path": {"type": "string", "minLength": 1},
        "additions": {"type": "number"}, "deletions": {"type": "number"}}});
    methods.push(json!({
        "method": "/api/pull-requests/diff",
        "stream": false,
        "payload": input,
        "success": {"type": "object", "additionalProperties": false,
            "required": ["patch", "truncated", "nextCursor"], "properties": {
            "patch": {"type": "string"},
            "truncated": {"type": "boolean"},
            "nextCursor": {"anyOf": [{"type": "string", "minLength": 1}, {"type": "null"}]},
            "omittedFileStats": {"type": "array", "items": omitted},
            "withheldFilesReadable": {"type": "boolean"}}},
        "error": {},
    }));
}

/// talia's own two: the reports of faults in it, and sending one (`talia-report-sender`).
fn report_routes(methods: &mut Vec<Value>) {
    let text = json!({"type": "string"});
    let number = json!({"type": "integer", "minimum": 0});
    let report = json!({"type": "object", "additionalProperties": false,
        "required": ["id", "createdAt", "seen", "kind", "place", "actual"], "properties": {
        "id": text, "createdAt": text, "seen": number, "kind": text, "place": text,
        "actual": text, "title": text, "body": text, "why": text, "issue": text,
        "sentAt": text}});
    methods.push(json!({
        "method": "/api/talia/reports",
        "stream": false,
        "payload": {"type": "object", "additionalProperties": false, "properties": {}},
        "success": {"type": "object", "additionalProperties": false,
            "required": ["repository", "perDay", "left", "more", "reports"], "properties": {
            "repository": text, "perDay": number, "left": number, "more": number,
            "reports": {"type": "array", "items": report}}},
        "error": {},
    }));
    methods.push(json!({
        "method": "/api/talia/reports/send",
        "stream": false,
        "payload": {"type": "object", "additionalProperties": false,
            "required": ["id", "title", "body"],
            "properties": {"id": text, "title": text, "body": text}},
        "success": {"type": "object", "additionalProperties": false, "required": ["sent"],
            "properties": {"sent": {"type": "boolean"}, "issue": text, "why": text, "page": text}},
        "error": {},
    }));
}

/// talia's own two: the sessions of the agents one by one, and the import of those that a person
/// chose (`talia-projects`).
fn sessions(methods: &mut Vec<Value>, refusals: &Value) {
    let text = json!({"type": "string"});
    let maybe = json!({"anyOf": [{"type": "string"}, {"type": "null"}]});
    let number = json!({"type": "integer", "minimum": 0});
    let state = json!({"enum": ["new", "changed", "here", "deleted", "elsewhere"]});
    let session = json!({"type": "object", "additionalProperties": false,
        "required": ["id", "source", "providerInstanceId", "title", "firstMessage",
            "lastActiveAt", "bytes", "state"], "properties": {
        "id": text, "source": {"enum": ["claudeAgent", "codex", "pi"]},
        "providerInstanceId": text, "title": maybe, "firstMessage": maybe,
        "lastActiveAt": maybe, "bytes": number, "state": state}});
    let git = json!({"anyOf": [{"type": "null"}, {"type": "object",
        "additionalProperties": false, "required": ["remoteKey", "repository"],
        "properties": {"remoteKey": maybe, "repository": maybe}}]});
    let project = json!({"type": "object", "additionalProperties": false,
        "required": ["path", "title", "projectId", "git", "sessions"], "properties": {
        "path": text, "title": text, "projectId": maybe, "git": git,
        "sessions": {"type": "array", "items": session}}});
    methods.push(json!({
        "method": "agentSessions.list",
        "stream": false,
        "payload": {"type": "object", "additionalProperties": false, "properties": {}},
        "success": {"type": "object", "additionalProperties": false,
            "required": ["projects", "folderGone", "noProject", "truncated", "scannedAt"],
            "properties": {"projects": {"type": "array", "items": project},
                "folderGone": number, "noProject": number, "truncated": {"type": "boolean"},
                "scannedAt": text}},
        "error": refusals,
    }));
    let skipped = json!({"type": "object", "additionalProperties": false,
        "required": ["id", "title", "why"],
        "properties": {"id": text, "title": maybe, "why": text}});
    let result = json!({"type": "object", "additionalProperties": false,
        "required": ["importedCount", "continuedCount", "hereCount", "skipped"], "properties": {
        "importedCount": number, "continuedCount": number, "hereCount": number,
        "skipped": {"type": "array", "items": skipped}}});
    methods.push(json!({
        "method": "agentSessions.importChosen",
        "stream": true,
        "payload": {"type": "object", "additionalProperties": false,
            "required": ["projectId", "sessions"], "properties": {
            "projectId": text, "expectedWorkspaceRoot": text,
            "sessions": {"type": "array", "items": text}}},
        "success": {"anyOf": [
            {"type": "object", "additionalProperties": false,
             "required": ["type", "processedCount"],
             "properties": {"type": {"const": "progress"}, "processedCount": number}},
            {"type": "object", "additionalProperties": false, "required": ["type", "result"],
             "properties": {"type": {"const": "complete"}, "result": result}},
        ]},
        "error": refusals,
    }));
}
