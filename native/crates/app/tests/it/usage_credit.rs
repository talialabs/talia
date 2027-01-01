//! Using a banked reset credit, with scripted answers only.

use std::cell::RefCell;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::usage_segment::part_of;
use talia_native::app::{App, Main, Server};
use talia_native::{scenes, usage_scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::usage::pools::REFRESH;
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};
use tempfile::TempDir;

use crate::double_press::{self, middle, places, wait};
use crate::held_keys::has_the_keyboard;
use crate::window::{actions, main_of};
use crate::{SIZE, scene_with, settle};

thread_local! {
    static FOLDERS: RefCell<Vec<TempDir>> = const { RefCell::new(Vec::new()) };
}

/// A lock is written down, so each scene here has a folder of its own.
pub(crate) fn scene_timed(name: &str, clock: fn() -> i64) -> Runtime<App> {
    let folder = tempfile::tempdir().expect("a folder");
    let runtime = scene_with(folder.path().to_owned(), name, SIZE, clock);
    FOLDERS.with_borrow_mut(|all| all.push(folder));
    runtime
}

fn scene(name: &str) -> Runtime<App> {
    scene_timed(name, || scenes::NOW)
}

const CONSUME: &str = "provider.consumeResetCredit";

fn main_of_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

pub(crate) fn sent(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let found = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.collect()
}

pub(crate) fn answer(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let number = sent(runtime, method).last().expect("a call").0;
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: value,
    });
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// Opens the pop-up of the login that offer `at` is of, over its first bar, and presses its
/// credit's button there.
pub(crate) fn press_credit(runtime: &mut Runtime<App>, at: usize) {
    let key = credit_button(runtime, at);
    press(runtime, &key);
}

/// Opens that pop-up. The key of the button.
fn credit_button(runtime: &mut Runtime<App>, at: usize) -> String {
    let offer = runtime.state.credit_offers().swap_remove(at);
    let card = format!("usage-card-{}-", offer.driver);
    let windows: Vec<String> = (runtime.elements().iter())
        .filter_map(|one| Some(one.key.as_deref()?.strip_prefix(&card)?.to_owned()))
        .collect();
    let key = format!("usage-segment-credit:{at}");
    for window in windows {
        let main = main_of_mut(runtime);
        main.close_segment();
        main.press_segment(&part_of(&offer.driver, &window, &offer.login));
        settle(runtime);
        if runtime.find(&key).is_some() {
            return key;
        }
    }
    panic!("no bar has a part of offer {at}");
}

fn waits(runtime: &Runtime<App>, at: usize) -> bool {
    let offer = &runtime.state.credit_offers()[at];
    runtime.state.credit_held(offer).is_some()
}

fn confirm_key(runtime: &Runtime<App>) -> String {
    let asked = main_of(runtime).credit_asked().expect("a question");
    format!("confirm-credit:{}:{}", asked.machine, asked.input)
}

fn use_the_first(runtime: &mut Runtime<App>) {
    press_credit(runtime, 0);
    let key = confirm_key(runtime);
    confirm(runtime, &key);
}

/// Presses "Use credit" once its question has stood for longer than a double click takes.
fn confirm(runtime: &mut Runtime<App>, key: &str) {
    wait(runtime, 1.1);
    press(runtime, key);
}

#[test]
fn a_credit_is_asked_about_first_and_sent_once() {
    let mut runtime = scene("usage-limits");
    press_credit(&mut runtime, 0);
    assert!(sent(&runtime, CONSUME).is_empty());
    press(&mut runtime, "keep-credit");
    assert!(main_of(&runtime).credit_asked().is_none());
    use_the_first(&mut runtime);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
    assert!(sent(&runtime, CONSUME)[0].1["instanceId"].is_string());
    // While it is not answered there is nothing to press.
    press_credit(&mut runtime, 0);
    assert!(main_of(&runtime).credit_asked().is_none());
    answer(&mut runtime, CONSUME, Ok(json!({"outcome": "reset"})));
    assert_eq!(
        main_of(&runtime).credit_said(),
        Some("Reset applied. Your windows have cleared.")
    );
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

/// The first credit is sent and no answer comes. The scene's own read is answered first, so that
/// the person can refresh.
fn lose_the_first(runtime: &mut Runtime<App>, meanwhile: impl Fn(&mut Runtime<App>)) {
    answer_reads(runtime);
    use_the_first(runtime);
    meanwhile(runtime);
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "gone".to_owned(),
    };
    answer(runtime, CONSUME, Err(lost));
    let said = main_of(runtime).credit_said().expect("words");
    assert!(said.contains("may have been used"), "{said}");
    answer_reads(runtime);
}

