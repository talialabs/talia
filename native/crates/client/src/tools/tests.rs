//! Against what the web app's own code makes of the same (`tests/upstream/tools.mjs`), and what is
//! the native app's own.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!("../../tests/upstream/expected/tools.json"))
        .expect("the expectations")
}

fn cases<'a>(all: &'a Value, key: &str) -> &'a [Value] {
    let cases = all[key].as_array().expect("cases");
    assert!(!cases.is_empty());
    cases
}

/// The web app's words with this app's name in them.
fn ours(words: &Value) -> String {
    text(words).replace("T3 Code", "talia")
}

/// The web app's draft, as this app's form.
fn draft(draft: &Value) -> Form {
    let oauth = &draft["oauth"];
    Form {
        name: text(&draft["name"]),
        kind: if draft["kind"] == "http" {
            Kind::Url
        } else {
            Kind::Command
        },
        command: text(&draft["command"]),
        args: text(&draft["args"]),
        saved_args: draft.get("savedArgs").map(strings),
        url: text(&draft["url"]),
        variables: list(&draft["variables"])
            .iter()
            .map(|one| Variable {
                name: text(&one["name"]),
                value: text(&one["value"]),
                sensitive: one["sensitive"] == json!(true),
                saved_as: one["savedAs"].as_str().map(str::to_owned),
                retype: false,
            })
            .collect(),
        manual: oauth["manual"] == json!(true),
        client_id: text(&oauth["clientId"]),
        client_secret: text(&oauth["clientSecret"]),
        secret_saved: oauth["secretSaved"] == json!(true),
        retype_secret: false,
        issuer: text(&oauth["issuer"]),
        token_endpoint: text(&oauth["tokenEndpoint"]),
    }
}

fn in_web_words(problem: Problem, form: &Form) -> Value {
    let at = |at: usize| json!(at);
    match problem {
        Problem::Name { taken } => {
            json!({"field": "name", "reason": if taken { "taken" } else { "invalid" }})
        }
        Problem::Command => json!({"field": "command", "reason": "missing"}),
        Problem::Url { missing } => {
            json!({"field": "url", "reason": if missing { "missing" } else { "invalid" }})
        }
        Problem::ClientId => json!({"field": "clientId", "reason": "missing"}),
        Problem::ClientSecret => json!({"field": "clientSecret", "of": form.name}),
        Problem::Issuer => json!({"field": "issuer", "reason": "invalid"}),
        Problem::TokenEndpoint => json!({"field": "tokenEndpoint", "reason": "invalid"}),
        Problem::VariableName { at: row, duplicate } => json!({"field": "variable",
            "id": at(row), "reason": if duplicate { "duplicate" } else { "name" }}),
        Problem::VariableValue { at: row } => {
            json!({"field": "variable", "id": at(row), "reason": "value"})
        }
    }
}

#[test]
fn a_draft_is_stopped_and_saved_as_the_web_app_does() {
    let all = expected();
    let taken = BTreeSet::from(["taken".to_owned()]);
    for case in cases(&all, "drafts") {
        let form = draft(&case["draft"]);
        let found = problem(&form, &taken).map(|one| in_web_words(one, &form));
        assert_eq!(found.unwrap_or(Value::Null), case["problem"], "{case}");
        if case["problem"].is_null() {
            let enabled = case["enabled"] == json!(true);
            assert_eq!(config(&form, enabled), case["config"], "{case}");
        }
    }
}

#[test]
fn a_saved_server_opens_as_in_the_web_app() {
    let all = expected();
    for case in cases(&all, "opened") {
        let form = form("saved", Some(&case["transport"]));
        let web = draft(&case["draft"]);
        assert_eq!(form.command, web.command, "{case}");
        assert_eq!(form.args, web.args, "{case}");
        assert_eq!(form.url, web.url, "{case}");
        assert_eq!(form.manual, web.manual, "{case}");
        assert_eq!(form.client_id, web.client_id, "{case}");
        assert_eq!(form.secret_saved, web.secret_saved, "{case}");
        assert_eq!(form.client_secret, web.client_secret, "{case}");
        let variables = |form: &Form| -> Vec<_> {
            (form.variables.iter())
                .map(|one| {
                    let saved = one.saved_as.clone();
                    (one.name.clone(), one.value.clone(), one.sensitive, saved)
                })
                .collect()
        };
        assert_eq!(variables(&form), variables(&web), "{case}");
        // Saved again untouched, it is what it was: the secrets stay where they are.
        assert_eq!(
            config(&form, true)["transport"],
            case["transport"],
            "{case}"
        );
    }
}

#[test]
fn a_taken_name_gets_a_number() {
    let all = expected();
    for case in cases(&all, "names") {
        let taken: BTreeSet<String> = strings(&case["taken"]).into_iter().collect();
        assert_eq!(
            json!(suggest_name(&text(&case["name"]), &taken)),
            case["suggested"],
            "{case}"
        );
    }
}

#[test]
fn the_agents_servers_read_as_in_the_web_app() {
    let all = expected();
    let agents = &all["agents"];
    let configs = agents["configs"].as_object().expect("configs");
    let servers = found(agents);
    let added: Vec<bool> = servers.iter().map(|one| in_talia(one, configs)).collect();
    assert_eq!(json!(added), agents["added"]);
    let mut sorted = servers.clone();
    sort_found(&mut sorted, configs);
    let order: Vec<usize> = (sorted.iter())
        .filter_map(|one| servers.iter().position(|other| other == one))
        .collect();
    assert_eq!(json!(order), agents["sorted"]);
    for case in cases(&all, "sources") {
        let sources = &found(&json!({"servers": [{"sources": case["sources"]}]}))[0].sources;
        assert_eq!(json!(from_short(sources)), case["short"], "{case}");
        assert_eq!(json!(from_long(sources)), case["long"], "{case}");
    }
    for case in cases(&all, "off") {
        assert_eq!(
            json!(agent_server_off(&case["settings"], "a")),
            case["off"],
            "{case}"
        );
    }
}

