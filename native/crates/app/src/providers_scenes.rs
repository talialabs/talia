//! Providers: several accounts, keys and variables, models, installing and updating: made-up data
//! for its pictures.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use talia_native_client::acp_registry::Agent;
use talia_native_client::text_generators::Model;
use talia_native_client::usage_sources::Kind;

use crate::app::App;
use crate::app::providers::{Scope, SourceAt, Text};
use crate::app::settings::Page;
use crate::app::text_generators::List;
use crate::scenes::Scene;
use crate::settings_scenes;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("providers-second", |app| second(app, false)),
    ("providers-second-dark", |app| second(app, true)),
    ("providers-add", |app| add(app, false, 0)),
    ("providers-add-dark", |app| add(app, true, 0)),
    ("providers-add-identity", |app| add(app, false, 1)),
    ("providers-add-identity-dark", |app| add(app, true, 1)),
    ("providers-add-config", |app| add(app, false, 2)),
    ("providers-add-config-dark", |app| add(app, true, 2)),
    ("providers-remove", |app| remove(app, false)),
    ("providers-remove-dark", |app| remove(app, true)),
    ("providers-sources", |app| sources(app, false)),
    ("providers-sources-dark", |app| sources(app, true)),
    ("providers-field-source", |app| field_source(app, false)),
    ("providers-field-source-dark", |app| field_source(app, true)),
    ("providers-add-registry", |app| registry(app, false, false)),
    ("providers-add-registry-dark", |app| {
        registry(app, true, false)
    }),
    ("providers-add-agent", |app| registry(app, false, true)),
    ("providers-add-agent-dark", |app| registry(app, true, true)),
    ("providers-agent", |app| agent(app, false, false)),
    ("providers-agent-dark", |app| agent(app, true, false)),
    ("providers-agent-local", |app| agent(app, false, true)),
    ("providers-agent-local-dark", |app| agent(app, true, true)),
    ("providers-models", |app| models(app, false)),
    ("providers-models-dark", |app| models(app, true)),
    ("providers-models-add", |app| adding(app, false)),
    ("providers-models-add-dark", |app| adding(app, true)),
    ("providers-model-edit", |app| editing(app, false)),
    ("providers-model-edit-dark", |app| editing(app, true)),
    ("generators", |app| generators(app, false)),
    ("generators-dark", |app| generators(app, true)),
    ("generators-add", |app| new_generator(app, false)),
    ("generators-add-dark", |app| new_generator(app, true)),
    ("generators-key-source", |app| key_source(app, false)),
    ("generators-key-source-dark", |app| key_source(app, true)),
    ("generators-use", |app| using(app, false)),
    ("generators-use-dark", |app| using(app, true)),
    ("generators-models", |app| listed(app, false)),
    ("generators-models-dark", |app| listed(app, true)),
    ("generators-remove", |app| removal(app, false)),
    ("generators-remove-dark", |app| removal(app, true)),
    ("usage-sources", |app| usage_sources(app, false)),
    ("usage-source-add", |app| usage_source(app, false)),
    ("usage-source-add-dark", |app| usage_source(app, true)),
    ("usage-source-remove", |app| usage_source_goes(app, false)),
    ("usage-source-remove-dark", |app| {
        usage_source_goes(app, true)
    }),
];

const HUB: &str = "cliproxy-lamp.example.net-8318";

/// A hub and an endpoint whose quota is shown beside the providers.
fn usage_sources(app: &mut App, dark: bool) {
    settings_scenes::page(app, dark, Page::Providers);
    let mut config = config();
    config["settings"]["usageLimitSources"] = json!({
        HUB: {"kind": "cliproxy", "url": "https://lamp.example.net:8318",
            "managementKey": "redacted", "enabled": true},
        "http-tides": {"kind": "http", "url": "https://tides.example.net/quota",
            "label": "Tide tables", "enabled": true}});
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
    }
}

/// "Add hub", with nothing typed yet.
fn usage_source(app: &mut App, dark: bool) {
    usage_sources(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_usage_source(Kind::Hub);
    }
}

fn usage_source_goes(app: &mut App, dark: bool) {
    usage_sources(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_usage_source(HUB);
    }
}

/// A server with a second Claude account that has its own folder and variables.
fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"] = json!({"label": "Lighthouse"});
    let work = json!({"instanceId": "claude_work", "driver": "claudeAgent",
        "displayName": "Work", "accentColor": "#16a34a", "enabled": true, "installed": true,
        "status": "ready", "version": "2.1.0",
        "auth": {"status": "authenticated", "label": "Team", "email": "harbour@example.com"},
        "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true}]});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(work);
    }
    config["settings"]["providerInstances"] = json!({"claude_work": {
    "driver": "claudeAgent", "displayName": "Work", "accentColor": "#16a34a",
    "enabled": true, "config": {"homePath": "/home/keeper/.claude-work"},
    "environment": [
        {"name": "ANTHROPIC_BASE_URL", "value": "https://api.example.com",
         "sensitive": false},
        {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true,
         "valueRedacted": true},
    ]}});
    config
}

