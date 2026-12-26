//! The usage page: what is shown, and what its buttons ask of the server.

use rune::{Env, Key, KeyEvent};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::usage::Metric;
use talia_native::{SIZE, host_with};
use talia_native_client::usage::pools::REFRESH;
use talia_native_client::usage::{RATES, SUMMARY, iso};
use talia_native_client::{Action, Event, Refusal, Store};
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
    let mut elements = runtime.elements().into_iter();
    let found = elements.find(|one| one.key.as_deref() == Some("usage-figure"));
    found?.accessible_name
}

/// Presses what may stand further down the page.
fn click_down(runtime: &mut rune::Runtime<talia_native::app::App>, key: &str) {
    runtime.update(|_, tx| tx.scroll_into_view(key));
    settle(runtime);
    runtime.click(key);
}

#[test]
fn the_sidebar_opens_the_page_and_escape_closes_it() {
    let mut runtime = scene("tools");
    runtime.click("open-usage");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
    assert_eq!(asked(&runtime, SUMMARY), 1);
    // The limits and what was used are on one page, and both are read.
    assert_eq!(asked(&runtime, REFRESH), 1);
    let top = |key: &str| {
        let mut elements = runtime.elements().into_iter();
        let found = elements.find(|one| one.key.as_deref() == Some(key));
        found.map(|one| one.rect[1])
    };
    let (limits, spend) = (top("usage-limits"), top("usage-spend"));
    assert!(limits.is_some() && limits < spend, "{limits:?} {spend:?}");
    assert!(top("usage-days-7").is_some());
    assert!(top("usage-loading").is_some());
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

    click_down(&mut runtime, "usage-tokens");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).usage.metric, Metric::Tokens);
    let count = figure(&runtime).expect("a figure");
    assert!(!count.starts_with('$'), "{count}");

    click_down(&mut runtime, "usage-by-time");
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
fn a_models_row_opens_its_details_until_escape() {
    let mut runtime = scene("usage");
    click_down(&mut runtime, "usage-model-row-claude-claude-opus-5-5");
    settle(&mut runtime);
    assert!(runtime.find("usage-model-chart").is_some());
    let stats = runtime.elements().into_iter();
    let names: Vec<String> = stats.filter_map(|one| one.accessible_name).collect();
    assert!(
        names.iter().any(|one| one.starts_with("Cache hit: ")),
        "{names:?}"
    );
    // Escape closes the details, not the page.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("usage-model").is_none());
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));
}

#[test]
fn a_provider_left_out_counts_nowhere() {
    let mut runtime = scene("usage");
    let all = figure(&runtime).expect("a figure");
    runtime.click("usage-providers-trigger");
    settle(&mut runtime);
    runtime.click("usage-providers-claude");
    settle(&mut runtime);
    assert!(runtime.find("usage-provider-claude").is_none());
    assert!(runtime.find("usage-provider-codex").is_some());
    assert_ne!(figure(&runtime).expect("a figure"), all);
    // The list stays open for the next choice, and the limits leave it out too.
    runtime.click("usage-providers-claude");
    settle(&mut runtime);
    assert_eq!(figure(&runtime).expect("a figure"), all);
}

#[test]
fn the_limits_are_pooled_and_read_anew_when_asked() {
    let mut runtime = scene("usage-limits");
    let spoken = |runtime: &rune::Runtime<talia_native::app::App>, start: &str| {
        let names = runtime
            .elements()
            .into_iter()
            .filter_map(|one| one.accessible_name);
        names.into_iter().find(|name| name.starts_with(start))
    };
    assert!(runtime.find("usage-pool-claudeAgent").is_some());
    assert!(runtime.find("usage-pool-codex").is_some());
    // Two logins of Claude stand side by side, the one that resets first in front.
    assert_eq!(
        spoken(&runtime, "Work: 38% left").as_deref(),
        Some("Work: 38% left, resets in 2h 12m, 44% of the window left")
    );
    assert!(spoken(&runtime, "Spare: 92% left").is_some());
    assert!(spoken(&runtime, "Codex: 77% left").is_some_and(|one| one.ends_with("credit banked")));

    // The first answer is still out: a second read waits for it.
    assert_eq!(asked(&runtime, REFRESH), 1);
    runtime.click("usage-refresh");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, REFRESH), 1);
    let number = actions(&runtime).iter().find_map(|action| match action {
        Action::Call { number, call } if call.method == REFRESH => Some(*number),
        _ => None,
    });
    let answer = Ok(json!({"providers": []}));
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: number.expect("a read"),
        answer,
    });
    runtime.frame(FRAME);
    runtime.click("usage-refresh");
    settle(&mut runtime);
    let fresh: Vec<_> = actions(&runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == REFRESH => Some(call.payload.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        fresh,
        [
            json!({"limitsOnly": true, "fresh": false}),
            json!({"limitsOnly": true, "fresh": true})
        ]
    );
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
    assert_eq!(
        writes(&mut runtime, Ok(json!({}))),
        [
            ("claudeAgent".to_owned(), "allowed".to_owned()),
            ("codex".to_owned(), "denied".to_owned())
        ]
    );
}

