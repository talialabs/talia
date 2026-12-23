//! Setting up a project, the settings page "Projects".

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::settings::defaults;
use talia_native_client::shell::Access;
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, PROJECT, Server};

use crate::server::until;
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// The last request of this method, with its number.
fn asked(runtime: &Runtime<App>, method: &str) -> (u64, Value) {
    let found = actions(runtime).iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no {method} was asked"))
}

fn entry(payload: &Value) -> &Value {
    &payload["patch"]["projectSettingsOverrides"]["p1"]
}

fn page_of_p1() -> Runtime<App> {
    let mut runtime = scene("projects");
    runtime.click("open-project-p1");
    settle(&mut runtime);
    runtime
}

#[test]
fn a_project_of_the_list_opens_and_keeps_its_own_model() {
    let mut runtime = page_of_p1();
    // The project sets the workspace and the model, and nothing else.
    assert!(runtime.find("inherit-defaultModelSelection").is_some());
    assert!(runtime.find("inherit-defaultThreadEnvMode").is_some());
    assert!(runtime.find("inherit-defaultRuntimeMode").is_none());

    runtime.click("project-model-trigger");
    settle(&mut runtime);
    runtime.click("project-model-option-claudeAgent\nclaude-sonnet-5-5");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(
        entry(&payload)["defaultModelSelection"]["model"],
        "claude-sonnet-5-5"
    );
    // The rest of the project's settings goes with it: the server replaces them whole.
    assert_eq!(entry(&payload)["defaultThreadEnvMode"], "worktree");

    runtime.click("inherit-defaultModelSelection");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(entry(&payload), &json!({"defaultThreadEnvMode": "worktree"}));
    assert!(runtime.find("inherit-defaultModelSelection").is_none());

    // The last of them: the project's entry goes.
    runtime.click("inherit-defaultThreadEnvMode");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "server.updateSettings");
    assert_eq!(entry(&payload), &Value::Null);
}

#[test]
fn changes_that_are_not_answered_yet_keep_each_other() {
    let mut runtime = page_of_p1();
    runtime.click("project-access-trigger");
    settle(&mut runtime);
    runtime.click("project-access-option-auto");
    settle(&mut runtime);
    let (first, _) = asked(&runtime, "server.updateSettings");
    runtime.click("defaultAutoPull");
    settle(&mut runtime);
    let (second, payload) = asked(&runtime, "server.updateSettings");
    assert_ne!(first, second);
    assert_eq!(entry(&payload)["defaultRuntimeMode"], "auto");
    assert_eq!(entry(&payload)["defaultAutoPull"], true);
    assert_eq!(entry(&payload)["defaultThreadEnvMode"], "worktree");

    // A refusal of the last one shows what the server still has.
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: second,
        answer: Err(talia_native_client::Refusal {
            tag: "Refused".to_owned(),
            text: "The settings file is read only.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert!(runtime.find("inherit-defaultAutoPull").is_none());
}

#[test]
fn a_name_is_saved_when_it_is_left_and_escape_takes_it_back() {
    let mut runtime = page_of_p1();
    runtime.click("project-name");
    settle(&mut runtime);
    enter_words(&mut runtime, " two");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(
        !actions(&runtime)
            .iter()
            .any(|one| matches!(one, Action::Call { call, .. } if call.method == "projects.mutate"))
    );
    assert!(runtime.find("project-name").is_some(), "Escape closed the page");
    enter_words(&mut runtime, " two");
    runtime.click("projects-back");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate");
    assert_eq!(payload["title"], "Lighthouse two");
    assert!(runtime.find("open-project-p2").is_some());
}

fn enter_words(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// What the server keeps, which is what the web app reads.
fn kept(home: &Home) -> Value {
    let settings = home.path().join("base/userdata/settings.json");
    let written = std::fs::read_to_string(settings).unwrap_or_default();
    serde_json::from_str(&written).unwrap_or_default()
}

/// A model and an access set for one project are the server's, and its new thread takes them.
#[test]
fn a_new_thread_takes_what_the_project_was_set_to() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "two models and the project", |runtime| {
        let Some(main) = runtime.state.main() else {
            return false;
        };
        let config = main.server_config();
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent");
        !main.view.shell.projects.is_empty()
            && defaults(config).effective.is_some()
            && claude.is_some_and(|one| one.models.len() > 1)
    });
    // A model the server would not pick by itself.
    let other = {
        let config = main_of(&runtime).server_config();
        let picked = defaults(config).effective.expect("a model").model;
        let catalog = config.catalog();
        let claude = catalog.provider("claudeAgent").expect("claude");
        let mut models = claude.models.iter().map(|model| model.slug.clone());
        models.find(|slug| *slug != picked).expect("a second model")
    };

    runtime.click("open-settings");
    runtime.frame(FRAME);
    runtime.click("nav-projects");
    runtime.frame(FRAME);
    runtime.click(&format!("open-project-{PROJECT}"));
    runtime.frame(FRAME);
    runtime.click("project-model-trigger");
    runtime.frame(FRAME);
    runtime.click(&format!("project-model-option-claudeAgent\n{other}"));
    until(&mut runtime, "the project's model", |_| {
        kept(&home)["projectSettingsOverrides"][PROJECT]["defaultModelSelection"]["model"]
            == json!(other)
    });
    runtime.click("project-access-trigger");
    runtime.frame(FRAME);
    runtime.click("project-access-option-approval-required");
    until(&mut runtime, "the project's access", |_| {
        let own = &kept(&home)["projectSettingsOverrides"][PROJECT];
        own["defaultRuntimeMode"] == json!("approval-required")
            && own["defaultModelSelection"]["model"] == json!(other)
    });
    // The server's own default is not touched.
    assert_ne!(kept(&home)["defaultModelSelection"]["model"], json!(other));

    runtime.click("close-settings");
    until(&mut runtime, "a new thread", |runtime| {
        runtime.find("new-thread").is_some()
    });
    runtime.click("new-thread");
    until(&mut runtime, "its model and access", |runtime| {
        let main = main_of(runtime);
        main.selection()
            .is_some_and(|selection| selection.model == other)
            && main.thread_row().is_some_and(|row| row.access == Access::Supervised)
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