pub(crate) fn answer_reads(runtime: &mut Runtime<App>) {
    if !sent(runtime, REFRESH).is_empty() {
        answer(runtime, REFRESH, Ok(json!({"providers": []})));
    }
}

fn checked(runtime: &mut Runtime<App>, at: &'static str) {
    reported(runtime, |provider| {
        provider["usageLimits"]["checkedAt"] = json!(at);
    });
}

fn held(runtime: &mut Runtime<App>) -> bool {
    press_credit(runtime, 0);
    let held = main_of(runtime).credit_asked().is_none();
    main_of_mut(runtime).keep_credit();
    main_of_mut(runtime).close_segment();
    settle(runtime);
    held
}

/// The person refreshes, and the answer lists the providers, each changed by `change`.
fn refresh(runtime: &mut Runtime<App>, change: impl Fn(&mut Value)) {
    press(runtime, "usage-refresh");
    let asked = sent(runtime, REFRESH).pop().expect("a refresh").1;
    let mut providers = main_of(runtime).server_config().value()["providers"].clone();
    for provider in providers.as_array_mut().expect("providers") {
        change(provider);
    }
    // A full check, where a lock may open.
    assert_eq!(asked["fresh"], true);
    answer(runtime, REFRESH, Ok(json!({"providers": providers})));
}

/// As a check leaves an instance whose limits it read.
fn read_at(at: &'static str) -> impl Fn(&mut Value) {
    move |provider| {
        provider["checkedAt"] = json!(at);
        provider["usageLimits"]["checkedAt"] = json!(at);
    }
}

#[test]
fn a_turns_report_opens_nothing_and_a_late_refresh_does() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    lose_the_first(&mut runtime, |_| ());
    assert!(waits(&runtime, 0));
    // A running turn's report: a newer time over the same count.
    checked(&mut runtime, "2099-01-01T00:00:00.000Z");
    assert!(held(&mut runtime));
    // A refresh so soon may have read before the redemption was done.
    refresh(&mut runtime, read_at("2099-01-02T00:00:00.000Z"));
    assert!(held(&mut runtime));
    PASSED.store(61_000, SeqCst);
    // The answer comes first and the configuration has the limits only later.
    refresh(&mut runtime, read_at("2099-01-03T00:00:00.000Z"));
    assert!(!held(&mut runtime));
    assert_eq!(
        sent(&runtime, REFRESH).pop().expect("sent").1["limitsOnly"],
        Value::Null
    );
    reported(&mut runtime, read_at("2099-01-03T00:00:00.000Z"));
    assert!(!held(&mut runtime));
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

#[test]
fn a_failed_read_opens_nothing() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    lose_the_first(&mut runtime, |runtime| {
        checked(runtime, "2099-01-01T00:00:00.000Z");
    });
    assert!(held(&mut runtime));
    PASSED.store(61_000, SeqCst);
    // The check keeps the old limits, and a turn's report makes their time newer.
    checked(&mut runtime, "2099-01-02T00:00:00.000Z");
    refresh(&mut runtime, |provider| {
        provider["checkedAt"] = json!("2099-01-03T00:00:00.000Z");
        provider["usageLimits"]["checkedAt"] = json!("2099-01-04T00:00:00.000Z");
    });
    assert!(held(&mut runtime));
    refresh(&mut runtime, |provider| {
        read_at("2099-01-05T00:00:00.000Z")(provider);
        provider["usageLimits"]["unavailable"] = json!({"reason": "probeFailed"});
    });
    assert!(waits(&runtime, 0));
}

