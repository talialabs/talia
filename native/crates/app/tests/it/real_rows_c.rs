//! Three rows on a real server, with a made-up codex: a reset credit, the settings of dictation
//! and the profiles of the browser.

use std::os::unix::fs::PermissionsExt;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter};

/// The window, connected to a server of this home by a link of its own.
fn window(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    server: &Server,
    store: &str,
) -> Runtime<App> {
    let link = tokio.block_on(async {
        let session = server.pair().await;
        server.new_pairing_url(&session).await
    });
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
    let mut runtime = window(&tokio, &home, &server, "home");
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
    until(&mut runtime, "the credit offered", |runtime| {
        runtime.find("use-credit:0").is_some()
    });
    runtime.click("use-credit:0");
    until(&mut runtime, "the question of the credit", |runtime| {
        main_of(runtime).credit_asked().is_some()
    });
    assert!(asked("account/rateLimitResetCredit/consume").is_empty());
    let question = main_of(&runtime).credit_asked().expect("a question");
    let confirm = format!("confirm-credit:{}:{}", question.machine, question.input);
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