/// The writes of the settings, by number: which agent, and what was said of it.
fn asked_to_write(runtime: &rune::Runtime<talia_native::app::App>) -> Vec<(u64, (String, String))> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "server.updateSettings" => {
                let mutation = &call.payload["providerInstanceMutation"];
                let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
                let said = (
                    word(&mutation["instanceId"]),
                    word(&mutation["instance"]["usageAccess"]),
                );
                Some((*number, said))
            }
            _ => None,
        })
        .collect()
}

/// Answers the writes one by one until no other follows, and says what each was.
fn writes(
    runtime: &mut rune::Runtime<talia_native::app::App>,
    answer: Result<Value, Refusal>,
) -> Vec<(String, String)> {
    let mut answered = 0;
    loop {
        let all = asked_to_write(runtime);
        let Some(&(number, _)) = all.get(answered) else {
            return all.into_iter().map(|(_, said)| said).collect();
        };
        answered += 1;
        heard(
            runtime,
            Event::Answered {
                number,
                answer: answer.clone(),
            },
        );
    }
}

fn heard(runtime: &mut rune::Runtime<talia_native::app::App>, event: Event) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(event);
    settle(runtime);
}

#[test]
fn a_press_does_not_answer_for_an_agent_that_has_turned_up_since() {
    let mut runtime = scene("usage-access");
    // Where the button is once the question has finished coming in.
    settle(&mut runtime);
    let (x, y) = runtime.find("usage-grant").expect("the button");
    // A third login, asked about by the summary, comes to the configuration just before the
    // press: the question has not been drawn with it.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut providers = main.server_config().value()["providers"].clone();
    providers.as_array_mut().expect("providers").push(json!({
        "instanceId": "claude_spare", "driver": "claudeAgent", "enabled": true,
    }));
    main.configured(&json!({"type": "providerStatuses",
        "payload": {"providers": providers}}));
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    let agents: Vec<String> = writes(&mut runtime, Ok(json!({})))
        .into_iter()
        .map(|(agent, _)| agent)
        .collect();
    assert_eq!(agents, ["claudeAgent", "codex"]);
    // The third is asked about next.
    assert_eq!(main_of(&runtime).usage_asks().len(), 3);
}

#[test]
fn answers_go_one_after_another_and_their_replies_are_not_the_settings() {
    let mut runtime = scene("usage-access");
    runtime.click("usage-grant");
    settle(&mut runtime);
    let first = asked_to_write(&runtime);
    assert_eq!(first.len(), 1, "the second waits for the first");
    let older = json!({"environmentName": "an older copy"});
    heard(
        &mut runtime,
        Event::Answered {
            number: first[0].0,
            answer: Ok(older),
        },
    );
    assert_eq!(asked_to_write(&runtime).len(), 2);
    let settings = main_of(&runtime).server_config().settings();
    assert!(settings["environmentName"] != "an older copy", "{settings}");
    assert!(settings.get("defaultRuntimeMode").is_some(), "{settings}");
}

#[test]
fn a_refused_save_is_said_in_the_question() {
    let mut runtime = scene("usage-access");
    runtime.click("usage-grant");
    settle(&mut runtime);
    let refused = Refusal {
        tag: "ServerSettingsError".to_owned(),
        text: "The file cannot be written.".to_owned(),
    };
    // Every one is tried, as in the web app.
    assert_eq!(writes(&mut runtime, Err(refused)).len(), 2);
    let said = runtime
        .elements()
        .into_iter()
        .find(|one| one.role == "alert")
        .and_then(|one| one.accessible_name);
    assert_eq!(
        said.as_deref(),
        Some("Could not save usage access: The file cannot be written.")
    );
    assert!(runtime.find("usage-access").is_some());
    // Not only in the screen's notices: the question is in front of them.
    assert!(runtime.find("usage-access-problem").is_some());
}