#[test]
fn only_a_persons_refresh_opens() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    lose_the_first(&mut runtime, |_| ());
    PASSED.store(61_000, SeqCst);
    reported(&mut runtime, |provider| {
        if provider["driver"] == "codex" {
            read_at("2099-01-01T00:00:00.000Z")(provider);
            provider["usageLimits"]["resetCredits"]["availableCount"] = json!(1);
        }
    });
    assert!(held(&mut runtime));
}

#[test]
fn a_refresh_soon_after_the_redemption_ended_does_not_open() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    // The answer is given up on long after sending.
    lose_the_first(&mut runtime, |_| PASSED.store(100_000, SeqCst));
    PASSED.store(130_000, SeqCst);
    refresh(&mut runtime, read_at("2099-01-01T00:00:00.000Z"));
    assert!(held(&mut runtime));
    PASSED.store(161_000, SeqCst);
    refresh(&mut runtime, read_at("2099-01-02T00:00:00.000Z"));
    assert!(!held(&mut runtime));
}

#[test]
fn another_login_on_the_same_instance_is_free() {
    let mut runtime = scene("usage-limits");
    lose_the_first(&mut runtime, |_| ());
    let signed_in = |email: &'static str| {
        move |provider: &mut Value| {
            if provider["driver"] == "codex" {
                provider["auth"]["email"] = json!(email);
            }
        }
    };
    reported(&mut runtime, signed_in("other@example.org"));
    assert!(!held(&mut runtime));
    assert!(!waits(&runtime, 0));
    reported(&mut runtime, signed_in("codex@example.com"));
    assert!(held(&mut runtime));
    assert!(waits(&runtime, 0));
}

#[test]
fn a_lock_holds_its_own_login_alone() {
    let mut runtime = scene("usage-limits");
    reported(&mut runtime, |provider| {
        if provider["instanceId"] == "claudeAgent" {
            provider["usageLimits"]["resetCredits"] = json!({"availableCount": 1});
        }
    });
    lose_the_first(&mut runtime, |_| ());
    assert!(held(&mut runtime));
    press_credit(&mut runtime, 1);
    let key = confirm_key(&runtime);
    confirm(&mut runtime, &key);
    assert_eq!(sent(&runtime, CONSUME).len(), 2);
    assert_ne!(sent(&runtime, CONSUME)[0].1, sent(&runtime, CONSUME)[1].1);
}

/// The server's word on the providers, each changed by `change`.
pub(crate) fn reported(runtime: &mut Runtime<App>, change: impl Fn(&mut Value)) {
    let main = main_of_mut(runtime);
    let mut providers = main.server_config().value()["providers"].clone();
    for provider in providers.as_array_mut().expect("providers") {
        change(provider);
    }
    main.configured(&json!({"type": "providerStatuses", "payload": {"providers": providers}}));
    settle(runtime);
}

#[test]
fn a_question_is_not_answered_for_another_login() {
    let mut runtime = scene("usage-credit");
    let asked = main_of(&runtime)
        .credit_asked()
        .expect("a question")
        .clone();
    // The same instance, signed in to another account with as many credits.
    reported(&mut runtime, |provider| {
        provider["auth"]["email"] = json!("other@example.org");
    });
    runtime.state.use_credit();
    settle(&mut runtime);
    assert!(sent(&runtime, CONSUME).is_empty(), "{asked:?}");
    assert_eq!(
        main_of(&runtime).credit_said(),
        Some("The limits have changed. Nothing was sent.")
    );
}

#[test]
fn leaving_the_page_forgets_the_question() {
    let mut runtime = scene("usage-credit");
    let main = main_of_mut(&mut runtime);
    main.close_page();
    main.open_usage(scenes::NOW);
    settle(&mut runtime);
    assert!(main_of(&runtime).credit_asked().is_none());
}