#[test]
fn the_list_is_grouped_and_noted_as_in_the_web_app() {
    let all = expected();
    let headed = json!({"transport": {"type": "http", "url": "https://mcp.example.com",
        "headers": [{"name": "X", "value": "1", "sensitive": false}]}});
    let files = all["agents"]["configs"]["files"].clone();
    let servers = listed(&json!({"servers": all["list"]}));
    for (server, wanted) in servers.iter().zip(cases(&all, "notes")) {
        for (config, wanted) in [None, Some(&headed), Some(&files)]
            .into_iter()
            .zip(wanted.as_array().expect("notes"))
        {
            let found = note(server, config);
            assert_eq!(found.is_none(), wanted.is_null(), "{server:?} {config:?}");
            let Some(found) = found else { continue };
            assert_eq!(found.label, ours(&wanted["label"]), "{server:?}");
            assert_eq!(found.detail, ours(&wanted["detail"]), "{server:?}");
            let tone = match found.tone {
                Tone::Ready => "ready",
                Tone::Muted => "muted",
                Tone::Warning => "warning",
                Tone::Error => "error",
            };
            assert_eq!(json!(tone), wanted["tone"], "{server:?}");
        }
    }
    for case in cases(&all, "views") {
        let servers = listed(case);
        let (groups, headings) = grouped(&servers);
        assert_eq!(json!(headings), case["headings"]);
        let groups: Vec<Value> = (groups.iter())
            .map(|(group, servers)| {
                let names: Vec<&str> = servers.iter().map(|one| one.name.as_str()).collect();
                json!({"heading": group.heading(), "names": names})
            })
            .collect();
        assert_eq!(json!(groups), case["groups"]);
        // The web app sends the user to Labs, which this app has no page of.
        let wanted = (case["off"].as_str()).map(|words| words.replace("on in Labs to", "on to"));
        assert_eq!(gateway_off(false, &servers).map(str::to_owned), wanted);
        assert_eq!(gateway_off(true, &servers), None);
    }
}

fn typed(value: &str) -> Variable {
    Variable {
        name: "API_KEY".to_owned(),
        value: value.to_owned(),
        ..Variable::default()
    }
}

#[test]
fn a_secret_whose_save_failed_is_asked_for_again() {
    let mut form = Form {
        name: "files".to_owned(),
        command: "run".to_owned(),
        variables: vec![typed("")],
        ..Form::default()
    };
    form.variables[0].retype = true;
    assert_eq!(
        problem(&form, &BTreeSet::new()),
        Some(Problem::VariableValue { at: 0 })
    );
    let form = Form {
        name: "tracker".to_owned(),
        kind: Kind::Url,
        url: "https://mcp.example.com".to_owned(),
        manual: true,
        client_id: "c".to_owned(),
        retype_secret: true,
        ..Form::default()
    };
    assert_eq!(
        problem(&form, &BTreeSet::new()),
        Some(Problem::ClientSecret)
    );
}

#[test]
fn a_typed_value_is_in_no_text() {
    let form = Form {
        variables: vec![typed("lamp-oil-7")],
        client_secret: "wick-9".to_owned(),
        ..Form::default()
    };
    let said = "Refused lamp-oil-7 and wick-9 and lamp-oil-7.";
    assert_eq!(without_secrets(said, &form), "Refused ••• and ••• and •••.");

    let config = config(&form, true);
    let call = save("files", &config);
    let written = format!("{call:?}");
    assert!(!written.contains("lamp-oil-7"), "{written}");
    assert!(written.contains("[redacted]"));
    let callback = sign_in_complete("tracker", "http://127.0.0.1/cb?code=once-1");
    assert!(!format!("{callback:?}").contains("once-1"));
}

#[test]
fn what_is_sent_for_each_change() {
    let config = json!({"enabled": false, "transport": {"type": "http", "url": "https://x.test",
        "headers": [{"name": "A", "value": "", "sensitive": true, "valueRedacted": true}]}});
    let call = switch("tracker", &config, true);
    assert_eq!(call.method, "server.updateSettings");
    assert!(!call.asks_again(), "a change is never sent twice");
    let mut on = config.clone();
    on["enabled"] = true.into();
    assert_eq!(
        call.payload,
        json!({"patch": {"mcpServers": {"tracker": on}}})
    );
    assert_eq!(
        remove("tracker").payload,
        json!({"patch": {"mcpServers": {"tracker": null}}})
    );
    assert_eq!(
        switch_agent("docs", true).payload,
        json!({"patch": {"setAgentMcpServerOff": {"name": "docs", "off": false}}})
    );
    assert_eq!(
        sign_out("tracker", true).payload,
        json!({"server": "tracker", "removingFrom": null})
    );
    assert_eq!(
        sign_out("tracker", false).payload,
        json!({"server": "tracker"})
    );
}

#[test]
fn the_shown_command_keeps_each_argument_apart() {
    let mut form = super::form("", None);
    form.command = "python3".to_owned();
    form.args = "--title\nNorth lamp\nit's".to_owned();
    assert_eq!(
        super::command_line(&form).as_deref(),
        Some(r"python3 --title 'North lamp' 'it'\''s'")
    );
}
