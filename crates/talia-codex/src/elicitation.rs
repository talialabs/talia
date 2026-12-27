//! What an MCP server asks a person (`CodexMcpElicitation.ts`), which is also
//! how Codex asks whether a tool of one may run. The card has buttons and no
//! fields: a form is answered from what the button means and from its own
//! defaults, and one that needs more is cancelled.

use serde_json::{Map, Value, json};
use talia_agent_names::{STORED_DIRECT_SERVER, STORED_SERVER};
use talia_model::ProviderApprovalDecision as Decision;
use talia_prims::js;

use crate::adapter::DRIVER;

/// Whether a server has a name of the app's own MCP servers, one of now or one
/// of the wire, which they keep beside a server of the user's with the new one.
pub(crate) fn is_own(server: &str) -> bool {
    let stored = talia_agent_names::stored_server(server);
    [STORED_SERVER, STORED_DIRECT_SERVER].contains(&stored)
}

fn is_text(value: Option<&Value>) -> bool {
    value.is_none_or(|value| value.is_null() || value.is_string())
}

fn is_texts(value: Option<&Value>) -> bool {
    value.is_none_or(|value| {
        value.is_null() || { value.as_array() }.is_some_and(|all| all.iter().all(Value::is_string))
    })
}

fn is_option(option: &Value) -> bool {
    option["const"].is_string() && is_text(option.get("title"))
}

fn is_field(field: &Value) -> bool {
    field.is_object()
        && { ["type", "title", "description"].iter() }.all(|key| is_text(field.get(*key)))
        && is_texts(field.get("enum"))
        && is_texts(field.get("enumNames"))
        && field.get("oneOf").is_none_or(|options| {
            options.is_null() || { options.as_array() }.is_some_and(|all| all.iter().all(is_option))
        })
}

/// The question as upstream reads it: the first of the protocol's kinds of a
/// choice has no names for its values, so the names of the older kind are lost.
pub(crate) fn read(mut params: Value) -> Value {
    let fields = params["requestedSchema"]["properties"].as_object_mut();
    for field in fields.into_iter().flat_map(Map::values_mut) {
        if let Some(field) = field.as_object_mut() {
            field.shift_remove("enumNames");
        }
    }
    params
}

/// `mcpElicitationFormFields`: the form, unless it is none the app knows.
fn form(params: &Value) -> Option<&Map<String, Value>> {
    let form = params["requestedSchema"].as_object()?;
    let known = params["mode"] != "url"
        && is_texts(form.get("required"))
        && form.get("properties").is_none_or(|fields| {
            { fields.as_object() }.is_some_and(|fields| fields.values().all(is_field))
        });
    known.then_some(form)
}

fn fields(form: Option<&Map<String, Value>>) -> impl Iterator<Item = (&String, &Value)> {
    let fields = form.and_then(|form| form.get("properties")?.as_object());
    fields.into_iter().flatten()
}

fn required(form: Option<&Map<String, Value>>) -> impl Iterator<Item = &str> {
    let keys = form.and_then(|form| form.get("required")?.as_array());
    keys.into_iter().flatten().filter_map(Value::as_str)
}

/// `mcpElicitationPersistenceDecision`: for how long a word says yes.
fn lasting(text: &str) -> Option<Decision> {
    let text = js::to_lower_case(text);
    let has = |word: &str| text.contains(word);
    if has("session") {
        Some(Decision::AcceptForSession)
    } else if ["always", "permanent", "forever", "persistent"]
        .into_iter()
        .any(has)
    {
        Some(Decision::AcceptAlways)
    } else {
        None
    }
}

/// `mcpElicitationFieldOptions`: values and labels.
fn options(field: &Value) -> Vec<(&str, Option<&str>)> {
    if let Some(options) = field["oneOf"].as_array() {
        let options = options.iter();
        return options
            .filter_map(|option| Some((option["const"].as_str()?, option["title"].as_str())))
            .collect();
    }
    let values = field["enum"].as_array().into_iter().flatten().enumerate();
    values
        .filter_map(|(index, value)| Some((value.as_str()?, field["enumNames"][index].as_str())))
        .collect()
}