#[test]
fn a_session_that_could_not_be_looked_at_is_looked_at_again() {
    let mut runtime = scene("tools");
    runtime.click("open-usage");
    settle(&mut runtime);
    // The page asks, and other parts of the app may have asked before.
    let looks = |runtime: &rune::Runtime<talia_native::app::App>| {
        talia_native::usage_scenes::sessions_asked(main_of(runtime))
    };
    let first = looks(&runtime);
    for &number in &first {
        heard(
            &mut runtime,
            Event::Fetched {
                number,
                file: Err(Refusal {
                    tag: "NotReached".to_owned(),
                    text: "Not connected.".to_owned(),
                }),
            },
        );
    }
    let summary = actions(&runtime).iter().find_map(|action| match action {
        Action::Call { number, call } if call.method == SUMMARY => Some(*number),
        _ => None,
    });
    let answer = Ok(json!({"contractVersion": 6, "buckets": [], "sources": []}));
    heard(
        &mut runtime,
        Event::Answered {
            number: summary.expect("a read"),
            answer,
        },
    );
    assert_eq!(looks(&runtime).len(), first.len() + 1);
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
    // The limits are read by the same server, and it answers.
    until(&mut runtime, "the limits read", |runtime| {
        let main = runtime.state.main();
        runtime.find("usage-access").is_none()
            && main.is_some_and(|main| !main.usage.limits_refreshing())
    });
    until(&mut runtime, "the figures", |runtime| {
        figure(runtime).as_deref() == Some("$7.50")
    });
    assert!(runtime.find("usage-provider-claude").is_some());
    tokio.block_on(server.kill());
}

#[test]
fn a_cards_switch_changes_what_was_answered() {
    let mut runtime = scene("settings-provider");
    let press = |runtime: &mut rune::Runtime<talia_native::app::App>| {
        let switch = card_switch(runtime);
        runtime.click(&switch);
        settle(runtime);
    };
    press(&mut runtime);
    let first = asked_to_write(&runtime);
    assert_eq!(first.len(), 1);
    let (number, (instance, said)) = first[0].clone();
    assert_eq!(said, "allowed");
    // A second press while the first is being saved asks for nothing.
    press(&mut runtime);
    assert_eq!(asked_to_write(&runtime).len(), 1);
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "Not allowed here.".to_owned(),
    };
    heard(
        &mut runtime,
        Event::Answered {
            number,
            answer: Err(refused),
        },
    );
    assert!(runtime.find("provider-usage-access-problem").is_some());
    // Once the server says it is allowed, a press takes that back.
    let mut settings = main_of(&runtime).server_config().settings().clone();
    let driver = instance.clone();
    settings["providerInstances"][&instance] = json!({"driver": driver, "usageAccess": "allowed"});
    let main = runtime.state.main_mut().expect("the main screen");
    main.configured(&json!({"type": "settingsUpdated",
        "payload": {"settings": settings}}));
    settle(&mut runtime);
    press(&mut runtime);
    let all = asked_to_write(&runtime);
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].1, (instance, "denied".to_owned()));
    assert!(runtime.find("provider-usage-access-problem").is_none());
}

/// The settings the server has, changed as another window changed them.
fn elsewhere(runtime: &mut rune::Runtime<talia_native::app::App>, instance: &str, entry: Value) {
    let mut settings = main_of(runtime).server_config().settings().clone();
    settings["providerInstances"][instance] = entry;
    let main = runtime.state.main_mut().expect("the main screen");
    main.configured(&json!({"type": "settingsUpdated",
        "payload": {"settings": settings}}));
    settle(runtime);
}

#[test]
fn a_save_lost_with_the_connection_stays_said() {
    let mut runtime = scene("usage-access");
    let reads = asked(&runtime, SUMMARY);
    runtime.click("usage-deny");
    settle(&mut runtime);
    let lost = Refusal {
        tag: "NotReached".to_owned(),
        text: "The connection broke.".to_owned(),
    };
    writes(&mut runtime, Err(lost));
    // No read after it: refused as well, it would take the question and the words away.
    assert_eq!(asked(&runtime, SUMMARY), reads);
    assert!(runtime.find("usage-access-problem").is_some());
}

#[test]
fn each_answer_is_made_from_the_settings_as_they_then_are() {
    let mut runtime = scene("usage-access");
    runtime.click("usage-grant");
    settle(&mut runtime);
    elsewhere(
        &mut runtime,
        "codex",
        json!({"driver": "codex", "displayName": "Named elsewhere"}),
    );
    writes(&mut runtime, Ok(json!({})));
    let second = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == "server.updateSettings" => {
                Some(call.payload["providerInstanceMutation"].clone())
            }
            _ => None,
        })
        .expect("a write");
    assert_eq!(second["instanceId"], "codex");
    assert_eq!(second["instance"]["displayName"], "Named elsewhere");
}