fn open(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    if let Some(main) = app.main_mut() {
        main.set_config(&config());
        main.open_settings(Page::Providers);
    }
}

/// The second account's card, with its name, folder and variables.
pub(crate) fn second(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_provider("claude_work");
    }
}

/// The card of an agent of the registry, or of an installed one run as a local command.
pub(crate) fn agent(app: &mut App, dark: bool, local: bool) {
    open(app, dark);
    let mut config = config();
    let (name, set_up) = if local {
        let set_up = json!({"source": "local", "commandPath": "dsh", "commandArgs": ["acp"]});
        ("Local ACP", set_up)
    } else {
        ("Devin", json!({"agentId": "devin"}))
    };
    let one = json!({"instanceId": "agent", "driver": "acpRegistry", "displayName": name,
        "enabled": true, "installed": true, "status": "ready", "models": []});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(one);
    }
    config["settings"]["providerInstances"]["agent"] =
        json!({"driver": "acpRegistry", "displayName": name, "enabled": true, "config": set_up});
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
        main.show_provider("agent");
    }
}

/// [`config`] where variables can be read from a secret provider: one of the second account is,
/// and so is the key of a Grok account.
fn with_sources() -> Value {
    let mut config = config();
    config["environment"]["capabilities"] = json!({});
    offer_sources(&mut config);
    let from = |name: &str, path: &str| {
        json!({"name": name, "value": "", "sensitive": true,
            "secret": {"provider": "team", "reference": path}})
    };
    let work = &mut config["settings"]["providerInstances"]["claude_work"];
    if let Some(variables) = work["environment"].as_array_mut() {
        variables.push(from("GITHUB_TOKEN", "op://Lighthouse/GitHub/token"));
    }
    config["settings"]["providerInstances"]["cursor_work"] = json!({"driver": "cursor",
        "displayName": "Night watch", "enabled": true,
        "environment": [from("CURSOR_API_KEY", "op://Lighthouse/Grok/key")]});
    let grok = json!({"instanceId": "cursor_work", "driver": "cursor",
        "displayName": "Night watch", "enabled": true, "installed": true, "status": "ready",
        "version": "1.4.0", "auth": {"status": "authenticated"}, "models": []});
    if let Some(providers) = config["providers"].as_array_mut() {
        providers.push(grok);
    }
    config
}

/// Lets `config` read secrets from a 1Password account, and check a path.
fn offer_sources(config: &mut Value) {
    config["featureFlags"] = json!({"secretProviders": true});
    config["secretReferences"] = json!(true);
    config["environment"]["capabilities"]["secretSourceCheck"] = json!(true);
    config["settings"]["secretProviders"] = json!({"team": {"kind": "one_password",
        "label": "Team vault", "config": {"account": "lighthouse"}}});
}

/// The second account with a variable from a provider, and one whose path is not yet right.
pub(crate) fn sources(app: &mut App, dark: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.set_config(&with_sources());
    main.show_provider("claude_work");
    main.add_variable();
    let added = main.provider_editor().and_then(|one| one.rows.last());
    let Some(id) = added.map(|row| row.id) else {
        return;
    };
    if let Some(name) = main.provider_text_mut(Scope::Detail, Text::RowName(id)) {
        name.replace_text("NPM_TOKEN");
    }
    main.choose_variable_source(SourceAt::Row(id), Some("team".to_owned()));
    if let Some(path) = main.provider_text_mut(Scope::Detail, Text::RowRef(id)) {
        path.replace_text("op://Lighthouse");
    }
    main.commit_reference(SourceAt::Row(id));
}

/// A key a driver asks for by name, read from a provider.
pub(crate) fn field_source(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&with_sources());
        main.show_provider("cursor_work");
    }
}

