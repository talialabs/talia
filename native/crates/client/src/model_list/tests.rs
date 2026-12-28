use super::*;
use crate::model_search::{Searchable, rank};

/// What the web app's own code answered (`tests/upstream/model_list.mjs`).
fn web() -> Value {
    let kept = include_str!("../../tests/upstream/expected/model_list.json");
    serde_json::from_str(kept).expect("json")
}

#[test]
fn the_search_orders_as_the_web_apps() {
    let web = web();
    let models = web["models"].as_array().expect("models");
    for search in web["searches"].as_array().expect("searches") {
        let query = search["query"].as_str().expect("a query");
        let numbered: Vec<(usize, &Value)> = models.iter().enumerate().collect();
        let found = rank(numbered, query, |(_, model)| Searchable {
            driver: model["driverKind"].as_str().unwrap_or_default(),
            provider: model["providerDisplayName"].as_str().unwrap_or_default(),
            name: model["name"].as_str().unwrap_or_default(),
            slug: model["slug"].as_str().unwrap_or_default(),
            short: model["shortName"].as_str(),
            backend: model["subProvider"].as_str(),
            favourite: model["isFavorite"] == true,
        });
        let found: Vec<usize> = found.into_iter().map(|(at, _)| at).collect();
        assert_eq!(json!(found), search["found"], "{query:?}");
    }
}

#[test]
fn letters_and_readiness_are_the_web_apps() {
    let web = web();
    for one in web["initials"].as_array().expect("names") {
        let name = one["name"].as_str().expect("a name");
        assert_eq!(
            one["initials"],
            letters::initials(name).as_str(),
            "{name:?}"
        );
    }
    for team in web["teams"].as_array().expect("teams") {
        let entries = team["entries"].as_array().expect("accounts");
        let siblings: Vec<letters::Sibling> = entries
            .iter()
            .map(|one| letters::Sibling {
                driver: one["driverKind"].as_str().unwrap_or_default(),
                agent: one["acpRegistryAgentId"].as_str(),
                enabled: one["enabled"] == true,
                name: one["displayName"].as_str().unwrap_or_default(),
            })
            .collect();
        let told: Vec<String> = (0..siblings.len())
            .map(|at| letters::told(&siblings, at))
            .collect();
        assert_eq!(json!(told), team["letters"], "{entries:?}");
    }
    for one in web["ready"].as_array().expect("states") {
        let mut state = one["state"].clone();
        let available = state["isAvailable"] == true;
        state["availability"] = if available {
            "available"
        } else {
            "unavailable"
        }
        .into();
        assert_eq!(one["ready"], ready(&state), "{state}");
    }
}

fn model(slug: &str, name: &str) -> Value {
    json!({"slug": slug, "name": name, "isCustom": false})
}

fn config(settings: Value) -> Value {
    let mut old = model("claude-opus-4-1", "Claude Opus 4.1");
    old["isLegacy"] = true.into();
    let mut new = model("claude-sonnet-5-5", "Claude Sonnet 5.5");
    new["badge"] = "new".into();
    json!({"settings": settings, "providers": [
        {"instanceId": "claude_work", "driver": "claudeAgent", "displayName": "Claude",
         "enabled": true, "status": "ready", "models": [model("claude-opus-5-5", "Claude Opus 5.5")]},
        {"instanceId": "pi", "driver": "pi", "enabled": true, "status": "ready",
         "subProviders": [{"name": "Near"}, {"name": "Far", "unavailableReason": "No key"}],
         "models": [
            {"slug": "a", "name": "Near: A", "subProvider": "Near"},
            {"slug": "b", "name": "B", "subProvider": "Far"}]},
        {"instanceId": "claudeAgent", "driver": "claudeAgent", "displayName": "Claude",
         "enabled": true, "status": "ready",
         "models": [model("claude-opus-5-5", "Claude Opus 5.5"), new, old]},
        {"instanceId": "codex", "driver": "codex", "enabled": true, "status": "error",
         "message": "Not signed in.", "models": [model("gpt-6-codex", "GPT-6 Codex")]},
        {"instanceId": "grok", "driver": "grok", "enabled": false, "models": []}
    ]})
}

