//! Three rows on a real server, with a made-up codex: a reset credit, the settings of dictation
//! and the profiles of the browser.

use std::os::unix::fs::PermissionsExt;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::dictation::{Chosen, Provider, Way};
use talia_native_client::{Session, Store};
use talia_native_testing::{Home, Server};

use crate::dictation::Mic;
use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter, settle};

/// The window, connected to a server of this home by a link of its own, which `session` makes.
/// (The link the server prints works once.)
fn window(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    server: &Server,
    session: &Session,
    store: &str,
) -> Runtime<App> {
    let link = tokio.block_on(server.new_pairing_url(session));
    let host = host_with(Store::in_home(&home.path().join(store)), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    runtime
}

/// A Codex with one account that has banked two resets. It writes down what it is asked.
const CODEX: &str = r#"#!/usr/bin/env python3
import datetime, json, os, sys

here = os.path.dirname(os.path.abspath(__file__))
spent = os.path.join(here, "spent")
if sys.argv[1:] == ["--version"]:
    print("codex-cli 0.200.0")
    sys.exit(0)

def limits():
    used = os.path.exists(spent)
    return {
        "rateLimits": {"planType": "pro", "primary": {
            "usedPercent": 0 if used else 93, "windowDurationMins": 300, "resetsAt": 4102444800}},
        "rateLimitResetCredits": {"availableCount": 1 if used else 2},
    }

for line in sys.stdin:
    asked = json.loads(line)
    method = asked.get("method")
    if "id" not in asked or method is None:
        continue
    with open(os.path.join(here, "asked"), "a") as log:
        log.write(json.dumps({"method": method, "params": asked.get("params")}) + "\n")
    home = os.environ.get("CODEX_HOME") or os.path.join(os.environ["HOME"], ".codex")
    result = {}
    if method == "initialize":
        os.makedirs(home, exist_ok=True)
        stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.999Z")
        with open(os.path.join(home, "models_cache.json"), "w") as cache:
            json.dump({"fetched_at": stamp}, cache)
        result = {"userAgent": "codex/0.200.0", "codexHome": home}
    elif method == "account/read":
        result = {"requiresOpenaiAuth": True, "account": {
            "type": "chatgpt", "email": "someone@example.com", "planType": "pro"}}
    elif method == "config/read":
        result = {"config": {}}
    elif method in ("model/list", "skills/list"):
        result = {"data": []}
    elif method == "account/rateLimits/read":
        result = limits()
    elif method == "account/rateLimitResetCredit/consume":
        open(spent, "w").close()
        result = {"outcome": "reset"}
    print(json.dumps({"id": asked["id"], "result": result}), flush=True)
"#;

#[test]
fn a_reset_credit_is_used_once_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let folder = home.path().join("codex-script");
    std::fs::create_dir_all(&folder).expect("a folder");
    let program = folder.join("codex");
    std::fs::write(&program, CODEX).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&program, run).expect("a program");
    let settings = json!({"providerInstances": {"codex": {
        "driver": "codex", "enabled": true,
        "config": {"binaryPath": program.display().to_string()},
    }}});
    let path = home.path().join("base/userdata/settings.json");
    std::fs::write(path, settings.to_string()).expect("the settings");
    let server = tokio.block_on(Server::start(&home, 0));
    let session = tokio.block_on(server.pair());
    let mut runtime = window(&tokio, &home, &server, &session, "home");
    let asked = |method: &str| -> Vec<Value> {
        let log = std::fs::read_to_string(folder.join("asked")).unwrap_or_default();
        (log.lines())
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|one| one["method"] == method)
            .collect()
    };
    until(&mut runtime, "the usage button", |runtime| {
        runtime.find("open-usage").is_some()
    });
    runtime.click("open-usage");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("usage-grant").is_some()
    });
    runtime.click("usage-grant");
    // The credit is known before the question is answered, and its bar is drawn after.
    until(&mut runtime, "the bar of the credit", |runtime| {
        let elements = runtime.elements();
        let mut keys = elements.iter().filter_map(|one| one.key.as_deref());
        !runtime.state.credit_offers().is_empty()
            && keys.any(|key| key.starts_with("usage-card-codex-"))
    });
    crate::usage_credit::press_credit(&mut runtime, 0);
    until(&mut runtime, "the question of the credit", |runtime| {
        main_of(runtime).credit_asked().is_some()
    });
    assert!(asked("account/rateLimitResetCredit/consume").is_empty());
    let question = main_of(&runtime).credit_asked().expect("a question");
    let confirm = format!("confirm-credit:{}:{}", question.machine, question.input);
    crate::double_press::wait(&mut runtime, 1.1);
    runtime.click(&confirm);
    until(&mut runtime, "the outcome", |runtime| {
        main_of(runtime).credit_said().is_some()
    });
    assert_eq!(
        main_of(&runtime).credit_said(),
        Some("Reset applied. Your windows have cleared.")
    );
    let consumed = asked("account/rateLimitResetCredit/consume");
    assert_eq!(consumed.len(), 1, "{consumed:?}");
    assert!(consumed[0]["params"]["idempotencyKey"].is_string());
    tokio.block_on(server.kill());
}

