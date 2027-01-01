//! Machines that ask to join the person's Talia Connect account: the message, the question and the
//! rows on the account's page. The account's service is a stand-in on this computer.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{LEAST_SIZE, SIZE};
use talia_native_client::connect::Decision;
use talia_native_client::connect::requests::{COMPARE, CONNECTING, HEADING, TITLE};

use crate::connect::{Stage, at_the_machine, signed_in, some_frames};
use crate::double_press::{has as holds, middle, wait};
use crate::server::until;
use crate::{FRAME, scene, scene_in, settle};

const LIST: &str = "/v1/client/host-requests";
/// By the wheel, to the top.
const TO_THE_TOP: f32 = 4_000.0;

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements().into_iter().filter(|one| !one.exiting);
    { all.filter_map(|one| one.text) }.any(|text| text.contains(words))
}

/// The key of the one element whose key begins so.
fn key_of(runtime: &Runtime<App>, begins: &str) -> String {
    let all = runtime.elements().into_iter().filter(|one| !one.exiting);
    let mut keys = all.filter_map(|one| one.key.filter(|key| key.starts_with(begins)));
    keys.next().unwrap_or_else(|| panic!("no {begins}"))
}

/// Presses a button of the message.
fn on_message(runtime: &mut Runtime<App>, key: &str) {
    let mut all = runtime.elements().into_iter().filter(|one| !one.exiting);
    let button = all.find(|one| one.key.as_deref() == Some(key) && one.path.contains("/notices"));
    runtime.click(&button.unwrap_or_else(|| panic!("no {key}")).path);
}

/// What was answered to machines, in turn.
fn answers(stage: &Stage) -> Vec<(String, Value)> {
    let said = stage.there.said.lock().expect("what was said");
    let all = said.iter().filter(|(path, _)| path.starts_with(LIST));
    all.cloned().collect()
}

/// The list of the service is asked for once more, and what came of it is drawn. Asked until the
/// service hears it: while the app's own look is under way, another one is not begun.
fn asked_again(stage: &Stage, runtime: &mut Runtime<App>) {
    let before = stage.there.count(LIST);
    until(runtime, "the list", |runtime| {
        runtime.state.ask_host_requests();
        stage.there.count(LIST) > before
    });
    some_frames(runtime);
}

/// The message about a machine that asks stands over the server's screen.
fn told(stage: &Stage) -> Runtime<App> {
    stage.there.asks("shed");
    let mut runtime = at_the_machine(stage);
    until(&mut runtime, "the message", |runtime| shows(runtime, TITLE));
    runtime
}

/// The question about it is open.
fn reviewed(stage: &Stage) -> Runtime<App> {
    let mut runtime = told(stage);
    on_message(&mut runtime, "action");
    until(&mut runtime, "the question", |runtime| {
        has(runtime, "join-question")
    });
    runtime
}

#[test]
fn a_machine_is_added_after_its_code_was_shown() {
    let stage = Stage::new();
    let mut runtime = told(&stage);
    assert!(shows(&runtime, "Reported name · shed"));
    assert!(!has(&runtime, "join-question"), "it opens by a press alone");
    on_message(&mut runtime, "action");
    until(&mut runtime, "the question", |runtime| {
        has(runtime, "join-add")
    });
    assert!(shows(&runtime, COMPARE));
    let code = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("join-code"))
        .and_then(|one| one.text);
    assert_eq!(code.expect("the code").len(), 9);

    // The second press of a double click on "Review" lets nothing in.
    runtime.click("join-add");
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);
    assert!(has(&runtime, "join-question"));

    wait(&mut runtime, 1.1);
    runtime.click("join-add");
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    let request = stage.there.waiting.lock().expect("who waits")[0].clone();
    let id = request["requestId"].as_str().expect("an id");
    let key = json!({"hostKeyThumbprint": request["hostKeyThumbprint"]});
    assert_eq!(answers(&stage), [(format!("{LIST}/{id}/approve"), key)]);
    some_frames(&mut runtime);
    assert!(!shows(&runtime, TITLE));
}

/// Nor does a key that was on its way when it opened, wherever the keyboard is.
#[test]
fn a_key_right_after_the_question_opened_adds_no_machine() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    runtime.update(|_, tx| tx.focus("join-add", true));
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);
    assert!(has(&runtime, "join-question"));
    wait(&mut runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    let all = answers(&stage);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].0.ends_with("/approve"), "{all:?}");
}