/// `isMcpElicitationPersistenceField`, of a checkbox.
fn is_lasting_box(key: &str, field: &Value) -> bool {
    let says = |text: &str| lasting(text).is_some();
    field["type"] == "boolean"
        && (says(key)
            || js::to_lower_case(key) == "persist"
            || says(field["title"].as_str().unwrap_or_default())
            || says(field["description"].as_str().unwrap_or_default()))
}

/// `toMcpElicitationResponse`.
pub(crate) fn response(params: &Value, decision: Decision) -> Value {
    let persist = match decision {
        Decision::Decline | Decision::Cancel => return json!({ "action": decision }),
        Decision::AcceptForSession => Some("session"),
        Decision::AcceptAlways => Some("always"),
        Decision::Accept => None,
    };
    // `decline` reads as the user's refusal, and Codex's browser plugin keeps
    // it for the whole thread; `cancel` leaves nothing behind.
    if params["mode"] == "url" {
        return json!({ "action": "cancel" });
    }
    regex!(
        ONCE,
        r"(?i-u)^(?:once|accept|approve|allow)(?:[_\s-]*(?:once(?:[_\s-]*only)?|this[_\s-]*time))?$"
    );
    let form = form(params);
    let mut content = Map::new();
    for (key, field) in fields(form) {
        let options = options(field);
        let chosen = options.into_iter().map(|(value, _)| value).find(|value| {
            let lasts = lasting(value);
            match persist {
                Some(_) => lasts == Some(decision),
                None => lasts.is_none() && ONCE.is_match(js::trim(value)),
            }
        });
        if let Some(value) = chosen {
            content.insert(key.clone(), json!(value));
        } else if is_lasting_box(key, field) {
            content.insert(key.clone(), json!(decision == Decision::AcceptAlways));
        } else if !field["default"].is_null() {
            content.insert(key.clone(), field["default"].clone());
        }
    }
    if required(form).any(|key| !content.contains_key(key)) {
        return json!({ "action": "cancel" });
    }
    let mut answer = json!({});
    if let Some(persist) = persist {
        answer["_meta"] = json!({ "persist": persist });
    }
    answer["action"] = json!("accept");
    if form.is_some() {
        answer["content"] = Value::Object(content);
    }
    answer
}

pub(crate) fn is_accepted(answer: &Value) -> bool {
    answer["action"] == "accept"
}

/// `McpElicitationMetadata`: what the card is described with, unless a value
/// is not of the kind it should be.
fn metadata(params: &Value) -> Option<&Map<String, Value>> {
    let metadata = params["_meta"].as_object()?;
    let names = [
        "app",
        "app_name",
        "appName",
        "connector_name",
        "connectorName",
    ];
    let group = |key: &str, names: [&str; 2]| {
        metadata.get(key).is_none_or(|group| {
            group.is_null()
                || group.is_object() && names.iter().all(|name| is_text(group.get(*name)))
        })
    };
    let persist = metadata.get("persist");
    let known = names.iter().all(|name| is_text(metadata.get(*name)))
        && { metadata.get("allowPersistentApproval") }
            .is_none_or(|value| value.is_null() || value.is_boolean())
        && (persist.is_some_and(Value::is_string) || is_texts(persist))
        && group("target", ["app", "name"])
        && group("tool_params", ["app", "app_name"]);
    known.then_some(metadata)
}

