//! Own prices of models, and what the usage page keeps of itself.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::usage::Metric;
use talia_native::{SIZE, host_with};
use talia_native_client::usage::{Provider, SUMMARY};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

fn typed(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    settle(runtime);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// The writes of the settings that were asked for, by number.
fn writes(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                Some((*number, call.payload["patch"].clone()))
            }
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn said(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements().into_iter();
    let mut found = elements.filter(|one| one.key.as_deref().is_some_and(|one| one.ends_with(key)));
    found.find_map(|one| one.accessible_name)
}

fn summaries(runtime: &Runtime<App>) -> usize {
    actions(runtime)
        .iter()
        .filter(|action| matches!(action, Action::Call { call, .. } if call.method == SUMMARY))
        .count()
}

#[test]
fn a_price_is_set_saved_once_and_the_sums_follow() {
    let mut runtime = scene("usage-prices");
    // What is there, and a row for the model that was asked about.
    assert!(runtime.find("price-row-model:gpt-6-sol").is_some());
    assert!(runtime.find("price-row-model:claude-sonnet-5-5").is_some());
    assert!(runtime.find("price-row-new:1").is_some());
    typed(&mut runtime, "price-new:1-Rate(0)", "5x");
    // Nothing is complete yet: saving is not offered.
    runtime.click("prices-save");
    settle(&mut runtime);
    assert!(writes(&runtime).is_empty());
    typed(&mut runtime, "price-new:1-Rate(1)", "25,5");
    let before = summaries(&runtime);
    runtime.click("prices-save");
    settle(&mut runtime);
    runtime.click("prices-save");
    runtime.click("prices-close");
    settle(&mut runtime);
    let sent = writes(&runtime);
    let price = json!({"inputCostPerMillionTokens": 5, "outputCostPerMillionTokens": 25.5});
    assert_eq!(
        sent.iter().map(|one| &one.1).collect::<Vec<_>>(),
        [&json!({"usagePriceOverrides": {"claude-opus-5-5": price}})]
    );
    assert!(main_of(&runtime).prices_editor().is_some(), "still open");

    let mut settings = talia_native::usage_rest_scenes::settings();
    settings["usagePriceOverrides"]["claude-opus-5-5"] = price;
    answer(&mut runtime, sent[0].0, Ok(settings));
    assert!(runtime.find("prices-said").is_some());
    assert!(runtime.find("price-row-model:claude-opus-5-5").is_some());
    assert!(runtime.find("price-row-new:1").is_none());
    assert_eq!(summaries(&runtime), before + 1);
}

#[test]
fn a_price_is_taken_back_and_a_lost_answer_is_not_called_a_failure() {
    let mut runtime = scene("usage-prices");
    // The row that waits for its price holds everything back, as in the web app.
    runtime.click("price-new:1-act");
    settle(&mut runtime);
    runtime.click("price-model:gpt-6-sol-act");
    settle(&mut runtime);
    runtime.click("prices-save");
    settle(&mut runtime);
    let sent = writes(&runtime);
    assert_eq!(
        sent[0].1,
        json!({"usagePriceOverrides": {"gpt-6-sol": null}})
    );
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection was lost.".to_owned(),
    };
    answer(&mut runtime, sent[0].0, Err(lost));
    assert_eq!(
        said(&runtime, "prices-said").as_deref(),
        Some(format!(
            "{}: No answer came; it may have been done.",
            main_of(&runtime).environment
        ))
        .as_deref()
    );
    // What was marked stays marked, to be sent again by hand.
    assert_eq!(writes(&runtime).len(), 1);
    runtime.click("prices-save");
    settle(&mut runtime);
    assert_eq!(writes(&runtime).len(), 2);
}

#[test]
fn a_real_server_keeps_prices_and_the_app_keeps_the_page() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("home");
    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("open-usage");
    until(&mut runtime, "the page", |runtime| {
        runtime.find("usage-machines-trigger").is_some()
    });
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .show_usage_metric(Metric::Tokens);
    });
    runtime.click("usage-days-7");
    runtime.click("usage-providers-trigger");
    until(&mut runtime, "the providers", |runtime| {
        runtime.find("usage-providers-claude").is_some()
    });
    runtime.click("usage-providers-claude");
    runtime.click("usage-providers-trigger");

    runtime.click("usage-machines-trigger");
    until(&mut runtime, "the menu", |runtime| {
        runtime.find("usage-prices-open").is_some()
    });
    runtime.click("usage-prices-open");
    let writable = |runtime: &Runtime<App>| {
        let table = runtime.state.main().and_then(|main| main.price_table());
        table.is_some_and(|table| table.targets[0].unavailable.is_none())
    };
    until(&mut runtime, "leave to write", writable);
    runtime.click("prices-add");
    runtime.frame(FRAME);
    for (field, words) in [
        ("Model", "made-up-model"),
        ("Rate(0)", "2"),
        ("Rate(1)", "8"),
    ] {
        runtime.click(&format!("price-new:1-{field}"));
        runtime.frame(FRAME);
        for letter in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
    }
    runtime.frame(FRAME);
    runtime.click("prices-save");
    let price = |runtime: &Runtime<App>| -> Value {
        let settings = main_of(runtime).server_config().settings();
        settings["usagePriceOverrides"]["made-up-model"].clone()
    };
    until(&mut runtime, "the saved price", |runtime| {
        price(runtime)["outputCostPerMillionTokens"] == 8
            && runtime.find("price-row-model:made-up-model").is_some()
    });

    runtime.click("price-model:made-up-model-act");
    runtime.frame(FRAME);
    runtime.click("prices-save");
    until(&mut runtime, "the price taken back", |runtime| {
        price(runtime).is_null() && runtime.find("price-row-model:made-up-model").is_none()
    });
    drop(runtime);

    // The next start shows the page as it was left.
    let host = host_with(Store::in_home(&folder), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    until(&mut runtime, "the app again", |runtime| {
        runtime.find("open-usage").is_some()
    });
    runtime.click("open-usage");
    until(&mut runtime, "the page", |runtime| {
        runtime.find("usage-machines-trigger").is_some()
    });
    let usage = &main_of(&runtime).usage;
    assert_eq!(usage.metric, Metric::Tokens);
    assert_eq!(usage.days(), 7);
    assert_eq!(usage.hidden(), [Provider::Claude]);
    drop(runtime);
    tokio.block_on(server.kill());
}