#[test]
fn return_lets_nothing_in_when_the_question_has_just_opened() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    wait(&mut runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    assert_eq!(answers(&stage), []);
}

/// Closing the message, "Not now", Escape and "Reject" all silence it for a day, over a new start.
#[test]
fn a_message_that_was_closed_is_not_said_again_for_a_day() {
    let ways: [fn(&mut Runtime<App>); 3] = [
        |runtime| on_message(runtime, "close"),
        |runtime| {
            on_message(runtime, "action");
            settle(runtime);
            wait(runtime, 1.1);
            runtime.key(KeyEvent::from(Key::Escape));
        },
        |runtime| {
            on_message(runtime, "action");
            settle(runtime);
            wait(runtime, 1.1);
            runtime.click("join-later");
        },
    ];
    for (at, close) in ways.into_iter().enumerate() {
        let stage = Stage::new();
        let mut runtime = told(&stage);
        close(&mut runtime);
        some_frames(&mut runtime);
        asked_again(&stage, &mut runtime);
        assert!(!shows(&runtime, TITLE), "{at}");
        assert!(!has(&runtime, "join-question"), "{at}");
        drop(runtime);

        let mut again = stage.app();
        until(&mut again, "the sign-in", |runtime| {
            runtime.state.connect_who().is_some()
        });
        asked_again(&stage, &mut again);
        assert!(!shows(&again, TITLE), "{at}, after a new start");
        // It still stands on the account's page.
        let main = again.state.main_mut().expect("its screen");
        main.open_settings(Page::Connect);
        until(&mut again, "the row", |runtime| {
            has(runtime, "join-requests")
        });
        assert_eq!(answers(&stage), [], "{at}");
    }
}

#[test]
fn a_machine_is_turned_away_from_the_question() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    wait(&mut runtime, 1.1);
    runtime.click("join-reject");
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    let all = answers(&stage);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(all[0].0.ends_with("/reject"), "{all:?}");
    // Another one that asks now is not told of for a day.
    stage.there.asks("cellar");
    asked_again(&stage, &mut runtime);
    assert!(!shows(&runtime, TITLE));
}

#[test]
fn the_question_goes_with_its_request() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    let request = runtime.state.host_requests().all[0].clone();
    stage.there.waiting.lock().expect("who waits").clear();
    asked_again(&stage, &mut runtime);
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    // An answer to it is not sent any more.
    runtime
        .state
        .answer_host_request(&request, Decision::Approve);
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);
}

#[test]
fn a_code_that_changed_is_not_approved_with_the_old_one() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    let shown = runtime.state.host_requests().all[0].clone();
    // The same request, now with the key of another machine.
    let other = stage.there.asks("cellar");
    {
        let mut waiting = stage.there.waiting.lock().expect("who waits");
        waiting.truncate(1);
        for name in ["environmentPublicKey", "hostKeyThumbprint"] {
            waiting[0][name] = other[name].clone();
        }
    }
    asked_again(&stage, &mut runtime);
    runtime.state.answer_host_request(&shown, Decision::Approve);
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);
}

#[test]
fn all_that_ask_stand_on_the_accounts_page() {
    let stage = Stage::new();
    stage.there.asks("shed");
    stage.there.asks("cellar");
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    until(&mut runtime, "the rows", |runtime| {
        has(runtime, "join-requests")
    });
    assert!(shows(&runtime, HEADING));
    let add = key_of(&runtime, "join-add:hr_cellar");
    runtime.click(&add);
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), [], "they have only just come");

    wait(&mut runtime, 1.1);
    runtime.click(&add);
    until(&mut runtime, "the machine to be let in", |runtime| {
        shows(runtime, CONNECTING)
    });
    assert_eq!(answers(&stage).len(), 1);
    assert!(!has(&runtime, &add), "it can be added once");
    wait(&mut runtime, 1.1);
    let reject = key_of(&runtime, "join-reject:hr_shed");
    runtime.click(&reject);
    until(&mut runtime, "the row to go", |runtime| {
        !shows(runtime, "shed")
    });
    let all = answers(&stage);
    assert!(all[1].0.ends_with("/reject"), "{all:?}");
}

#[test]
fn nothing_is_said_when_the_person_does_not_want_it() {
    let stage = Stage::new();
    let mut runtime = told(&stage);
    let mut chosen = runtime.state.alerts();
    chosen.join_requests = false;
    runtime.state.choose_alerts(chosen);
    until(&mut runtime, "the message to go", |runtime| {
        !shows(runtime, TITLE)
    });
    chosen.join_requests = true;
    runtime.state.choose_alerts(chosen);
    until(&mut runtime, "the message", |runtime| shows(runtime, TITLE));
}