/// What the server has written of its settings.
fn kept(home: &Home) -> Value {
    let path = home.path().join("base/userdata/settings.json");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Brought into view and pressed: the pages are longer than the window.
fn press(runtime: &mut Runtime<App>, key: &str) {
    // What the server has to answer first is not there at once.
    until(runtime, key, |runtime| runtime.find(key).is_some());
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_center(seen));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
}

/// Settings, Voice of a window with a microphone, cleanup on.
fn voice_page(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let way = Chosen::Way(Way::Cloud(Provider::Openai));
    let microphone = Some(Mic::default().microphone());
    main.dictation.set_up(microphone, false, way);
    main.open_settings(Page::Voice);
    // The list of models makes the page longer: nothing is pressed before it is there.
    until(runtime, "the speech models", |runtime| {
        main_of(runtime).speech_models().is_some()
    });
    settle(runtime);
    press(runtime, "voice-cleanup");
    press(runtime, "voice-advanced");
    until(runtime, "the switch of the cleanup model", |runtime| {
        let switch = runtime.find("own-speech-post-processing-model");
        switch.is_some()
    });
}

#[test]
fn the_cleanup_model_and_the_shared_words_are_kept_by_a_real_server() {
    const MODEL: &str = "speechPostProcessingModelSelection";
    const WORDS: &str = "speechProjectCustomWords";
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let server = tokio.block_on(Server::start(&home, 0));
    let session = tokio.block_on(server.pair());
    let mut first = window(&tokio, &home, &server, &session, "home");
    until(&mut first, "two models", |runtime| {
        let catalog = main_of(runtime).server_config().catalog();
        let claude = catalog.provider("claudeAgent");
        claude.is_some_and(|one| one.models.len() > 1)
    });
    voice_page(&mut first);
    press(&mut first, "own-speech-post-processing-model");
    until(&mut first, "a model of its own", |_| {
        kept(&home)[MODEL]["model"].is_string()
    });
    let seeded = kept(&home)[MODEL]["model"].clone();
    let catalog = main_of(&first).server_config().catalog();
    let claude = catalog.provider("claudeAgent").expect("claude");
    let mut models = claude.models.iter().map(|model| model.slug.clone());
    let other = models
        .find(|slug| seeded != slug.as_str())
        .expect("another model");
    press(&mut first, "cleanup-model-trigger");
    // Not scrolled to: the list of a picker stands by its trigger.
    let option = format!("model:{other}");
    until(&mut first, "the list", |runtime| {
        runtime.find(&option).is_some()
    });
    first.click(&option);
    settle(&mut first);
    until(&mut first, "the chosen model", |_| {
        kept(&home)[MODEL]["model"] == json!(other)
    });
    press(&mut first, "voice-shared-word");
    for letter in "Lighthouse".chars() {
        first.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    first.key(KeyEvent::from(Key::Enter));
    settle(&mut first);
    let words = json!([{"term": "Lighthouse", "aliases": []}]);
    until(&mut first, "the word", |_| kept(&home)[WORDS] == words);

    let mut second = window(&tokio, &home, &server, &session, "second");
    voice_page(&mut second);
    until(&mut second, "the word read back", |runtime| {
        runtime.find("shared-word:Lighthouse").is_some()
    });
    let settings = main_of(&second).scoped_config().settings().clone();
    assert_eq!(settings[MODEL]["model"], json!(other), "{settings}");
    let name = catalog.provider("claudeAgent").and_then(|claude| {
        let found = claude.models.iter().find(|model| model.slug == other);
        found.map(|model| model.short.clone())
    });
    let name = name.expect("its name");
    // The picker says the model by its name; the label says which picker it is.
    let elements = second.elements();
    let named = |one: &Option<String>| one.as_deref().is_some_and(|one| one.contains(&name));
    let said = elements
        .iter()
        .any(|one| named(&one.text) || named(&one.label));
    assert!(said, "{name} is not on the page");
    // And the word goes from the server when the second window removes it.
    press(&mut second, "shared-remove-word:Lighthouse");
    until(&mut second, "the word gone", |_| {
        let kept = kept(&home);
        kept[WORDS].as_array().is_none_or(Vec::is_empty)
    });
    until(&mut first, "gone in the first window", |runtime| {
        runtime.find("shared-word:Lighthouse").is_none()
    });
    tokio.block_on(server.kill());
}

/// Settings, Browser.
fn browser_page(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Browser);
    settle(runtime);
}