const CHOSEN: (&str, &str) = ("claudeAgent", "claude-opus-5-5");

/// Each line in a word or two.
fn shown(lines: &[Line<'_>]) -> Vec<String> {
    let one = |line: &Line<'_>| match line {
        Line::Model {
            entry,
            model,
            favourite,
        } => {
            let star = if *favourite { "*" } else { "" };
            format!("{}/{}{star}", entry.instance, model.slug)
        }
        Line::Backend {
            name, models, open, ..
        } => format!("[{name} {models} {open}]"),
        Line::Older { open, .. } => format!("[older {open}]"),
        Line::Any { words } => format!("[{words}]"),
    };
    lines.iter().map(one).collect()
}

fn lines(list: &ModelList, tab: Option<&str>, chosen: (&str, &str)) -> Vec<String> {
    shown(&list.lines(tab, "", chosen, &list.opened(chosen)))
}

#[test]
fn providers_stand_by_driver_with_their_state() {
    let list = ModelList::read(&config(json!({})));
    let rail: Vec<&str> = list.providers().map(|one| one.instance.as_str()).collect();
    assert_eq!(rail, ["claudeAgent", "claude_work", "pi", "codex"]);
    let work = list.provider("claude_work").expect("there");
    assert_eq!(work.name, "Claude Work");
    assert_eq!(work.initials.as_deref(), Some("CW"));
    let codex = list.provider("codex").expect("there");
    assert!(!codex.ready);
    assert_eq!(codex.tip, "Codex: Unavailable. Not signed in.");
    assert_eq!(codex.initials, None);
    assert!(lines(&list, Some("codex"), CHOSEN).is_empty());
}

#[test]
fn two_accounts_with_the_same_two_letters_get_others_on_the_button_and_the_rail() {
    let account = |instance: &str, name: &str| {
        json!({"instanceId": instance, "driver": "claudeAgent", "displayName": name,
            "enabled": true, "models": []})
    };
    let list = ModelList::read(&json!({"providers": [
        account("claudeAgent", "Team Harness Owl"),
        account("claude_other", "Team Harness Ant"),
    ]}));
    let both = |instance: &str| {
        let one = list.provider(instance).expect("there");
        (one.initials.clone(), one.letters.clone())
    };
    // The thread list keeps the plain two, as the web app's row does.
    assert_eq!(both("claudeAgent"), (Some("TH".into()), Some("OW".into())));
    assert_eq!(both("claude_other"), (Some("TH".into()), Some("AN".into())));
}

#[test]
fn favourites_stand_first_and_older_models_are_put_away() {
    let list = ModelList::read(&config(json!({})));
    assert_eq!(list.first_tab(CHOSEN).as_deref(), Some("claudeAgent"));
    assert_eq!(
        lines(&list, Some("claudeAgent"), CHOSEN),
        [
            "claudeAgent/claude-opus-5-5",
            "claudeAgent/claude-sonnet-5-5",
            "[older false]"
        ]
    );
    // The chosen model is an older one: they are shown.
    let chosen = ("claudeAgent", "claude-opus-4-1");
    assert_eq!(lines(&list, Some("claudeAgent"), chosen).len(), 4);

    let favorites = json!({"favorites": [
        {"provider": "claudeAgent", "model": "claude-opus-4-1"},
        {"provider": "claude_work", "model": "claude-opus-5-5"},
        {"provider": "codex", "model": "gpt-6-codex"},
    ]});
    let list = ModelList::read(&config(favorites));
    assert_eq!(list.first_tab(CHOSEN), None);
    // Codex cannot be picked from now.
    assert_eq!(
        lines(&list, None, CHOSEN),
        [
            "claudeAgent/claude-opus-4-1*",
            "claude_work/claude-opus-5-5*"
        ]
    );
    assert_eq!(
        lines(&list, Some("claudeAgent"), CHOSEN),
        [
            "claudeAgent/claude-opus-4-1*",
            "claudeAgent/claude-opus-5-5",
            "claudeAgent/claude-sonnet-5-5"
        ]
    );
}