#[test]
fn an_answer_given_in_another_window_meanwhile_is_left_alone() {
    let mut runtime = scene("usage-access");
    runtime.click("usage-grant");
    settle(&mut runtime);
    elsewhere(
        &mut runtime,
        "codex",
        json!({"driver": "codex", "usageAccess": "denied"}),
    );
    let written = writes(&mut runtime, Ok(json!({})));
    assert_eq!(written, [("claudeAgent".to_owned(), "allowed".to_owned())]);
    // Nothing is left counted as being saved: the question can be answered again.
    runtime.click("usage-grant");
    settle(&mut runtime);
    assert_eq!(asked_to_write(&runtime).len(), 2);
}

#[test]
fn the_limits_refresh_looks_at_the_session_again() {
    let mut runtime = scene("tools");
    runtime.click("open-usage");
    settle(&mut runtime);
    // The page asks, and other parts of the app may have asked before.
    let looks = |runtime: &rune::Runtime<talia_native::app::App>| {
        talia_native::usage_scenes::sessions_asked(main_of(runtime))
    };
    let first = looks(&runtime);
    for &number in &first {
        heard(
            &mut runtime,
            Event::Fetched {
                number,
                file: Err(Refusal {
                    tag: "NotReached".to_owned(),
                    text: "Not connected.".to_owned(),
                }),
            },
        );
    }
    let read = actions(&runtime).iter().find_map(|action| match action {
        Action::Call { number, call } if call.method == REFRESH => Some(*number),
        _ => None,
    });
    heard(
        &mut runtime,
        Event::Answered {
            number: read.expect("the read of the limits"),
            answer: Ok(json!({"providers": []})),
        },
    );
    assert_eq!(looks(&runtime).len(), first.len());
    runtime.click("usage-refresh");
    settle(&mut runtime);
    assert_eq!(looks(&runtime).len(), first.len() + 1);
}

/// The key of the switch on the card that is shown.
fn card_switch(runtime: &rune::Runtime<talia_native::app::App>) -> String {
    let picked = main_of(runtime).picked_provider().expect("a provider");
    format!("provider-usage-access-{picked}")
}

/// The server's providers, changed by `change`, as the configuration's stream says them.
fn logins(runtime: &mut rune::Runtime<talia_native::app::App>, change: impl Fn(&mut Vec<Value>)) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut providers = main.server_config().value()["providers"].clone();
    change(providers.as_array_mut().expect("providers"));
    main.configured(&json!({"type": "providerStatuses",
        "payload": {"providers": providers}}));
}

fn spare_login() -> Value {
    json!({"instanceId": "claude_spare", "driver": "claudeAgent", "enabled": true,
        "installed": true, "status": "ready", "auth": {"status": "authenticated"}})
}

#[test]
fn two_logins_without_a_name_do_not_read_alike_in_the_settings() {
    let mut runtime = scene("settings-providers");
    logins(&mut runtime, |all| {
        for one in all.iter_mut() {
            one.as_object_mut()
                .expect("a provider")
                .remove("displayName");
        }
        all.push(spare_login());
    });
    let config = main_of(&runtime).server_config();
    let mut names: Vec<String> = talia_native_client::settings::providers(config)
        .into_iter()
        .filter(|one| one.driver == "claudeAgent")
        .map(|one| one.name)
        .collect();
    names.sort();
    assert_eq!(names, ["Claude", "Claude Spare"]);
}

#[test]
fn a_cards_address_is_shown_when_asked_for() {
    let mut runtime = scene("settings-provider");
    let picked = main_of(&runtime).picked_provider().expect("a provider");
    logins(&mut runtime, |all| {
        for one in all.iter_mut() {
            one["auth"] = json!({"status": "authenticated", "email": "someone@example.com"});
        }
    });
    settle(&mut runtime);
    let said = |runtime: &rune::Runtime<talia_native::app::App>| {
        runtime.elements().into_iter().any(|one| {
            one.accessible_name
                .is_some_and(|name| name.contains("Hide the account email"))
        })
    };
    assert!(!said(&runtime));
    runtime.click(&format!("provider-usage-email-{picked}"));
    settle(&mut runtime);
    assert!(said(&runtime));
}

#[test]
fn a_switch_held_while_its_login_goes_switches_no_other() {
    let mut runtime = scene("settings-provider");
    let picked = main_of(&runtime).picked_provider().expect("a provider");
    let (x, y) = runtime.find(&card_switch(&runtime)).expect("the switch");
    runtime.pointer_down(x, y);
    logins(&mut runtime, |all| {
        all.retain(|one| one["instanceId"] != picked.as_str());
    });
    settle(&mut runtime);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(asked_to_write(&runtime), []);
}