#[test]
fn a_question_about_limits_that_changed_sends_nothing() {
    let mut runtime = scene("usage-credit");
    let key = confirm_key(&runtime);
    main_of_mut(&mut runtime)
        .configured(&json!({"type": "providerStatuses", "payload": {"providers": []}}));
    settle(&mut runtime);
    assert!(runtime.find(&key).is_none());
    runtime.state.use_credit();
    settle(&mut runtime);
    assert!(sent(&runtime, CONSUME).is_empty());
}

#[test]
fn a_managed_policy_leaves_the_credits() {
    let mut runtime = scene("usage-limits");
    let main = main_of_mut(&mut runtime);
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] =
        json!({"organization": "Example Corp", "lockedSettings": ["providerInstances"]});
    main.set_config(&config);
    settle(&mut runtime);
    press_credit(&mut runtime, 0);
    assert!(main_of(&runtime).credit_asked().is_none());
}

#[test]
fn the_pop_up_that_says_why_a_credit_cannot_be_used_has_the_keyboard() {
    let mut runtime = scene("usage-limits");
    let main = main_of_mut(&mut runtime);
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] =
        json!({"organization": "Example Corp", "lockedSettings": ["providerInstances"]});
    main.set_config(&config);
    settle(&mut runtime);
    let offer = runtime.state.credit_offers().swap_remove(0);
    runtime.state.wish_credit(offer.input);
    settle(&mut runtime);
    let open = main_of(&runtime).usage_segment();
    assert!(open.is_some_and(|(_, pressed)| pressed));
    let within = has_the_keyboard(&runtime, "usage-segment-body");
    assert!(within, "the pop-up has the keyboard");
}

/// "Desk", shown, and "Tower", both with the same instances. Each of `told` is when the machine's
/// limits were read and whose its Codex is.
fn two_machines(told: [(&str, &str); 2]) -> Runtime<App> {
    set_up(scene("usage-many"), told)
}

pub(crate) fn set_up(mut runtime: Runtime<App>, told: [(&str, &str); 2]) -> Runtime<App> {
    for (machine, (at, email)) in told.into_iter().enumerate() {
        let mut providers = usage_scenes::providers();
        for provider in providers.as_array_mut().expect("providers") {
            provider["usageLimits"]["checkedAt"] = json!(at);
            if provider["driver"] == "codex" {
                provider["auth"]["email"] = json!(email);
            }
        }
        let main = if machine == 0 {
            main_of_mut(&mut runtime)
        } else {
            tower(&mut runtime)
        };
        main.configured(&json!({"type": "providerStatuses", "payload": {"providers": providers}}));
    }
    runtime.state.refresh_all_limits(scenes::NOW);
    usage_scenes::session(main_of_mut(&mut runtime));
    usage_scenes::session(tower(&mut runtime));
    settle(&mut runtime);
    runtime
}

pub(crate) fn tower(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.scripted_aside("env-tower").expect("Tower")
}

fn consumed_by_tower(runtime: &mut Runtime<App>) -> Vec<(u64, Value)> {
    let Server::Scripted(actions) = &tower(runtime).server else {
        panic!("a scripted server");
    };
    let found = actions.iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == CONSUME => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    found.collect()
}

const EARLIER: &str = "2026-12-23T08:00:00.000Z";
const LATER: &str = "2026-12-23T09:00:00.000Z";

#[test]
fn an_account_of_two_machines_is_redeemed_on_the_one_that_read_it_last() {
    let email = "codex@example.com";
    let mut runtime = two_machines([(EARLIER, email), (LATER, email)]);
    use_the_first_offer(&mut runtime, 0);
    assert!(sent(&runtime, CONSUME).is_empty());
    let asked = consumed_by_tower(&mut runtime);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, json!({"instanceId": "codex"}));

    let mut runtime = two_machines([(LATER, email), (EARLIER, email)]);
    use_the_first_offer(&mut runtime, 0);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
    assert!(consumed_by_tower(&mut runtime).is_empty());
}