/// `describeMcpElicitation`: whose question it is, and the buttons.
pub(crate) fn describe(params: &Value) -> (String, Vec<Value>) {
    regex!(
        CHATGPT,
        r"(?i)^Allow ChatGPT to use ([^\n\r\u{2028}\u{2029}]+?)\?$"
    );
    let empty = Map::new();
    let metadata = metadata(params).unwrap_or(&empty);
    let text = |keys: &[&str]| {
        let mut value = metadata.get(keys[0])?;
        for key in &keys[1..] {
            value = value.get(*key)?;
        }
        value.as_str()
    };
    let asked = params["message"].as_str().unwrap_or_default();
    let named = || Some(CHATGPT.captures(asked)?.get(1)?.as_str());
    let app = text(&["app_name"])
        .or_else(|| text(&["appName"]))
        .or_else(|| text(&["app"]))
        .or_else(|| text(&["target", "app"]))
        .or_else(|| text(&["target", "name"]))
        .or_else(|| text(&["tool_params", "app_name"]))
        .or_else(|| text(&["tool_params", "app"]))
        .or_else(named)
        .or_else(|| text(&["connector_name"]))
        .or_else(|| text(&["connectorName"]))
        .unwrap_or_else(|| params["serverName"].as_str().unwrap_or_default());

    // What a longer yes is called; empty for the app's own words.
    let (mut session, mut always) = (None, None);
    let mut offer = |lasts: Option<Decision>, label: &str| match lasts {
        Some(Decision::AcceptForSession) => session = Some(label.to_owned()),
        Some(_) => always = Some(label.to_owned()),
        None => {}
    };
    let persist = metadata.get("persist");
    let several = persist.and_then(Value::as_array).into_iter().flatten();
    for value in persist.into_iter().chain(several).filter_map(Value::as_str) {
        offer(lasting(value), "");
    }
    if metadata.get("allowPersistentApproval") == Some(&Value::Bool(true)) {
        offer(Some(Decision::AcceptAlways), "");
    }
    for (key, field) in fields(form(params)) {
        for (value, label) in options(field) {
            offer(lasting(value), label.unwrap_or_default());
        }
        if is_lasting_box(key, field) {
            let title = field["title"].as_str().unwrap_or_default();
            offer(Some(Decision::AcceptAlways), title);
        }
    }

    let button = |decision: Decision, label: &str| json!({ "decision": decision, "label": label });
    let mut buttons = vec![
        button(Decision::Cancel, "Cancel"),
        button(Decision::Decline, "Decline"),
    ];
    for (decision, label, own) in [
        (
            Decision::AcceptForSession,
            session,
            "Always allow this session",
        ),
        (Decision::AcceptAlways, always, "Always allow"),
    ] {
        if let Some(label) = label.filter(|_| is_accepted(&response(params, decision))) {
            let label = Some(label).filter(|label| !label.is_empty());
            buttons.push(button(decision, label.as_deref().unwrap_or(own)));
        }
    }
    buttons.push(button(Decision::Accept, "Approve"));
    (app.to_owned(), buttons)
}

/// `persistableCodexMcpTool`: the tool Codex asks about, when a yes to it can
/// be kept.
pub(crate) fn lasting_tool(params: &Value) -> Option<&str> {
    regex!(TOOL, r"^[a-zA-Z0-9_-]{1,128}$");
    let metadata = &params["_meta"];
    let persist = metadata["persist"].as_array()?;
    let form = form(params)?;
    let tool = metadata["tool_name"].as_str()?;
    let is_plain = fields(Some(form)).next().is_none() && required(Some(form)).next().is_none();
    let lasts = persist.iter().all(Value::is_string) && persist.iter().any(|it| it == "always");
    (metadata["codex_approval_kind"] == "mcp_tool_call"
        && TOOL.is_match(tool)
        && !tool.ends_with('\n')
        && lasts
        && is_plain)
        .then_some(tool)
}

/// The buttons of the app: a lasting yes to one of its own tools counts for the
/// project, and is offered only when it can be kept.
pub(crate) fn buttons(options: Vec<Value>, server: &str, keeps: bool) -> Vec<Value> {
    let always = json!(Decision::AcceptAlways);
    let options = options.into_iter().filter_map(|mut option| {
        if option["decision"] != always || !is_own(server) {
            return Some(option);
        }
        option["label"] = json!("Always allow in this project");
        option["scope"] = json!("project");
        keeps.then_some(option)
    });
    options.collect()
}

/// The id the request has with Codex.
pub(crate) fn native_id(params: &Value) -> String {
    if params["mode"] == "url" {
        return params["elicitationId"]
            .as_str()
            .unwrap_or(DRIVER)
            .to_owned();
    }
    // It becomes part of what is stored.
    let server = params["serverName"].as_str().unwrap_or_default();
    format!(
        "mcp-elicitation:{}",
        talia_agent_names::stored_server(server)
    )
}