#[test]
fn allow_held_while_the_list_changes_answers_nothing() {
    let mut runtime = scene("usage-access");
    let (x, y) = runtime.find("usage-grant").expect("the button");
    runtime.pointer_down(x, y);
    logins(&mut runtime, |all| all.push(spare_login()));
    settle(&mut runtime);
    let (x, y) = runtime.find("usage-grant").expect("the button");
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(asked_to_write(&runtime), []);
}

#[test]
fn a_login_that_has_gone_is_not_written_anew() {
    let mut runtime = scene("settings-providers");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_usage_access("gone", "claudeAgent", true);
    settle(&mut runtime);
    assert_eq!(asked_to_write(&runtime), []);
}

fn card_problem(runtime: &rune::Runtime<talia_native::app::App>) -> Option<String> {
    runtime
        .elements()
        .into_iter()
        .find(|one| one.role == "alert")
        .and_then(|one| one.accessible_name)
}

#[test]
fn a_server_that_drops_the_setting_is_said() {
    let mut runtime = scene("settings-provider");
    let picked = main_of(&runtime).picked_provider().expect("a provider");
    let switch = card_switch(&runtime);
    runtime.click(&switch);
    settle(&mut runtime);
    let number = asked_to_write(&runtime)[0].0;
    let mut saved = json!({"providerInstances": {}});
    saved["providerInstances"][&picked] = json!({"driver": "codex"});
    let answer = Ok(saved);
    heard(&mut runtime, Event::Answered { number, answer });
    let said = card_problem(&runtime).expect("the words");
    assert!(said.contains("does not support this setting"), "{said}");
}

#[test]
fn a_cards_failure_goes_when_the_value_arrives_or_the_settings_open() {
    let mut runtime = scene("settings-provider");
    let picked = main_of(&runtime).picked_provider().expect("a provider");
    let switch = card_switch(&runtime);
    let fail = |runtime: &mut rune::Runtime<talia_native::app::App>, at: usize| {
        runtime.click(&switch);
        settle(runtime);
        let number = asked_to_write(runtime)[at].0;
        let answer = Err(Refusal {
            tag: "NotReached".to_owned(),
            text: "The connection broke.".to_owned(),
        });
        heard(runtime, Event::Answered { number, answer });
        assert!(card_problem(runtime).is_some());
    };
    fail(&mut runtime, 0);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(talia_native::app::settings::Page::Providers);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_provider(&picked);
    settle(&mut runtime);
    assert_eq!(card_problem(&runtime), None);
    fail(&mut runtime, 1);
    elsewhere(
        &mut runtime,
        &picked,
        json!({"driver": "codex", "usageAccess": "allowed"}),
    );
    assert_eq!(card_problem(&runtime), None);
}

#[test]
fn the_figures_are_read_once_a_failed_question_is_gone() {
    let mut runtime = scene("usage-access");
    let reads = asked(&runtime, SUMMARY);
    runtime.click("usage-deny");
    settle(&mut runtime);
    let answer = Err(Refusal {
        tag: "NotReached".to_owned(),
        text: "The connection broke.".to_owned(),
    });
    writes(&mut runtime, answer);
    elsewhere(
        &mut runtime,
        "claudeAgent",
        json!({"usageAccess": "denied"}),
    );
    assert_eq!(asked(&runtime, SUMMARY), reads, "one is still asked about");
    elsewhere(&mut runtime, "codex", json!({"usageAccess": "denied"}));
    assert_eq!(asked(&runtime, SUMMARY), reads + 1);
    assert!(runtime.find("usage-access-problem").is_none());
}

#[test]
fn a_login_removed_from_the_settings_first_is_not_written_anew() {
    // The card: the removal's settings have come, its list of providers not yet.
    let mut runtime = scene("settings-providers");
    logins(&mut runtime, |all| all.push(spare_login()));
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_usage_access("claude_spare", "claudeAgent", true);
    settle(&mut runtime);
    assert_eq!(asked_to_write(&runtime), []);

    // The question: the entry goes while the first answer is being saved.
    let mut runtime = scene("usage-access");
    logins(&mut runtime, |all| all.push(spare_login()));
    elsewhere(
        &mut runtime,
        "claude_spare",
        json!({"driver": "claudeAgent"}),
    );
    runtime.click("usage-grant");
    settle(&mut runtime);
    elsewhere(&mut runtime, "claude_spare", Value::Null);
    let agents: Vec<String> = writes(&mut runtime, Ok(json!({})))
        .into_iter()
        .map(|(agent, _)| agent)
        .collect();
    assert_eq!(agents, ["claudeAgent", "codex"]);
}