#[test]
fn two_accounts_under_one_instance_id_are_spent_and_locked_apart() {
    let mut runtime = two_machines([(EARLIER, "desk@example.com"), (LATER, "tower@example.com")]);
    use_the_first_offer(&mut runtime, 1);
    assert!(sent(&runtime, CONSUME).is_empty());
    let number = consumed_by_tower(&mut runtime)[0].0;
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "gone".to_owned(),
    };
    tower(&mut runtime).heard(Event::Answered {
        number,
        answer: Err(lost),
    });
    settle(&mut runtime);
    assert!(waits(&runtime, 1));
    assert!(!waits(&runtime, 0));
    use_the_first_offer(&mut runtime, 0);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
    assert_eq!(consumed_by_tower(&mut runtime).len(), 1);
}

fn use_the_first_offer(runtime: &mut Runtime<App>, at: usize) {
    press_credit(runtime, at);
    let asked = runtime.state.main().and_then(Main::credit_asked);
    let asked = asked.expect("a question");
    let key = format!("confirm-credit:{}:{}", asked.machine, asked.input);
    confirm(runtime, &key);
}

fn lose_towers(runtime: &mut Runtime<App>) {
    let number = consumed_by_tower(runtime)[0].0;
    let lost = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "gone".to_owned(),
    };
    tower(runtime).heard(Event::Answered {
        number,
        answer: Err(lost),
    });
    settle(runtime);
}

fn refreshes(main: &Main) -> usize {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    (actions.iter())
        .filter(|one| matches!(one, Action::Call { call, .. } if call.method == REFRESH))
        .count()
}

const SHARED: &str = "codex@example.com";

#[test]
fn removing_the_machine_keeps_its_lock_until_a_late_refresh_elsewhere() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let timed = scene_timed("usage-many", || scenes::NOW + PASSED.load(SeqCst));
    let mut runtime = set_up(timed, [(EARLIER, SHARED), (LATER, SHARED)]);
    answer_reads(&mut runtime);
    use_the_first_offer(&mut runtime, 0);
    assert_eq!(consumed_by_tower(&mut runtime).len(), 1);
    // Removed while the redemption is on its way.
    runtime.update(|app, tx| app.remove_machine("env-tower", tx));
    settle(&mut runtime);
    assert!(runtime.state.scripted_aside("env-tower").is_none());
    assert!(waits(&runtime, 0));
    assert!(held(&mut runtime));
    refresh(&mut runtime, read_at("2099-01-01T00:00:00.000Z"));
    assert!(held(&mut runtime));
    // Paired again, it finds the lock.
    talia_native::usage_many_scenes::answered(&mut runtime.state, false);
    let mut runtime = set_up(runtime, [(EARLIER, SHARED), (LATER, SHARED)]);
    assert!(waits(&runtime, 0));
    runtime.update(|app, tx| app.remove_machine("env-tower", tx));
    settle(&mut runtime);
    PASSED.store(61_000, SeqCst);
    answer_reads(&mut runtime);
    refresh(&mut runtime, read_at("2099-01-02T00:00:00.000Z"));
    assert!(!held(&mut runtime));
}

