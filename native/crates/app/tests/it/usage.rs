//! The usage page: what is shown, and what its buttons ask of the server.

use rune::Env;
use serde_json::json;
use talia_native::app::pages::Page;
use talia_native::app::usage::Metric;
use talia_native::{SIZE, host_with};
use talia_native_client::usage::{RATES, SUMMARY, iso};
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn asked(runtime: &rune::Runtime<talia_native::app::App>, method: &str) -> usize {
    actions(runtime)
        .iter()
        .filter(|action| matches!(action, Action::Call { call, .. } if call.method == method))
        .count()
}

/// The large number of the page.
fn figure(runtime: &rune::Runtime<talia_native::app::App>) -> Option<String> {
    let status = runtime
        .elements()
        .into_iter()
        .filter(|one| one.role == "status");
    status
        .filter_map(|one| one.accessible_name)
        .find(|name| name != "Loading usage")
}

#[test]
fn the_sidebar_opens_the_page_and_escape_closes_it() {
    let mut runtime = scene("tools");
    runtime.click("open-usage");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
    assert_eq!(asked(&runtime, SUMMARY), 1);
    assert!(runtime.find("usage-loading").is_some());
    runtime.click("close-usage");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), None);
    assert!(runtime.find("usage").is_none());
}

#[test]
fn figures_periods_and_tables_follow_the_choices() {
    let mut runtime = scene("usage");
    let money = figure(&runtime).expect("a figure");
    assert!(money.starts_with('$'), "{money}");
    assert!(runtime.find("usage-provider-claude").is_some());
    assert!(runtime.find("usage-provider-codex").is_some());
    assert!(runtime.find("usage-models").is_some());

    runtime.click("usage-tokens");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).usage.metric, Metric::Tokens);
    let count = figure(&runtime).expect("a figure");
    assert!(!count.starts_with('$'), "{count}");

    runtime.click("usage-by-time");
    settle(&mut runtime);
    assert!(runtime.find("usage-times").is_some());

    // Another period keeps the figures until the new ones are there.
    runtime.click("usage-days-7");
    runtime.frame(FRAME);
    assert_eq!(asked(&runtime, SUMMARY), 2);
    assert!(runtime.find("usage-figure").is_some());

    // Refreshing asks for prices, then counts again: not while a read is under way.
    runtime.click("usage-refresh");
    runtime.frame(FRAME);
    assert_eq!(asked(&runtime, RATES), 0);
}

#[test]
fn agents_that_may_not_be_read_are_asked_about() {
    let mut runtime = scene("usage-access");
    assert!(runtime.find("usage-access").is_some());
    assert!(runtime.find("usage-figure").is_none());
    runtime.click("usage-allow-codex");
    settle(&mut runtime);
    runtime.click("usage-grant");
    settle(&mut runtime);
    let saved: Vec<_> = actions(&runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == "server.updateSettings" => {
                let mutation = &call.payload["providerInstanceMutation"];
                Some((
                    mutation["instanceId"].clone(),
                    mutation["instance"]["usageAccess"].clone(),
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        saved,
        [
            ("claudeAgent".into(), "allowed".into()),
            ("codex".into(), "denied".into())
        ]
    );
}

#[test]
fn an_allowed_agents_sessions_are_counted_by_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let written = now() - 3_600_000;
    let write = |path: &str, text: String| {
        let path = home.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("a file");
    };
    // One made-up answer of one session, and a price list that is new enough to be kept: the
    // server asks nobody outside.
    let line = json!({"type": "assistant", "timestamp": iso(written), "sessionId": "s1",
        "requestId": "r1", "message": {"id": "m1", "model": "claude-opus-5-5",
        "usage": {"input_tokens": 1_000_000, "output_tokens": 100_000}}});
    write(
        "home/.claude/projects/lighthouse/s1.jsonl",
        format!("{line}\n"),
    );
    let prices = json!({"fetchedAtMs": now(), "document": {"claude-opus-5-5":
        {"input_cost_per_token": 0.000_005, "output_cost_per_token": 0.000_025}}});
    write("base/userdata/usage-model-rates.json", prices.to_string());
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the configuration", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.server_config().loaded())
            && runtime.find("open-usage").is_some()
    });
    runtime.click("open-usage");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("usage-grant").is_some()
    });
    runtime.click("usage-grant");
    until(&mut runtime, "the figures", |runtime| {
        figure(runtime).as_deref() == Some("$7.50")
    });
    assert!(runtime.find("usage-provider-claude").is_some());
    tokio.block_on(server.kill());
}