/// The ids of the profiles that are listed.
fn listed(runtime: &Runtime<App>) -> Vec<String> {
    let keys = runtime.elements().into_iter().filter_map(|one| one.key);
    keys.filter_map(|key| key.strip_prefix("browser-profile:").map(str::to_owned))
        .collect()
}

/// What a browser of this profile would have left where the server keeps it.
fn profile_data(home: &Home, id: &str) -> std::path::PathBuf {
    let profiles = home.path().join("base/userdata/server-browser/profiles");
    // The server names the folder as `encodeURIComponent` writes the id.
    let folder = profiles.join(id.replace(':', "%3A"));
    std::fs::create_dir_all(&folder).expect("the folder of a profile");
    std::fs::write(folder.join("Cookies"), "invented").expect("a file");
    folder
}

/// Asks about a profile and says yes, once a press is no longer a double click's second.
fn confirm(runtime: &mut Runtime<App>, key: &str) {
    press(runtime, key);
    for _ in 0..80 {
        runtime.frame(FRAME);
    }
    press(runtime, "browser-profile-confirm");
}

#[test]
fn a_browser_profile_is_made_named_cleared_and_removed_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let server = tokio.block_on(Server::start(&home, 0));
    let session = tokio.block_on(server.pair());
    let mut first = window(&tokio, &home, &server, &session, "home");
    browser_page(&mut first);
    until(&mut first, "the list", |runtime| {
        listed(runtime) == ["default"]
    });
    press(&mut first, "browser-profile-new-trigger");
    press(&mut first, "browser-profile-blank");
    until(&mut first, "a second profile", |runtime| {
        listed(runtime).len() == 2
    });
    let id = listed(&first).pop().expect("the new one");
    press(&mut first, &format!("browser-profile-name:{id}"));
    let all = Mods {
        cmd: true,
        ..Mods::default()
    };
    first.key(KeyEvent {
        key: Key::Text("a".to_owned()),
        mods: all,
    });
    enter(&mut first, "Work");
    settle(&mut first);
    press(&mut first, &format!("browser-profile-choose:{id}"));
    drop(first);

    // Another window of the same store lists it by its name, as the default.
    // It is paired already: nothing to type.
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut second = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    until(&mut second, "the configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
    });
    browser_page(&mut second);
    let badge = format!("browser-profile-default:{id}");
    until(&mut second, "the kept profile", |runtime| {
        runtime.find(&badge).is_some()
    });
    let named = |one: rune::ElementInfo| one.label.as_deref() == Some("Rename Work");
    assert!(second.elements().into_iter().any(named));

    let kept = profile_data(&home, "default");
    let data = profile_data(&home, &id);
    let clear = format!("browser-profile-clear:{id}");
    confirm(&mut second, &clear);
    until(&mut second, "the data cleared", |runtime| {
        said(runtime, "Cleared Work's cookies and cache")
    });
    assert!(!data.exists() && kept.exists());
    assert_eq!(listed(&second), ["default", id.as_str()]);

    let data = profile_data(&home, &id);
    confirm(&mut second, &format!("browser-profile-remove:{id}"));
    until(&mut second, "the profile removed", |runtime| {
        listed(runtime) == ["default"]
    });
    assert!(!data.exists() && kept.exists());
    assert!(!said(
        &second,
        "The server did not take the browser settings"
    ));
}

fn said(runtime: &Runtime<App>, title: &str) -> bool {
    let notices = main_of(runtime).notices_said();
    notices.iter().any(|(_, one, _)| one == title)
}