#[test]
fn a_shared_login_stays_held_when_its_key_changes() {
    let mut runtime = two_machines([(EARLIER, SHARED), (LATER, SHARED)]);
    // Only Tower says which workspace; Desk's row borrows it while Tower is ticked.
    let mut providers = tower(&mut runtime).server_config().value()["providers"].clone();
    for provider in providers.as_array_mut().expect("providers") {
        if provider["driver"] == "codex" {
            provider["auth"]["workspaceId"] = json!("ws");
        }
    }
    tower(&mut runtime)
        .configured(&json!({"type": "providerStatuses", "payload": {"providers": providers}}));
    answer_reads(&mut runtime);
    settle(&mut runtime);
    use_the_first_offer(&mut runtime, 0);
    lose_towers(&mut runtime);
    runtime.state.toggle_usage_machine("env-tower");
    settle(&mut runtime);
    assert!(waits(&runtime, 0));
    assert!(held(&mut runtime));
    assert!(sent(&runtime, CONSUME).is_empty());
    // The refresh reaches the machine that holds the lock, ticked or not.
    let before = refreshes(tower(&mut runtime));
    answer_reads(&mut runtime);
    let own = tower(&mut runtime);
    let pending: Vec<u64> = match &own.server {
        Server::Scripted(actions) => (actions.iter())
            .filter_map(|one| match one {
                Action::Call { number, call } if call.method == REFRESH => Some(*number),
                _ => None,
            })
            .collect(),
        _ => panic!("a scripted server"),
    };
    for number in pending {
        own.heard(Event::Answered {
            number,
            answer: Ok(json!({"providers": []})),
        });
    }
    settle(&mut runtime);
    press(&mut runtime, "usage-refresh");
    assert!(refreshes(tower(&mut runtime)) > before);
}

#[test]
fn an_applied_reset_is_read_again_on_every_machine_with_the_login() {
    let mut runtime = two_machines([(EARLIER, SHARED), (LATER, SHARED)]);
    use_the_first_offer(&mut runtime, 0);
    let number = consumed_by_tower(&mut runtime)[0].0;
    let desk = refreshes(main_of(&runtime));
    let other = refreshes(tower(&mut runtime));
    tower(&mut runtime).heard(Event::Answered {
        number,
        answer: Ok(json!({"outcome": "reset"})),
    });
    runtime.state.credit_tick();
    assert!(refreshes(main_of(&runtime)) > desk);
    assert!(refreshes(tower(&mut runtime)) > other);
}

#[test]
fn another_machine_opens_it_while_the_sending_one_is_away() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let timed = scene_timed("usage-many", || scenes::NOW + PASSED.load(SeqCst));
    let mut runtime = set_up(timed, [(EARLIER, SHARED), (LATER, SHARED)]);
    answer_reads(&mut runtime);
    use_the_first_offer(&mut runtime, 0);
    lose_towers(&mut runtime);
    tower(&mut runtime).view.connection = Connection::Connecting { failures: 1 };
    assert!(held(&mut runtime));
    PASSED.store(61_000, SeqCst);
    answer_reads(&mut runtime);
    refresh(&mut runtime, read_at("2099-01-01T00:00:00.000Z"));
    assert!(!held(&mut runtime));
}

fn told(runtime: &Runtime<App>) -> Option<(String, String)> {
    let mut elements = runtime.elements().into_iter();
    let one = elements.find(|one| {
        let key = one.key.as_deref();
        key.is_some_and(|key| key.starts_with("credit-told:"))
    })?;
    Some((one.accessible_name?, one.path))
}

#[test]
fn what_came_of_a_credit_stands_under_its_bar_and_a_sure_no_can_be_pressed_again() {
    let mut runtime = scene("usage-limits");
    answer_reads(&mut runtime);
    let codex = runtime.state.credit_offers().swap_remove(0);
    use_the_first(&mut runtime);
    let (words, path) = told(&runtime).expect("that it is on its way");
    assert_eq!(words, format!("{}: Using reset credit…", codex.who));
    assert!(path.contains("usage-card-codex-"), "{path}");
    let refused = |text: &str| {
        Err(Refusal {
            tag: "ProviderSetupError".to_owned(),
            text: text.to_owned(),
        })
    };
    let no = "This provider is disabled.";
    answer(&mut runtime, CONSUME, refused(no));
    let (words, path) = told(&runtime).expect("the refusal");
    assert_eq!(words, format!("{}: {no}", codex.who));
    assert!(path.contains("usage-card-codex-"), "{path}");
    // Nothing was used: the next one goes out at once.
    use_the_first(&mut runtime);
    assert_eq!(sent(&runtime, CONSUME).len(), 2);
    answer(
        &mut runtime,
        CONSUME,
        refused("Codex could not redeem the reset credit."),
    );
    assert!(waits(&runtime, 0) && held(&mut runtime));
    let (words, _) = told(&runtime).expect("the refusal");
    assert!(words.contains("Refresh reads the limits again"), "{words}");
    assert_eq!(sent(&runtime, CONSUME).len(), 2);
}

