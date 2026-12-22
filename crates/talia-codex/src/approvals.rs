//! What an approval says, and how its answer is told to Codex.

use serde_json::{Map, Value, json};
use talia_model::ProviderApprovalDecision;
use talia_prims::js;

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !js::trim(text).is_empty())
}

fn lines(lines: &[String]) -> Option<String> {
    Some(lines.join("\n")).filter(|text| !text.is_empty())
}

/// `codexCommandApprovalPrompt`.
pub(crate) fn command_prompt(params: &Value) -> Option<String> {
    let mut prompt = Vec::new();
    prompt.extend(text(&params["command"]).map(str::to_owned));
    prompt.extend(text(&params["cwd"]).map(|cwd| format!("cwd {cwd}")));
    let network = &params["networkApprovalContext"];
    if let (Some(protocol), Some(host)) = (network["protocol"].as_str(), network["host"].as_str()) {
        prompt.push(format!("network {protocol} {host}"));
    }
    lines(&prompt)
}

/// `codexFileChangeApprovalPrompt`: `changes` has the kind of each path.
pub(crate) fn change_prompt(params: &Value, changes: &Value) -> Option<String> {
    let mut changes: Vec<_> = changes.as_object().into_iter().flatten().collect();
    changes.sort_by(|(left, _), (right, _)| talia_prims::collate::locale_compare(left, right));
    let mut prompt: Vec<String> = changes
        .into_iter()
        .map(|(path, change)| {
            let kind = change["type"].as_str().unwrap_or_default();
            let to = change["move_path"].as_str().filter(|to| !to.is_empty());
            match to.filter(|_| kind == "update") {
                Some(to) => format!("{kind} {path} -> {to}"),
                None => format!("{kind} {path}"),
            }
        })
        .collect();
    prompt.extend(text(&params["grantRoot"]).map(|root| format!("write {}", js::trim(root))));
    lines(&prompt)
}

fn asks(permissions: &Value, access: &str) -> bool {
    let files = &permissions["fileSystem"];
    let listed = files[access].as_array().is_some_and(|it| !it.is_empty());
    let mut entries = files["entries"].as_array().into_iter().flatten();
    listed || entries.any(|entry| entry["access"] == access)
}

/// `providerRequestKindFromPermissions`.
pub(crate) fn permissions_kind(permissions: &Value) -> &'static str {
    if asks(permissions, "write") {
        "file-change"
    } else if asks(permissions, "read") {
        "file-read"
    } else {
        "command"
    }
}

/// `codexFileSystemPathLabel`.
fn label(path: &Value) -> String {
    let own = |key: &str| path[key].as_str().unwrap_or_default().to_owned();
    let special = &path["value"];
    let joined = |first: &str| {
        let parts = [Some(first), special["subpath"].as_str()];
        let parts: Vec<_> = parts
            .into_iter()
            .flatten()
            .filter(|it| !it.is_empty())
            .collect();
        parts.join("/")
    };
    match path["type"].as_str() {
        Some("path") => own("path"),
        Some("glob_pattern") => own("pattern"),
        _ => match special["kind"].as_str() {
            Some("root") => "/ (entire filesystem)".to_owned(),
            Some("slash_tmp") => "/tmp".to_owned(),
            Some("tmpdir") => "temporary directory".to_owned(),
            Some("minimal") => "minimal system paths".to_owned(),
            Some("project_roots") => joined("project roots"),
            _ => match joined(special["path"].as_str().unwrap_or_default()) {
                path if path.is_empty() => "unknown path".to_owned(),
                path => path,
            },
        },
    }
}

/// `codexPermissionsApprovalPrompt`.
pub(crate) fn permissions_prompt(permissions: &Value) -> Option<String> {
    let files = &permissions["fileSystem"];
    let mut prompt: Vec<String> = Vec::new();
    // Codex may list a path in both ways.
    let mut add = |line: String| {
        if !prompt.contains(&line) {
            prompt.push(line);
        }
    };
    for access in ["read", "write"] {
        for path in files[access].as_array().into_iter().flatten() {
            add(format!("{access} {}", path.as_str().unwrap_or_default()));
        }
    }
    for entry in files["entries"].as_array().into_iter().flatten() {
        let access = entry["access"].as_str().unwrap_or_default();
        add(format!("{access} {}", label(&entry["path"])));
    }
    if permissions["network"]["enabled"] == true {
        add("network".to_owned());
    }
    lines(&prompt)
}

/// `permissionsResponseFromDecision`.
pub(crate) fn permissions_answer(decision: ProviderApprovalDecision, wanted: &Value) -> Value {
    match decision {
        ProviderApprovalDecision::Accept => json!({ "permissions": wanted, "scope": "turn" }),
        ProviderApprovalDecision::AcceptForSession => {
            json!({ "permissions": wanted, "scope": "session" })
        }
        _ => json!({ "permissions": {}, "scope": "turn" }),
    }
}

/// The id a question has in the app.
pub(crate) fn question_id(question: &Value, index: usize) -> String {
    match text(&question["id"]) {
        Some(id) => js::trim(id).to_owned(),
        None => format!("question-{}", index + 1),
    }
}

/// `toCodexUserInputAnswers`.
pub(crate) fn answers(answers: &Value, questions: &[Value]) -> Value {
    let mut out = Map::new();
    for (id, value) in answers.as_object().into_iter().flatten() {
        let mut asked = questions.iter().enumerate();
        let Some((_, question)) = asked.find(|(index, it)| question_id(it, *index) == *id) else {
            continue;
        };
        let string = |value: &Value| match value {
            Value::String(text) => text.clone(),
            value => talia_json::stringify(value),
        };
        let texts: Vec<String> = match value {
            Value::Array(values) => values.iter().map(string).collect(),
            Value::Null => Vec::new(),
            value => vec![string(value)],
        };
        let native = question["id"].as_str().unwrap_or_default();
        out.insert(native.to_owned(), json!({ "answers": texts }));
    }
    Value::Object(out)
}

/// `toMcpElicitationResponse` for a yes, as far as a form can be filled in
/// from its own defaults. Nothing for one that needs a person.
pub(crate) fn accepted_form(params: &Value) -> Option<Value> {
    if params["mode"] == "url" {
        return None;
    }
    let Some(form) = params["requestedSchema"].as_object() else {
        return Some(json!({ "action": "accept" }));
    };
    let mut content = Map::new();
    let fields = form.get("properties").and_then(Value::as_object);
    for (key, field) in fields.into_iter().flatten() {
        if !field["default"].is_null() {
            content.insert(key.clone(), field["default"].clone());
        }
    }
    let mut required = form
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    required
        .all(|key| content.contains_key(key))
        .then(|| json!({ "action": "accept", "content": content }))
}
