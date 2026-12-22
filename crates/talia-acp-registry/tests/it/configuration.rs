//! Against `tests/fixtures`, which `tests/oracle/regenerate.sh` makes with
//! upstream's code.

use serde_json::{Value, json};
use talia_acp_registry::configuration::{self, Configuration};
use talia_acp_registry::flavor::capabilities;
use talia_acp_registry::live::{self, Live};
use talia_acp_registry::settings::Instance;
use talia_acp_registry::snapshot::{self, Failure, Inspection, Probe, State};
use talia_claude_cli::Env;

fn fixture(name: &str) -> Value {
    let text = match name {
        "configuration" => include_str!("../fixtures/configuration.json"),
        _ => include_str!("../fixtures/snapshot.json"),
    };
    serde_json::from_str(text).unwrap()
}

fn read(answer: &Value) -> Configuration {
    let modes = configuration::modes(answer);
    let models = Some(&answer["models"]).filter(|models| models.is_object());
    configuration::configuration(configuration::options(answer), modes.as_ref(), models)
}

/// `AcpRegistryLiveConfiguration`, without what nothing reads.
fn assert_same(found: &Configuration, expected: &Value, case: &str) {
    let ids: Vec<&Value> = expected["models"].as_array().unwrap().iter().collect();
    assert_eq!(found.models.len(), ids.len(), "{case}: models");
    for (model, wanted) in found.models.iter().zip(ids) {
        assert_eq!(json!(model.id), wanted["id"], "{case}");
        assert_eq!(json!(model.name), wanted["name"], "{case}: {}", model.id);
        assert_eq!(
            model.reasoning.as_ref(),
            wanted
                .get("reasoningEffort")
                .map(|it| (!it.is_null()).then_some(it.clone()))
                .as_ref(),
            "{case}: reasoning of {}",
            model.id
        );
    }
    assert_eq!(json!(found.current), expected["currentModelId"], "{case}");
    assert_eq!(json!(found.options), expected["configOptions"], "{case}");
    assert_eq!(
        json!(found.model_option_ids),
        expected["modelOptionIds"],
        "{case}"
    );
    assert_eq!(
        json!(found.from_select),
        expected["modelsFromModelSelect"],
        "{case}"
    );
}

#[test]
fn reads_a_session_as_upstream_does() {
    for case in fixture("configuration")["sessions"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_same(&read(&case["input"]), &case["expected"], name);
    }
}

#[test]
fn reads_commands_and_ways_to_sign_in_as_upstream_does() {
    let all = fixture("configuration");
    for case in all["commands"].as_array().unwrap() {
        let (slash, skills) = configuration::commands(case["input"].as_array().unwrap());
        let found = json!({"slashCommands": slash, "skills": skills});
        assert_eq!(found, case["expected"], "{}", case["name"]);
    }
    let command = all["spawn"]["command"].as_str().unwrap();
    let args: Vec<String> = serde_json::from_value(all["spawn"]["args"].clone()).unwrap();
    for case in all["methods"].as_array().unwrap() {
        let list = case["input"].as_array().unwrap();
        let found = configuration::auth_methods(list, Some((command, &args)));
        assert_eq!(json!(found), case["expected"], "{}", case["name"]);
    }
}

#[test]
fn shows_an_instance_as_upstream_does() {
    let all = fixture("snapshot");
    let commands = all["commands"].as_array().unwrap();
    for case in all["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let settings = &case["settings"];
        let inspection = match case["inspection"].as_str().unwrap() {
            // The oracle's registry agent is at version 2.0.
            "ready" if settings["source"] == "registry" => Inspection::Registry {
                version: Some("2.0".to_owned()),
                documentation: None,
                identity: String::new(),
            },
            "ready" => Inspection::Ready,
            "unconfigured" => Inspection::Unconfigured,
            _ => Inspection::Missing,
        };
        let session = &case["session"];
        let probe = session["answer"].as_str().map(|answer| {
            let (slash_commands, skills) = configuration::commands(commands);
            Probe {
                configuration: read(&all["sessions"][answer]),
                slash_commands,
                skills,
                agent_version: session["agentVersion"].as_str().map(str::to_owned),
                audio: session["audio"] == true,
                can_list: true,
                can_load: true,
                can_resume: false,
                can_delete: false,
                can_logout: true,
                configurable_providers: true,
                can_sign_in: false,
            }
        });
        let failure = case["failure"].as_object().map(|failure| Failure {
            unauthenticated: failure["reason"] == "authentication_failed",
            message: failure["message"].as_str().unwrap().to_owned(),
            auth_methods: failure
                .get("authMethods")
                .and_then(|it| it.as_array().cloned())
                .unwrap_or_default(),
        });
        let custom = settings["customModels"].as_array().unwrap();
        let registry = settings["source"] == "registry";
        let found = snapshot::build(&State {
            enabled: settings["enabled"] == true,
            instance: "one",
            agent: registry.then(|| settings["agentId"].as_str().unwrap()),
            custom_models: custom,
            auth_method: settings["authMethodId"].as_str().unwrap(),
            inspection: &inspection,
            probe: probe.as_ref(),
            failure: failure.as_ref(),
            message: None,
        });
        let mut expected = case["expected"].clone();
        // Upstream adds this to every entry, outside the builder.
        expected["investigatesCheckout"] = json!(false);
        assert_eq!(found, expected, "{name}");
    }
}