#[test]
fn a_refresh_the_session_may_not_ask_for_says_why() {
    let why = "The authenticated token is missing required scope: diagnostics:read.";
    let said = |tag: &str| {
        let mut runtime = scene("usage");
        // While the limits are read the button is off.
        let read = actions(&runtime).iter().find_map(|action| match action {
            Action::Call { number, call } if call.method == REFRESH => Some(*number),
            _ => None,
        });
        let number = read.expect("the read of the limits");
        let answer = Ok(json!({"providers": []}));
        heard(&mut runtime, Event::Answered { number, answer });
        runtime.click("usage-refresh");
        settle(&mut runtime);
        let number = actions(&runtime).iter().find_map(|action| match action {
            Action::Call { number, call } if call.method == RATES => Some(*number),
            _ => None,
        });
        let number = number.expect("the prices were asked for");
        let answer = Err(Refusal {
            tag: tag.to_owned(),
            text: why.to_owned(),
        });
        heard(&mut runtime, Event::Answered { number, answer });
        // The figures are counted all the same.
        assert!(asked(&runtime, SUMMARY) > 1);
        main_of(&runtime).notices_said()
    };
    let refused = said("EnvironmentAuthorizationError");
    let [(_, title, text)] = refused.as_slice() else {
        panic!("{refused:?}");
    };
    assert_eq!(title, "Model prices were not refreshed");
    assert_eq!(text.as_deref(), Some(why));
    // A price list that cannot be read for another reason says nothing, as the web app.
    assert_eq!(said("NotReached"), []);
}

fn part(runtime: &rune::Runtime<talia_native::app::App>, start: &str) -> String {
    let mut elements = runtime.elements().into_iter();
    let found = elements.find(|one| {
        let name = one.accessible_name.as_deref();
        one.key.is_some() && name.is_some_and(|name| name.starts_with(start))
    });
    found.and_then(|one| one.key).expect("a part of a bar")
}

fn reads(runtime: &rune::Runtime<talia_native::app::App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.text.as_deref() == Some(words))
}

#[test]
fn an_accounts_part_of_a_bar_opens_what_is_known_of_it() {
    let mut runtime = scene("usage-limits");
    let work = part(&runtime, "Work: 38% left");
    runtime.click(&work);
    settle(&mut runtime);
    let shown = |runtime: &rune::Runtime<talia_native::app::App>| {
        main_of(runtime).usage_segment().map(|(_, pressed)| pressed)
    };
    assert_eq!(shown(&runtime), Some(true));
    assert!(reads(&runtime, "44% left by now"));
    assert!(!runtime.elements().iter().any(|one| {
        let words = [one.text.as_deref(), one.accessible_name.as_deref()];
        words
            .into_iter()
            .flatten()
            .any(|words| words.contains("@example.com"))
    }));
    runtime.click("usage-segment-email");
    settle(&mut runtime);
    assert!((runtime.elements().iter()).any(|one| {
        one.text
            .as_deref()
            .is_some_and(|words| words.contains("@example.com"))
    }));
    // Escape closes the pop-up alone, and Return on the bar opens it again, without the address.
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    assert_eq!(shown(&runtime), None);
    assert!(runtime.find("usage").is_some());
    runtime.key(rune::KeyEvent::from(rune::Key::Enter));
    settle(&mut runtime);
    assert_eq!(shown(&runtime), Some(true));
    assert!(
        !main_of(&runtime).segment_address_shown(
            main_of(&runtime)
                .usage_segment()
                .map_or("", |(part, _)| part)
        )
    );
}

#[test]
fn a_credit_is_asked_about_from_the_pop_up() {
    let mut runtime = scene("usage-limits");
    let codex = part(&runtime, "Codex: 77% left");
    runtime.click(&codex);
    settle(&mut runtime);
    runtime.click("usage-segment-credit:0");
    settle(&mut runtime);
    assert!(main_of(&runtime).usage_segment().is_none());
    assert!(main_of(&runtime).credit_asked().is_some());
    let mut within = false;
    runtime.update(|_, tx| within = tx.focus_within("keep-credit"));
    assert!(within, "the question has the keyboard");
}

#[test]
fn a_part_of_a_bar_without_room_for_words_has_none_and_its_card_tells_them() {
    let looked = |width: f32| {
        let mut runtime =
            crate::scene_in("usage-limits", (width, 860.0), || talia_native::scenes::NOW);
        let elements = runtime.elements();
        let parts = elements.iter().filter_map(|one| {
            let key = one.key.as_deref()?;
            let named = key.starts_with("usage-limit-claudeAgent-");
            named.then(|| (key.to_owned(), one.rect[2], one.path.clone()))
        });
        let parts: Vec<(String, f32, String)> = parts.collect();
        assert!(parts.len() > 2);
        for (key, wide, path) in &parts {
            let mut under = elements.iter().filter(|one| one.path.starts_with(path));
            let words = under.any(|one| one.text.is_some());
            assert_eq!(words, *wide >= 72.0, "{key} is {wide} wide");
        }
        let (key, wide, _) = &parts[0];
        runtime.click(key);
        settle(&mut runtime);
        assert!(runtime.find("usage-segment-email").is_some());
        *wide
    };
    assert!(looked(1360.0) >= 72.0);
    assert!(looked(208.0) < 72.0);
}

