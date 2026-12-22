//! Version 2 of the protocol, read and written as version 1, so that everything
//! above this file knows one shape (upstream does the same in `effect-acp`,
//! `client.ts`). What version 2 does differently with a prompt, which it only
//! acknowledges and ends with a `state_update`, is `runtime.rs`'s part.

use serde_json::{Map, Value, json};

use crate::js::{Object, object};

/// Whether the agent answered `initialize` as version 2 does. Its version number
/// does not say: some agents of version 1 report 2.
pub(crate) fn greeted(answer: &Value) -> bool {
    answer.get("info").is_some()
}

fn copy(from: &Object, to: &mut Object, key: &str, name: &str) {
    if let Some(value) = from.get(key) {
        to.insert(name.to_owned(), value.clone());
    }
}

/// The answer to `initialize`, as version 1 words it.
pub(crate) fn initialized(answer: &Value) -> Value {
    let capabilities = &answer["capabilities"];
    let session = &capabilities["session"];
    let has = |of: &Value, key: &str| !of[key].is_null();
    let prompt = &session["prompt"];
    let mcp = &session["mcp"];
    let methods = answer["authMethods"].as_array();
    let mut agent = json!({
        "loadSession": !session.is_null(),
        "promptCapabilities": {
            "image": has(prompt, "image"),
            "audio": has(prompt, "audio"),
            "embeddedContext": has(prompt, "embeddedContext"),
        },
        "mcpCapabilities": {
            "stdio": has(mcp, "stdio"), "http": has(mcp, "http"), "acp": has(mcp, "acp"),
        },
    });
    if !session.is_null() {
        let mut offered = json!({"list": {}, "resume": {}, "close": {}});
        for key in ["delete", "fork", "additionalDirectories"] {
            if has(session, key) {
                offered[key] = json!({});
            }
        }
        agent["sessionCapabilities"] = offered;
    }
    if has(capabilities, "providers") {
        agent["providers"] = json!({});
    }
    if methods.is_some_and(|methods| !methods.is_empty()) {
        agent["auth"] = json!({"logout": {}});
    }
    let mut read = json!({
        "protocolVersion": answer["protocolVersion"],
        "agentInfo": answer["info"],
        "agentCapabilities": agent,
    });
    if let Some(methods) = methods {
        read["authMethods"] = methods.iter().filter_map(auth_method).collect();
    }
    if let Some(meta) = answer.get("_meta") {
        read["_meta"] = meta.clone();
    }
    read
}

fn auth_method(method: &Value) -> Option<Value> {
    let method = method.as_object()?;
    let mut read = Object::new();
    copy(method, &mut read, "methodId", "id");
    for key in ["name", "description", "_meta"] {
        copy(method, &mut read, key, key);
    }
    let kind = method.get("type").and_then(Value::as_str)?;
    match kind {
        "agent" => {}
        "env_var" => {
            let variables = method.get("vars").and_then(Value::as_array)?;
            let variables: Option<Vec<Value>> = variables
                .iter()
                .map(|variable| {
                    let mut read = json!({"name": variable["name"].as_str()?});
                    if variable["label"].is_string() {
                        read["label"] = variable["label"].clone();
                    }
                    Some(read)
                })
                .collect();
            read.insert("vars".to_owned(), Value::Array(variables?));
            if method.get("link").is_some_and(Value::is_string) {
                copy(method, &mut read, "link", "link");
            }
        }
        "terminal" => {
            if let Some(args) = method.get("args").and_then(Value::as_array) {
                let args: Vec<&Value> = args.iter().filter(|arg| arg.is_string()).collect();
                read.insert("args".to_owned(), json!(args));
            }
            if let Some(env) = method.get("env").and_then(Value::as_array) {
                let env: Map<String, Value> = env
                    .iter()
                    .filter_map(|variable| {
                        let name = variable["name"].as_str()?;
                        Some((name.to_owned(), variable["value"].clone()))
                    })
                    .collect();
                read.insert("env".to_owned(), Value::Object(env));
            }
        }
        _ => return None,
    }
    read.insert("type".to_owned(), json!(kind));
    Some(Value::Object(read))
}

/// A request of version 1, as version 2 names and words it.
pub(crate) fn request(method: &str, mut params: Value) -> (&str, Value) {
    if let Some(servers) = params.get_mut("mcpServers").and_then(Value::as_array_mut) {
        for server in servers.iter_mut().filter_map(Value::as_object_mut) {
            server.entry("type").or_insert_with(|| json!("stdio"));
        }
    }
    let method = match method {
        "authenticate" => "auth/login",
        "logout" => "auth/logout",
        // Version 2 has one way back into a session, which can repeat it.
        "session/load" => {
            params["replayFrom"] = json!({"type": "start"});
            "session/resume"
        }
        "session/set_config_option" => {
            if params["type"] != "boolean" {
                params["type"] = json!("id");
            }
            method
        }
        method => method,
    };
    (method, params)
}

/// The answer to a request, as version 1 words it. `method` is version 1's.
pub(crate) fn answer(method: &str, mut answer: Value) -> Value {
    let setup = matches!(
        method,
        "session/new" | "session/load" | "session/resume" | "session/fork"
    );
    if setup || method == "session/set_config_option" {
        if let Some(options) = answer.get_mut("configOptions") {
            config_options(options);
        } else if method == "session/set_config_option" {
            answer["configOptions"] = json!([]);
        }
    }
    answer
}

/// Booleans and selects, with `configId` under the name `id`.
fn config_options(options: &mut Value) {
    let Some(options) = options.as_array_mut() else {
        return;
    };
    options.retain(|option| matches!(option["type"].as_str(), Some("boolean" | "select")));
    for option in options.iter_mut().filter_map(Value::as_object_mut) {
        if let Some(id) = option.remove("configId") {
            option.insert("id".to_owned(), id);
        }
    }
}

/// Puts the parameters of a `session/update` into the shape of version 1.
pub(crate) fn update(params: &mut Object) {
    let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
        return;
    };
    match update.get("sessionUpdate").and_then(Value::as_str) {
        Some("config_option_update") => {
            if let Some(options) = update.get_mut("configOptions") {
                config_options(options);
            }
        }
        Some("available_commands_update") => {
            let commands = update.get_mut("availableCommands");
            let commands = commands.and_then(Value::as_array_mut).into_iter().flatten();
            for command in commands.filter_map(Value::as_object_mut) {
                if object(command.get("input"))
                    .is_none_or(|input| input.get("type") != Some(&json!("text")))
                {
                    command.insert("input".to_owned(), Value::Null);
                }
            }
        }
        _ => {}
    }
}

/// `session/request_permission`: version 2 names what it asks about in
/// `subject`; `request` stands in for a missing tool call id.
pub(crate) fn permission(params: &mut Object, request: &Value) {
    if params.contains_key("toolCall") {
        return;
    }
    let subject = params.get("subject").cloned().unwrap_or(Value::Null);
    let call = if subject["type"] == "tool_call" && subject["toolCall"].is_object() {
        subject["toolCall"].clone()
    } else {
        let command = subject["type"] == "command";
        let named = command.then(|| subject["toolCallId"].as_str()).flatten();
        let request = request.as_str().map(str::to_owned);
        json!({
            "toolCallId": named.map(str::to_owned).or(request).unwrap_or_default(),
            "title": params.get("title"),
            "kind": if command { "execute" } else { "other" },
        })
    };
    params.insert("toolCall".to_owned(), call);
}