/// The wizard at one of its three steps, adding a third Claude account.
pub(crate) fn add(app: &mut App, dark: bool, step: usize) {
    open(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_add_provider();
    let claude = talia_native_client::providers::driver("claudeAgent");
    if let Some(claude) = claude {
        main.choose_driver(claude);
    }
    if step > 0
        && let Some(label) = main.provider_text_mut(Scope::Add, Text::Name)
    {
        label.replace_text("Night shift");
        main.follow_label();
    }
    main.go_to_step(step);
}

/// The wizard with the ACP Registry's list under "Show more", or with an agent picked from it.
pub(crate) fn registry(app: &mut App, dark: bool, picked: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_add_provider();
    main.show_more_drivers();
    let agent = |id: &str, name: &str, about: &str, distribution: &str| Agent {
        id: id.to_owned(),
        name: name.to_owned(),
        version: "1.4.0".to_owned(),
        description: about.to_owned(),
        distribution: distribution.to_owned(),
        website: Some("https://example.com/about".to_owned()),
        repository: Some("https://example.com/source".to_owned()),
        icon: None,
    };
    let agents = vec![
        agent(
            "goose",
            "Goose",
            "An extensible agent on your own machine",
            "binary",
        ),
        agent(
            "auggie",
            "Auggie CLI",
            "Augment's agent with a context engine",
            "npx",
        ),
        agent("kimi", "Kimi CLI", "Moonshot's command line agent", "uvx"),
    ];
    let Some(adding) = main.adding_mut() else {
        return;
    };
    adding.registry.searching = false;
    if picked {
        adding.take_agent(agents[0].clone(), &BTreeSet::new());
    }
    adding.registry.agents = Some(agents);
}

/// [`config`] with a longer list for the second account: a favourite, a hidden one and one of the
/// user's own.
fn with_models() -> Value {
    let mut config = config();
    let effort = json!({"optionDescriptors": [{"id": "effort", "label": "Effort",
        "type": "select", "options": [{"id": "high", "label": "High", "isDefault": true}]}]});
    let listed: Vec<Value> = [
        ("claude-opus-5-5", "Claude Opus 5.5", &effort),
        ("claude-sonnet-5-5", "Claude Sonnet 5.5", &effort),
        (
            "claude-haiku-5-5",
            "Claude Haiku 5.5",
            &json!({"optionDescriptors": []}),
        ),
        ("claude-opus-5", "Claude Opus 5", &effort),
        ("claude-sonnet-5", "Claude Sonnet 5", &effort),
        ("claude-opus-4-8", "Claude Opus 4.8", &effort),
        ("claude-sonnet-4-6", "Claude Sonnet 4.6", &effort),
        ("claude-opus-4-6", "Claude Opus 4.6", &effort),
    ]
    .into_iter()
    .map(|(slug, name, can)| json!({"slug": slug, "name": name, "capabilities": can}))
    .collect();
    if let Some(providers) = config["providers"].as_array_mut()
        && let Some(work) = providers.last_mut()
    {
        work["models"] = listed.into();
    }
    config["settings"]["providerInstances"]["claude_work"]["config"]["customModels"] =
        json!(["claude-lantern-preview"]);
    config["settings"]["favorites"] =
        json!([{"provider": "claude_work", "model": "claude-opus-5-5"}]);
    config["settings"]["providerModelPreferences"] =
        json!({"claude_work": {"hiddenModels": ["claude-opus-4-6"], "modelOrder": []}});
    config
}

/// The second account's list of models.
pub(crate) fn models(app: &mut App, dark: bool) {
    second(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&with_models());
    }
}

/// An added model with its name and options open: one with choices and one on or off.
fn editing(app: &mut App, dark: bool) {
    models(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.toggle_model_editor("claude-lantern-preview");
    main.add_model_option(Some("effort"));
    main.add_model_option(Some("fastMode"));
}

/// The list with an id being added that is built in.
pub(crate) fn adding(app: &mut App, dark: bool) {
    models(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.start_adding_model();
    if let Some(field) = main.provider_text_mut(Scope::Detail, Text::NewModel) {
        field.replace_text("claude-opus-5-5");
    }
    main.add_model();
}

pub(crate) fn remove(app: &mut App, dark: bool) {
    second(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_provider("claude_work", "claudeAgent", false);
    }
}

/// The form for a new generator whose key is read from a secret provider.
fn key_source(app: &mut App, dark: bool) {
    generators(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = main.server_config().value().clone();
    offer_sources(&mut config);
    main.set_config(&config);
    main.open_generator_form(None);
    main.choose_variable_source(SourceAt::Generator, Some("team".to_owned()));
}

/// A server with two text generators, one of them switched off.
fn generators(app: &mut App, dark: bool) {
    let mut config = config();
    config["environment"] =
        json!({"label": "Lighthouse", "capabilities": {"textGeneratorUpdates": true}});
    config["settings"]["textGenerators"] = json!({
        "openai": {"kind": "openaiCompatible", "baseUrl": "https://api.openai.com/v1",
            "apiKey": "••••••", "enabled": true},
        "custom": {"kind": "openaiCompatible", "label": "Local model",
            "baseUrl": "http://localhost:11434/v1", "apiKey": "", "enabled": false},
    });
    open(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_config(&config);
    }
}

pub(crate) fn some_models() -> Vec<Model> {
    let model = |id: &str, name: &str| Model {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    let mut all = vec![
        model("gpt-6-luna", "GPT 6 Luna"),
        model("gpt-6-sol", "GPT 6 Sol"),
    ];
    all.extend((1..=8).map(|at| {
        let id = format!("tide-{at}");
        model(&id, &id)
    }));
    all
}

/// The form for a new generator of a custom service.
fn new_generator(app: &mut App, dark: bool) {
    generators(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_generator_form(None);
        main.choose_service("custom");
    }
}

/// The form's second step, for a saved generator.
fn using(app: &mut App, dark: bool) {
    generators(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_generator_form(Some("openai"));
    let models = some_models();
    if let Some(wizard) = &mut main.generators.wizard {
        wizard.step = 1;
        wizard.count = models.len();
    }
    main.generators
        .lists
        .insert("openai".to_owned(), List::Ready(models));
}

fn listed(app: &mut App, dark: bool) {
    generators(app, dark);
    if let Some(main) = app.main_mut() {
        main.show_generator_models("openai");
        main.generators
            .lists
            .insert("openai".to_owned(), List::Ready(some_models()));
    }
}

fn removal(app: &mut App, dark: bool) {
    generators(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_remove_generator("openai");
    }
}
