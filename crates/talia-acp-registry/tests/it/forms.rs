use serde_json::{Value, json};
use talia_acp_registry::forms::native;
use talia_acp_registry::settings::Instance;
use talia_claude_cli::Env;

fn instance(agent: &str) -> Instance {
    let config = match agent {
        "droid" => json!({"agentId": "factory-droid"}),
        "omp" => json!({"source": "local", "commandPath": "/usr/bin/omp"}),
        "opencode" => json!({"source": "local", "commandPath": "OpenCode-v2.exe"}),
        other => json!({"agentId": other}),
    };
    let entry = json!({ "config": config });
    Instance::read(&entry, &Env::default(), "/home".as_ref()).unwrap()
}

#[test]
fn reads_and_answers_the_forms_of_droid_omp_and_opencode_as_upstream_does() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/forms.json")).unwrap();
    let mut answered = 0;
    for case in cases.as_array().unwrap() {
        let agent = case["agent"].as_str().unwrap();
        let params = case["params"].as_object().unwrap();
        let form = native(&instance(agent), params);
        let questions = form.as_ref().map(|form| json!(form.questions));
        assert_eq!(
            questions.unwrap_or(Value::Null),
            case["questions"],
            "{agent} {}",
            case["params"]
        );
        let Some(form) = form else {
            continue;
        };
        // Nobody answered.
        assert_eq!((form.respond)(None), json!({"action": "cancel"}));
        for pair in case["answered"].as_array().unwrap() {
            let given = pair[0].as_object().unwrap();
            assert_eq!((form.respond)(Some(given)), pair[1], "{agent} {}", pair[0]);
            answered += 1;
        }
        // Another agent's form is read as any form.
        assert!(native(&instance("gemini"), params).is_none());
    }
    assert_eq!(answered, 18);
}