/// The parts of the bars of Claude's accounts: how wide each is, what its words are and where, and
/// where the mark of its pace is.
type Part = (f32, Vec<(String, [f32; 4])>, Vec<[f32; 4]>);

fn parts_of_eight(width: f32) -> Vec<Part> {
    let runtime = crate::scene_in("usage-limits-eight", (width, 860.0), || {
        talia_native::scenes::NOW
    });
    let elements = runtime.elements();
    let parts = elements.iter().filter(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("usage-limit-claudeAgent-") && !key.ends_with(":pace")
    });
    let parts = parts.map(|part| {
        let within = |one: &&rune::ElementInfo| one.path.starts_with(&format!("{}/", part.path));
        let words = elements.iter().filter(within).filter_map(|one| {
            let words = one.text.as_deref()?;
            Some((words.to_owned(), one.rect))
        });
        let mark = elements
            .iter()
            .filter(within)
            .find(|one| one.key.as_deref().is_some_and(|key| key.ends_with(":pace")));
        let mark = mark.expect("the mark of the pace");
        let pieces = elements
            .iter()
            .filter(|one| one.path.starts_with(&format!("{}/", mark.path)));
        (
            part.rect[2],
            words.collect(),
            pieces.map(|one| one.rect).collect(),
        )
    });
    parts.collect()
}

#[test]
fn eight_accounts_have_no_cut_names_and_no_mark_over_a_word() {
    let wide = parts_of_eight(1360.0);
    assert_eq!(wide.len(), 16);
    for (width, words, marks) in &wide {
        assert!(*width >= 72.0);
        assert!(words[0].0.ends_with('%'), "only the share: {words:?}");
        assert!({ words.iter() }.all(|(words, _)| !words.starts_with("Claude")));
        assert_eq!(marks.len(), 2);
        for (word, at) in words {
            for mark in marks {
                let apart = mark[1] + mark[3] <= at[1] || at[1] + at[3] <= mark[1];
                assert!(apart, "{word} at {at:?}, the mark at {mark:?}");
            }
        }
    }
    for (width, words, _) in parts_of_eight(480.0) {
        assert!(width < 72.0);
        assert!(words.is_empty(), "{words:?}");
    }
}

/// The words of a window's row, the session's first, that are drawn at this width without a pointer
/// over anything.
fn drawn(scene: &str, width: f32, window: usize) -> Vec<String> {
    let runtime = crate::scene_in(scene, (width, 860.0), || talia_native::scenes::NOW);
    let elements = runtime.elements();
    let mut cards = elements.iter().filter(|one| {
        let key = one.key.as_deref().unwrap_or_default();
        key.starts_with("usage-card-claudeAgent-")
    });
    let card = cards.nth(window);
    let card = format!("{}/", card.expect("the window's row").path);
    let words = elements.iter().filter(|one| one.path.starts_with(&card));
    let words = words.filter(|one| one.text.is_some());
    let words = words.inspect(|one| {
        let [left, _, wide, _] = one.rect;
        assert!(!one.text_cut, "{scene} at {width}: {:?} is cut", one.text);
        assert!(
            left >= 0.0 && left + wide <= width,
            "{:?} is outside",
            one.text
        );
    });
    words.filter_map(|one| one.text.clone()).collect()
}

#[test]
fn every_accounts_reset_is_told_without_a_pointer() {
    // The session's of the made-up accounts: 20 minutes, and 31 more for each.
    let eight = [
        "20m", "51m", "1h 22m", "1h 53m", "2h 24m", "2h 55m", "3h 26m", "3h 57m",
    ];
    let widths = [
        1600.0, 1360.0, 1100.0, 1000.0, 960.0, 930.0, 900.0, 768.0, 600.0, 480.0, 390.0,
    ];
    for width in widths {
        // The week's times are the longer ones.
        let week = drawn("usage-limits-eight", width, 1);
        let resets = week.iter().filter(|one| one.starts_with("↻ ")).count();
        assert_eq!(resets, 8, "at {width}: {week:?}");
        for (scene, times) in [
            ("usage-limits-one", &eight[..1]),
            // The third has not begun, so nothing is said of it.
            ("usage-limits-three", &eight[..2]),
            ("usage-limits-eight", &eight[..]),
        ] {
            let words = drawn(scene, width, 0);
            let resets: Vec<_> = { words.iter() }
                .filter_map(|one| one.strip_prefix("↻ "))
                .collect();
            assert_eq!(resets, times, "{scene} at {width}: {words:?}");
        }
    }
}