#[test]
fn the_message_goes_at_the_sign_out() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    runtime.state.sign_out_of_connect();
    until(&mut runtime, "the sign-out", |runtime| {
        runtime.state.connect_who().is_none()
    });
    some_frames(&mut runtime);
    assert!(!has(&runtime, "join-question"));
    assert!(!shows(&runtime, TITLE));
    assert_eq!(runtime.state.host_requests().all, []);
}

/// There is no server yet, and so no screen for a message.
#[test]
fn the_first_machine_is_added_beside_the_pairing_link() {
    let stage = Stage::new();
    stage
        .there
        .unlinked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    stage.there.asks("shed");
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the row", |runtime| {
        has(runtime, "join-requests")
    });
    wait(&mut runtime, 1.1);
    let add = key_of(&runtime, "join-add:hr_shed");
    runtime.click(&add);
    until(&mut runtime, "the machine to be let in", |runtime| {
        shows(runtime, CONNECTING)
    });
    assert_eq!(answers(&stage).len(), 1);
}

#[test]
fn a_machine_whose_key_does_not_match_cannot_be_added() {
    let runtime = scene("join-question-no-match");
    assert!(has(&runtime, "join-reject"));
    assert!(!has(&runtime, "join-add"));
    assert!(!has(&runtime, "join-code"));
    let runtime = scene("join-account");
    key_of(&runtime, "join-reject:hr_garage");
    let all = runtime.elements().into_iter().filter_map(|one| one.key);
    let adds = all.filter(|key| key.starts_with("join-add:"));
    assert_eq!(adds.count(), 1, "the one that waits, with its code");
}