#[test]
fn a_question_goes_when_the_credit_is_no_longer_offered_as_it_was() {
    let mut runtime = scene("usage-credit");
    assert!(runtime.find("reset-credit").is_some());
    // The time that is left goes on, and the question stays.
    reported(&mut runtime, |provider| {
        provider["usageLimits"]["resetCredits"]["nextExpiresAt"] =
            json!("2099-01-01T00:00:00.000Z");
    });
    assert!(runtime.find("reset-credit").is_some());
    reported(&mut runtime, |provider| {
        if provider["driver"] == "codex" {
            provider["usageLimits"]["resetCredits"] = json!({"availableCount": 2});
        }
    });
    assert!(runtime.find("reset-credit").is_none());
    let said = main_of(&runtime).credit_said();
    assert_eq!(said, Some("The limits have changed. Nothing was sent."));
}

/// The question has just come up, a tenth of a second ago. The key of "Use credit".
fn just_asked() -> (Runtime<App>, String) {
    let mut runtime = scene("usage-limits");
    let button = credit_button(&mut runtime, 0);
    runtime.click(&button);
    wait(&mut runtime, 0.1);
    let key = confirm_key(&runtime);
    (runtime, key)
}

#[test]
fn quick_presses_where_use_credit_comes_up_do_not_use_it() {
    let (mut runtime, key) = just_asked();
    let [x, y] = middle(places(&runtime, &key)[0]);
    // The row goes on for longer than the question has to stand.
    for _ in 0..12 {
        double_press::press(&mut runtime, [x, y]);
        wait(&mut runtime, 0.1);
        assert!(double_press::has(places(&runtime, &key)[0], [x, y]));
        assert!(sent(&runtime, CONSUME).is_empty());
    }
    wait(&mut runtime, 1.1);
    double_press::press(&mut runtime, [x, y]);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

#[test]
fn a_key_right_after_the_question_came_up_does_not_use_it() {
    let (mut runtime, key) = just_asked();
    let confirm = key.clone();
    runtime.update(move |_, tx| tx.focus(confirm, true));
    wait(&mut runtime, 0.1);
    runtime.key(KeyEvent::from(Key::Enter));
    wait(&mut runtime, 0.1);
    assert!(main_of(&runtime).credit_asked().is_some());
    assert!(sent(&runtime, CONSUME).is_empty());
    wait(&mut runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Enter));
    wait(&mut runtime, 0.1);
    assert_eq!(sent(&runtime, CONSUME).len(), 1);
}

#[test]
fn the_credit_of_the_list_over_the_field_is_asked_about_once_the_session_is_known() {
    // What the session may do, and whether that leads to the question.
    for (may, asks) in [(true, true), (false, false)] {
        let mut runtime = scene("limits-panel");
        crate::stands(&mut runtime);
        let elements = runtime.elements();
        let mut keys = elements.iter().filter_map(|one| one.key.clone());
        let button = keys.find(|key| key.contains(":credit:"));
        press(&mut runtime, &button.expect("the credit's button"));
        assert_eq!(
            main_of(&runtime).page(),
            Some(talia_native::app::pages::Page::Usage)
        );
        assert!(main_of(&runtime).credit_asked().is_none());
        main_of_mut(&mut runtime).may_manage(Some(may));
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).credit_asked().is_some(), asks);
        // Where it may not, the pop-up of the login is open and says so.
        assert_eq!(main_of(&runtime).usage_segment().is_some(), !asks);
        assert!(sent(&runtime, CONSUME).is_empty());
        if asks {
            // It came by itself: an Escape that was on its way does not take it back.
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
            assert!(main_of(&runtime).credit_asked().is_some());
            wait(&mut runtime, 1.1);
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
            assert!(main_of(&runtime).credit_asked().is_none());
        }
    }
}