#[test]
fn lays_a_running_session_over_an_entry_as_upstream_does() {
    let all = fixture("snapshot");
    let custom = all["custom"].as_array().unwrap();
    for case in all["laid"].as_array().unwrap() {
        let live = Live {
            configuration: read(&all["sessions"][case["live"].as_str().unwrap()]),
            audio: true,
        };
        let shown = case["shown"].as_array().unwrap();
        let found = live::apply(shown, &live, custom, &[]);
        let name = format!("{} then {}", case["before"], case["live"]);
        assert_eq!(json!(found), case["expected"], "{name}");
    }
}

/// Upstream never builds this from an inspection
/// (`buildInitialAcpRegistrySnapshot`).
#[test]
fn shows_an_instance_that_is_off() {
    let shown = snapshot::build(&State {
        enabled: false,
        instance: "one",
        agent: None,
        custom_models: &[],
        auth_method: "",
        inspection: &Inspection::Ready,
        probe: None,
        failure: None,
        message: None,
    });
    assert_eq!(shown["status"], "disabled");
    assert_eq!(shown["installed"], false);
    assert_eq!(
        shown["message"],
        "ACP Registry is disabled in T3 Code settings."
    );
}

#[test]
fn has_the_capabilities_upstream_gives_the_driver() {
    let sessions = &capabilities().sessions;
    assert!(!sessions.supports_model_switch_in_session);
}

// Upstream's `isCopilot` and `prefersHttpMcpTransport`.
#[test]
fn only_copilot_and_command_code_get_the_tools_over_http() {
    let wants = |config: Value| {
        let entry = json!({ "config": config });
        let instance = Instance::read(&entry, &Env::default(), "/home".as_ref()).unwrap();
        instance.wants_http_mcp()
    };
    let local = |path: &str, arguments: &[&str]| {
        wants(json!({"source": "local", "commandPath": path, "commandArgs": arguments}))
    };
    assert!(wants(json!({"agentId": "github-copilot-cli"})));
    assert!(!wants(json!({"agentId": "claude-acp"})));
    assert!(local("/opt/bin/Copilot", &[]));
    assert!(local("C:\\tools\\copilot.cmd", &[]));
    assert!(!local("copilot-helper", &[]));
    assert!(local("/usr/bin/cmdc", &[]));
    assert!(local("CommandCode.exe", &[]));
    assert!(local("node", &["/x/node_modules/command-code/bin.js"]));
    assert!(local("node", &["command-code\\dist\\cli.mjs", "--acp"]));
    assert!(!local("node", &["/x/my-command-code/dist/cli.mjs"]));
    assert!(!local("opencode", &["acp"]));
}

// Upstream's `deferMcpTools`: `"proxy"` for all but Claude, `true` for Copilot.
#[test]
fn copilot_defers_tools_its_own_way_and_claude_needs_none() {
    let exposure = |config: Value| {
        let entry = json!({ "config": config });
        let instance = Instance::read(&entry, &Env::default(), "/home".as_ref()).unwrap();
        instance.tool_exposure()
    };
    let local = |path: &str| exposure(json!({"source": "local", "commandPath": path}));
    let registry = |id: &str| exposure(json!({"agentId": id}));
    assert_eq!(registry("github-copilot-cli"), Some("deferred"));
    assert_eq!(local("/opt/bin/copilot"), Some("deferred"));
    assert_eq!(registry("claude-acp"), None);
    assert_eq!(local("claude-agent-acp"), None);
    assert_eq!(registry("gemini"), Some("deferred-proxy"));
    assert_eq!(local("/usr/bin/cmdc"), Some("deferred-proxy"));
}