fn focused(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// The keyboard is on "Reject" of one that then goes by itself. It is not on "Add machine" of the one
/// above after that, and a Return lets nothing in.
fn the_keyboard_goes_with_its_request(stage: &Stage, runtime: &mut Runtime<App>) {
    until(runtime, "the rows", |runtime| {
        shows(runtime, "shed") && shows(runtime, "cellar")
    });
    let reject = key_of(runtime, "join-reject:hr_shed");
    runtime.update(|_, tx| tx.focus(reject.as_str(), true));
    some_frames(runtime);
    assert_eq!(focused(runtime), Some(reject));
    { stage.there.waiting.lock().expect("who waits") }.truncate(1);
    asked_again(stage, runtime);
    until(runtime, "the row to go", |runtime| !shows(runtime, "shed"));
    key_of(runtime, "join-add:hr_cellar");
    assert_eq!(focused(runtime), None);
    wait(runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(runtime);
    assert_eq!(answers(stage), []);
}

#[test]
fn return_does_not_add_another_machine_when_one_has_gone_from_the_first_screen() {
    let stage = Stage::new();
    { &stage.there.unlinked }.store(true, std::sync::atomic::Ordering::SeqCst);
    stage.there.asks("cellar");
    stage.there.asks("shed");
    let mut runtime = signed_in(&stage);
    the_keyboard_goes_with_its_request(&stage, &mut runtime);
    // Nor does it go to another button with the last one.
    let reject = key_of(&runtime, "join-reject:hr_cellar");
    runtime.update(|_, tx| tx.focus(reject.as_str(), true));
    some_frames(&mut runtime);
    { stage.there.waiting.lock().expect("who waits") }.clear();
    asked_again(&stage, &mut runtime);
    until(&mut runtime, "the rows to go", |runtime| {
        !has(runtime, "join-requests")
    });
    assert_eq!(focused(&runtime), None);
}

#[test]
fn return_does_not_add_another_machine_when_one_has_gone_from_the_accounts_page() {
    let stage = Stage::new();
    stage.there.asks("cellar");
    stage.there.asks("shed");
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    the_keyboard_goes_with_its_request(&stage, &mut runtime);
}

/// The one element with this key.
fn one(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter().filter(|one| !one.exiting);
    let one = all.find(|one| one.key.as_deref() == Some(key));
    one.unwrap_or_else(|| panic!("no {key}"))
}

/// Nothing of it is cut off by what scrolls or by the window.
fn wholly_seen(runtime: &Runtime<App>, key: &str, window: (f32, f32)) -> bool {
    let one = one(runtime, key);
    let [_, y, _, high] = one.rect;
    let cut = { one.rect.iter().zip(one.visible) }.any(|(side, seen)| (side - seen).abs() >= 1.0);
    !cut && y >= -0.5 && y + high <= window.1 + 0.5
}

fn tab_to(runtime: &mut Runtime<App>, key: &str) {
    let mut passed = Vec::new();
    for _ in 0..50 {
        let now = focused(runtime);
        if now.as_deref() == Some(key) {
            return settle(runtime);
        }
        passed.push(now);
        runtime.key(KeyEvent::from(Key::Tab));
        runtime.frame(FRAME);
    }
    panic!("Tab does not come to {key}: {passed:?}");
}

#[test]
fn many_that_ask_do_not_push_the_pairing_link_away() {
    for size in [SIZE, (900.0, 640.0), (640.0, 480.0), LEAST_SIZE] {
        let runtime = scene_in("join-first-many", size, || talia_native::scenes::NOW);
        assert_eq!(runtime.state.host_requests().all.len(), 10);
        for key in ["link", "code", "connect"] {
            assert!(wholly_seen(&runtime, key, size), "{size:?}: {key}");
        }
    }
}

#[test]
fn tab_shows_the_code_that_its_add_machine_is_for() {
    for size in [(1360.0, 640.0), (900.0, 560.0), (640.0, 480.0), LEAST_SIZE] {
        let mut runtime = scene_in("join-first-many", size, || talia_native::scenes::NOW);
        for at in [2, 10] {
            let id = format!("hr_machine-{at}_");
            let add = key_of(&runtime, &format!("join-add:{id}"));
            tab_to(&mut runtime, &add);
            let (row, code) = (format!("join:{id}"), format!("join-code:{id}"));
            for key in [key_of(&runtime, &row), key_of(&runtime, &code), add] {
                assert!(wholly_seen(&runtime, &key, size), "{size:?}: {key}");
            }
        }
        // And back to the fields, of which the link is the first.
        tab_to(&mut runtime, "input");
        assert!(wholly_seen(&runtime, "link", size), "{size:?}");
    }
}

#[test]
fn a_key_adds_only_the_machine_whose_whole_row_is_seen() {
    let stage = Stage::new();
    for at in 0..10 {
        stage.there.asks(&format!("shed-{at}"));
    }
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    until(&mut runtime, "the rows", |runtime| {
        has(runtime, "join-requests")
    });
    wait(&mut runtime, 1.1);
    let add = key_of(&runtime, "join-add:hr_shed-9_");
    let row = key_of(&runtime, "join:hr_shed-9_");
    tab_to(&mut runtime, &add);
    assert!(wholly_seen(&runtime, &row, SIZE));
    // The person scrolls away. The keyboard stays there.
    let [x, y, ..] = one(&runtime, &row).rect;
    runtime.wheel(x + 40.0, y + 40.0, TO_THE_TOP);
    settle(&mut runtime);
    assert!(!wholly_seen(&runtime, &row, SIZE));
    assert_eq!(focused(&runtime).as_ref(), Some(&add));
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    settle(&mut runtime);
    assert_eq!(answers(&stage), []);
    assert!(wholly_seen(&runtime, &row, SIZE), "it is shown instead");
    runtime.key(KeyEvent::from(Key::Enter));
    until(&mut runtime, "the yes", |_| !answers(&stage).is_empty());
    let all = answers(&stage);
    assert!(all[0].0.contains("hr_shed-9_"), "{all:?}");
}

/// The page is scrolled by one row, and the next "Add machine" is where the pointer rests.
#[test]
fn a_press_does_not_add_the_machine_that_has_just_scrolled_under_the_pointer() {
    let stage = Stage::new();
    { &stage.there.unlinked }.store(true, std::sync::atomic::Ordering::SeqCst);
    for at in 0..5 {
        stage.there.asks(&format!("shed-{at}"));
    }
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the rows", |runtime| {
        has(runtime, "join-requests")
    });
    wait(&mut runtime, 1.1);
    let [first, second] = [0, 1].map(|at| key_of(&runtime, &format!("join-add:hr_shed-{at}_")));
    let (was, next) = (one(&runtime, &first).rect, one(&runtime, &second).rect);
    let [x, y] = middle(was);
    runtime.pointer_move(x, y);
    wait(&mut runtime, 1.1);
    let by = next[1] - was[1];
    runtime.wheel(x, y, -by);
    runtime.frame(FRAME);
    assert!(holds(one(&runtime, &second).rect, [x, y]));
    press_there(&mut runtime, [x, y]);
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);

    wait(&mut runtime, 1.5);
    press_there(&mut runtime, [x, y]);
    until(&mut runtime, "the yes", |_| !answers(&stage).is_empty());
    let all = answers(&stage);
    assert_eq!(all.len(), 1);
    assert!(all[0].0.contains("hr_shed-1_"), "{all:?}");
}

