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

/// The permissions that the card can name, or `None` when one is no such
/// request. As upstream's decoder, which leaves out the fields it does not know:
/// what a newer Codex adds is not granted, since nobody was shown it.
pub(crate) fn known_permissions(asked: &Value) -> Option<Value> {
    let asked = asked.as_object()?;
    let mut known = Map::new();
    let kinds: [(&str, Reader); 2] = [("fileSystem", file_system), ("network", network)];
    for (kind, read) in kinds {
        if let Some(value) = asked.get(kind) {
            known.insert(kind.to_owned(), or_null(value, read)?);
        }
    }
    Some(Value::Object(known))
}

/// Reads a value into what is known of it, `None` when it is malformed.
type Reader = fn(&Value) -> Option<Value>;

fn or_null(value: &Value, read: Reader) -> Option<Value> {
    match value {
        Value::Null => Some(Value::Null),
        value => read(value),
    }
}

/// The fields of `value` that `fields` names, each optional.
fn fields_of(value: &Value, fields: &[(&str, Reader)]) -> Option<Value> {
    let value = value.as_object()?;
    let mut known = Map::new();
    for (field, read) in fields {
        if let Some(value) = value.get(*field) {
            known.insert((*field).to_owned(), or_null(value, *read)?);
        }
    }
    Some(Value::Object(known))
}

fn array(value: &Value, read: Reader) -> Option<Value> {
    let items = value.as_array()?.iter().map(read);
    items.collect::<Option<Vec<_>>>().map(Value::Array)
}

fn string(value: &Value) -> Option<Value> {
    value.is_string().then(|| value.clone())
}

fn file_system(value: &Value) -> Option<Value> {
    let paths: Reader = |value| array(value, string);
    let depth: Reader = |value| {
        let whole = value
            .as_f64()
            .is_some_and(|it| it >= 1.0 && it.fract() == 0.0);
        whole.then(|| value.clone())
    };
    let entries: Reader = |value| array(value, entry);
    fields_of(
        value,
        &[
            ("entries", entries),
            ("globScanMaxDepth", depth),
            ("read", paths),
            ("write", paths),
        ],
    )
}

fn network(value: &Value) -> Option<Value> {
    fields_of(
        value,
        &[("enabled", |value| value.is_boolean().then(|| value.clone()))],
    )
}

/// One place and what is asked for there.
fn entry(value: &Value) -> Option<Value> {
    let access = value["access"].as_str()?;
    if !["read", "write", "deny"].contains(&access) {
        return None;
    }
    let path = &value["path"];
    let kind = path["type"].as_str()?;
    let path = match kind {
        "path" => json!({ "type": kind, "path": string(&path["path"])? }),
        "glob_pattern" => json!({ "type": kind, "pattern": string(&path["pattern"])? }),
        "special" => json!({ "type": kind, "value": special(&path["value"])? }),
        _ => return None,
    };
    Some(json!({ "access": access, "path": path }))
}

fn special(value: &Value) -> Option<Value> {
    let kind = value["kind"].as_str()?;
    let mut known = json!({ "kind": kind });
    match kind {
        "root" | "minimal" | "tmpdir" | "slash_tmp" => return Some(known),
        "project_roots" => {}
        "unknown" => known["path"] = string(&value["path"])?,
        _ => return None,
    }
    if let Some(subpath) = value.get("subpath") {
        known["subpath"] = or_null(subpath, string)?;
    }
    Some(known)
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

/// `permissionsResponseFromDecision`. `wanted`: only what the card named
/// ([`known_permissions`]).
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