#[test]
fn hidden_models_and_the_users_order_are_followed() {
    let preferences = json!({"providerModelPreferences": {"claudeAgent": {
        "hiddenModels": ["claude-opus-5-5"],
        "modelOrder": ["claude-sonnet-5-5"]}}});
    let list = ModelList::read(&config(preferences));
    assert_eq!(
        lines(&list, Some("claudeAgent"), CHOSEN),
        ["claudeAgent/claude-sonnet-5-5", "[older false]"]
    );
}

#[test]
fn backends_head_their_models_and_the_chosen_ones_is_open() {
    let list = ModelList::read(&config(json!({})));
    assert_eq!(
        lines(&list, Some("pi"), CHOSEN),
        ["[Near 1 false]", "[Far 1 false]"]
    );
    assert_eq!(
        lines(&list, Some("pi"), ("pi", "a")),
        ["[Near 1 true]", "pi/a", "[Far 1 false]"]
    );
    // What the provider lost is still there while it is the chosen one.
    let gone = ("pi", "gone");
    assert_eq!(
        lines(&list, Some("pi"), gone),
        ["pi/gone", "[Near 1 false]", "[Far 1 false]"]
    );
    assert_eq!(list.first_tab(gone).as_deref(), Some("pi"));
}

#[test]
fn a_search_goes_through_all_that_can_be_picked() {
    let list = ModelList::read(&config(json!({})));
    let found = |query| shown(&list.lines(Some("pi"), query, CHOSEN, &HashSet::new()));
    // Three letters: the model they name is first, what they are only scattered in follows.
    assert_eq!(found("son")[0], "claudeAgent/claude-sonnet-5-5");
    assert_eq!(
        found("opus 5")[..2],
        ["claudeAgent/claude-opus-5-5", "claude_work/claude-opus-5-5"]
    );
    assert_eq!(found("codex"), Vec::<String>::new());
    assert_eq!(found("near"), ["pi/a"]);
}

#[test]
fn a_mark_is_a_patch_of_the_settings() {
    assert_eq!(
        favourite("codex", "m", true),
        json!({"patch": {"setModelFavorites":
            [{"provider": "codex", "model": "m", "favorite": true}]}})
    );
}

#[test]
fn what_is_said_of_models_that_need_an_update_is_the_web_apps() {
    let web = web();
    let cases = web["notices"].as_array().expect("notices");
    assert!(cases.len() > 100);
    for case in cases {
        let provider = &case["provider"];
        let driver = provider["driver"].as_str().expect("a driver");
        let query = case["query"].as_str().expect("a query");
        let said = Updates::read(provider).notice(driver, query);
        let words = said.as_ref().map(|said| said.words.as_str());
        assert_eq!(json!(words), case["notice"], "{case}");
        let lags = said.is_some_and(|said| !said.settings);
        assert_eq!(json!(lags), case["lags"], "{case}");
    }
}

#[test]
fn setup_is_offered_where_the_server_can_do_it() {
    let mut config = config(json!({}));
    let codex = &mut config["providers"][3];
    codex["setup"] = json!({"canAuthenticate": true});
    codex["auth"] = json!({"status": "unauthenticated"});
    codex["message"] = Value::Null;
    let list = ModelList::read(&config);
    let offered = |instance: &str| list.provider(instance).and_then(|one| one.setup.clone());
    assert_eq!(
        offered("codex").as_deref(),
        Some("Open provider setup to sign in.")
    );
    assert_eq!(offered("claudeAgent"), None);
    assert_eq!(
        list.first_tab(("codex", "gpt-6-codex")).as_deref(),
        Some("codex")
    );
}