#[test]
fn a_question_goes_with_the_machine_that_leaves_the_window() {
    let mut runtime = two_machines([
        ("2026-12-22T09:59:00.000Z", "one@example.com"),
        ("2026-12-22T09:58:00.000Z", "two@example.com"),
    ]);
    let mut machines = runtime.state.usage_machines().into_iter();
    let shown = machines.find(|one| one.shown).expect("the shown machine");
    let shown = shown.id.to_owned();
    press_credit(&mut runtime, 0);
    assert!(main_of(&runtime).credit_asked().is_some());
    runtime.update(|app, tx| app.show_workflows_of("env-tower", tx));
    settle(&mut runtime);
    let left = runtime.state.scripted_aside(&shown).expect("it is aside");
    assert!(left.credit_asked().is_none());
}

#[test]
fn a_wished_credit_of_a_login_that_another_machine_read_last_is_asked_about_there() {
    // Tower read the same account a minute later, so that its credit goes through Tower.
    let mut runtime = two_machines([
        ("2026-12-22T09:58:00.000Z", "one@example.com"),
        ("2026-12-22T09:59:00.000Z", "one@example.com"),
    ]);
    let offer = runtime.state.credit_offers().swap_remove(0);
    assert_eq!(offer.machine, "env-tower");
    // What the list over the field knows is this machine's own.
    runtime.state.wish_credit(offer.input.clone());
    settle(&mut runtime);
    let asked = main_of(&runtime).credit_asked().expect("a question");
    assert_eq!(asked.machine, "env-tower");
    assert!(sent(&runtime, CONSUME).is_empty());
}

#[test]
fn a_wished_credit_stays_the_kind_that_was_pressed() {
    let mut runtime = two_machines([
        ("2026-12-22T09:58:00.000Z", "one@example.com"),
        ("2026-12-22T09:59:00.000Z", "one@example.com"),
    ]);
    // Tower, which read the account last, offers `kinds` of its resets.
    let offers = |runtime: &mut Runtime<App>, kinds: &[&str]| {
        let told = |at: &str, kinds: &[&str]| {
            let options = kinds.iter().map(|kind| {
                json!({"creditId": kind, "label": kind, "availableCount": 1,
                    "description": format!("Clears the {kind} window.")})
            });
            let options: Vec<Value> = options.collect();
            let mut providers = usage_scenes::providers();
            let work = &mut providers[0]["usageLimits"];
            work["checkedAt"] = json!(at);
            work["resetCredits"] = json!({"availableCount": kinds.len(), "options": options});
            json!({"type": "providerStatuses", "payload": {"providers": providers}})
        };
        let both = ["session", "weekly"];
        main_of_mut(runtime).configured(&told("2026-12-22T09:58:00.000Z", &both));
        tower(runtime).configured(&told("2026-12-22T09:59:00.000Z", kinds));
        settle(runtime);
    };
    offers(&mut runtime, &["session", "weekly"]);
    let mut weekly = runtime.state.credit_offers().into_iter();
    let weekly = weekly.find(|one| one.input["creditId"] == "weekly");
    let weekly = weekly.expect("the reset of the week");
    assert_eq!(weekly.machine, "env-tower");
    runtime.state.wish_credit(weekly.input.clone());
    settle(&mut runtime);
    let asked = main_of(&runtime).credit_asked().expect("a question");
    assert_eq!(asked.input["creditId"], "weekly");
    assert_eq!(asked.machine, "env-tower");

    // With the other kind alone nothing is asked.
    press(&mut runtime, "keep-credit");
    offers(&mut runtime, &["session"]);
    runtime.state.wish_credit(weekly.input);
    settle(&mut runtime);
    assert!(main_of(&runtime).credit_asked().is_none());
    assert!(sent(&runtime, CONSUME).is_empty());
}