#[test]
fn where_the_parts_have_no_words_a_list_names_the_accounts() {
    let words = drawn("usage-limits-eight", 480.0, 0);
    for name in ["Claude Work", "Claude Archive"] {
        assert!(words.iter().any(|one| one == name), "{name}: {words:?}");
    }
    assert_eq!({ words.iter() }.filter(|one| one.ends_with('%')).count(), 9);
}

#[test]
fn a_name_in_a_bar_stands_whole_or_not_at_all() {
    let mut seen = [false; 2];
    // Around the width from which "Spare" has room beside its share.
    for width in (232_u16..=288).step_by(4) {
        let size = (f32::from(width), 860.0);
        let runtime = crate::scene_in("usage-limits", size, || talia_native::scenes::NOW);
        let elements = runtime.elements();
        let bars = elements.iter().filter(|one| {
            { one.key.as_deref() }.is_some_and(|key| key.starts_with("usage-limit-claudeAgent-"))
        });
        for bar in bars {
            let under = format!("{}/", bar.path);
            let names = elements.iter().filter(|one| {
                one.path.starts_with(&under)
                    && matches!(one.text.as_deref(), Some("Work" | "Spare"))
            });
            let names: Vec<_> = names.collect();
            assert!({ names.iter() }.all(|one| !one.text_cut), "cut at {width}");
            if bar.rect[2] >= 72.0 {
                seen[usize::from(!names.is_empty())] = true;
            }
        }
    }
    assert_eq!(seen, [true, true], "without names, and with them");
}

#[test]
fn the_keyboard_alone_shows_an_accounts_card_and_leaves_none_open() {
    use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

    use crate::held_keys::{SPACE, has_the_keyboard, stroke, tab_to};

    static PASSED: AtomicI64 = AtomicI64::new(0);
    let clock = || talia_native::scenes::NOW + PASSED.load(SeqCst);
    let mut runtime = crate::scene_in("usage-limits", SIZE, clock);
    let open = |runtime: &rune::Runtime<talia_native::app::App>| {
        let segment = main_of(runtime).usage_segment();
        segment.map(|(part, pressed)| (part.to_owned(), pressed))
    };
    // A person's Tab: a card that is left is gone by the next one.
    let tab = |runtime: &mut rune::Runtime<talia_native::app::App>| {
        stroke(runtime, rune::PhysicalKeyCode::Tab, false);
        PASSED.fetch_add(500, SeqCst);
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    };
    tab_to(&mut runtime, "usage-limit-claudeAgent-");
    let (first, pressed) = open(&runtime).expect("the card of the first account");
    assert!(!pressed);
    stroke(&mut runtime, SPACE, false);
    assert_eq!(open(&runtime), Some((first.clone(), true)));
    // Escape gives the keyboard back and opens nothing.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(open(&runtime), None);
    assert!(has_the_keyboard(&runtime, "usage-limit-claudeAgent-"));
    // Tab goes on to the next account, and only that one's card is open.
    tab(&mut runtime);
    let (second, pressed) = open(&runtime).expect("the card of the second account");
    assert!(second != first && !pressed);

    // In the pop-up of one with a banked credit Tab reaches its button.
    for _ in 0..20 {
        if has_the_keyboard(&runtime, "usage-limit-codex-") {
            break;
        }
        tab(&mut runtime);
    }
    stroke(&mut runtime, SPACE, false);
    let (codex, pressed) = open(&runtime).expect("the pop-up");
    assert!(pressed);
    for _ in 0..5 {
        if has_the_keyboard(&runtime, "usage-segment-credit:0") {
            break;
        }
        tab(&mut runtime);
        assert_eq!(open(&runtime), Some((codex.clone(), true)));
    }
    assert!(has_the_keyboard(&runtime, "usage-segment-credit:0"));
    // Past its last control it is closed.
    tab(&mut runtime);
    assert!(!open(&runtime).is_some_and(|(_, pressed)| pressed));
}

#[test]
fn a_press_on_the_part_whose_card_a_press_opened_closes_it() {
    let mut runtime = scene("usage-limits");
    let open = |runtime: &rune::Runtime<talia_native::app::App>| {
        main_of(runtime).usage_segment().map(|(_, pressed)| pressed)
    };
    let work = part(&runtime, "Work: 38% left");
    for shown in [Some(true), None, Some(true), None] {
        runtime.click(&work);
        settle(&mut runtime);
        assert_eq!(open(&runtime), shown);
    }
}