/// Down and up, without a move before it.
fn press_there(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// Only the service's word for where a machine is begins a line so.
#[test]
fn a_machine_cannot_say_where_it_was_seen() {
    let runtime = scene("join-first-many");
    let all = runtime.elements();
    let texts = || all.iter().filter_map(|one| Some((one.text.as_ref()?, one)));
    let one_line = { texts() }.find(|(text, _)| text.starts_with("Requested "));
    let one_line = one_line.expect("when it asked").1.rect[3];
    let mut said = texts().filter(|(text, _)| text.starts_with("Reported: "));
    let (words, line) = said.next().expect("what it runs");
    assert!(words.contains("talia 0.4.0SeenfromBerlin"), "{words}");
    assert!((line.rect[3] - one_line).abs() < 0.5, "{:?}", line.rect);
    let seen = texts().filter(|(text, _)| text.contains("Seen from "));
    let seen: Vec<_> = seen.map(|(text, _)| text.clone()).collect();
    assert_eq!(seen, vec!["Seen from Berlin, DE \u{b7} Example Net"; 10]);
}

/// The service has taken the yes, but what it said was lost.
#[test]
fn a_yes_without_an_answer_is_not_called_a_failure() {
    let stage = Stage::new();
    let mut runtime = reviewed(&stage);
    let id = runtime.state.host_requests().all[0].id.clone();
    { stage.there.cut.lock().expect("the cuts") }.insert(format!("{LIST}/{id}/approve"));
    wait(&mut runtime, 1.1);
    runtime.click("join-add");
    until(&mut runtime, "the message", |runtime| {
        shows(runtime, "The machine may have been added")
    });
    assert!(!shows(&runtime, "Could not add machine"));
    // The list is asked for anew, and shows that it was.
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    assert!(!runtime.state.host_requests().all[0].waits);
}

/// The question went by itself while the page with the other rows lies under it.
#[test]
fn return_does_not_add_another_machine_when_the_question_has_gone() {
    let stage = Stage::new();
    stage.there.asks("cellar");
    stage.there.asks("shed");
    let mut runtime = at_the_machine(&stage);
    let main = runtime.state.main_mut().expect("its screen");
    main.open_settings(Page::Connect);
    until(&mut runtime, "the rows and the message", |runtime| {
        has(runtime, "join-requests") && shows(runtime, TITLE)
    });
    let add = key_of(&runtime, "join-add:hr_shed");
    runtime.update(|_, tx| tx.focus(add.as_str(), true));
    some_frames(&mut runtime);
    on_message(&mut runtime, "action");
    until(&mut runtime, "the question", |runtime| {
        has(runtime, "join-question")
    });
    wait(&mut runtime, 1.1);
    { stage.there.waiting.lock().expect("who waits") }.remove(0);
    asked_again(&stage, &mut runtime);
    until(&mut runtime, "the end of the question", |runtime| {
        !has(runtime, "join-question")
    });
    assert_eq!(focused(&runtime), None);
    wait(&mut runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert_eq!(answers(&stage), []);
}

/// On the card of the first screen the words need the width: the buttons stand under them.
#[test]
fn on_the_first_screen_the_buttons_stand_under_the_words() {
    let of = |name: &str, size| {
        let runtime = scene_in(name, size, || talia_native::scenes::NOW);
        let add = key_of(&runtime, "join-add:");
        let id = add.split(':').nth(1).expect("the machine's id");
        let code = one(&runtime, &format!("join-code:{id}")).rect;
        (code, one(&runtime, &add).rect)
    };
    for size in [SIZE, LEAST_SIZE] {
        let (code, add) = of("join-first", size);
        assert!(add[1] >= code[1] + code[3], "{code:?} {add:?}");
    }
    // The page of the account has the room in a wide window.
    let (code, add) = of("join-account", SIZE);
    assert!(add[1] < code[1] + code[3], "{code:?} {add:?}");
}
