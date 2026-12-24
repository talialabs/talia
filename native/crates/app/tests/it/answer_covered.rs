//! What Tab reaches behind an open menu, list or card is not seen, so a key there answers nothing:
//! no approval, no question, and none of a side chat (row 421). The pointer answers as ever.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, PhysicalKeyCode, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::composer::FIELD;
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{SIZE, issues_scenes, scenes};
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::forks::side_faults::{ASIDE, asked, hear, item, open_aside, waits};
use crate::held_keys::stroke;
use crate::threads::right_click;
use crate::window::{actions, main_of};
use crate::{beside, scene, scene_in, settle};

const NARROW: (f32, f32) = (900.0, SIZE.1);
const LINK: &str = "https://github.com/harbour/lighthouse/pull/44";

fn key(runtime: &mut Runtime<App>, key: Key, shift: bool) {
    let mods = Mods {
        shift,
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn is_at(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.focused && one.key.as_deref() == Some(key))
}

fn has_caret(runtime: &mut Runtime<App>, field: &'static str) -> bool {
    let mut there = false;
    runtime.update(|_, tx| there = tx.focus_within(field));
    there
}

/// What lies over the window.
pub(crate) fn over(runtime: &Runtime<App>) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| {
        let list = matches!(one.role, "menu" | "listbox" | "dialog" | "alertdialog");
        !one.exiting && (list || one.key.as_deref() == Some("details-behind"))
    })
}

/// Takes the keyboard there with Shift+Tab, or puts it there under what is open: Tab would close
/// that on its way (`tab_out`).
fn go(runtime: &mut Runtime<App>, to: &'static str) -> bool {
    for _ in 0..60 {
        if over(runtime) {
            break;
        }
        if is_at(runtime, to) {
            return true;
        }
        key(runtime, Key::Tab, true);
    }
    runtime.update(move |_, tx| tx.focus(to, true));
    settle(runtime);
    false
}

/// All that was answered, and what is chosen of the questions.
fn answers(runtime: &Runtime<App>) -> Vec<String> {
    let main = main_of(runtime);
    let sent = actions(runtime).iter();
    sent.filter(|one| matches!(one, Action::Decide { .. } | Action::Answer { .. }))
        .map(|one| format!("{one:?}"))
        .chain(beside::talk(runtime, |main| {
            let (ask, answer) = main.ask().zip(main.answer())?;
            Some(format!("{} {:?}", ask.index, answer.selected))
        }))
        .chain(
            (main.side_asked(ASIDE))
                .map(|(_, ask, _, one)| format!("beside: {} {:?}", ask.index, one.selected)),
        )
        .collect()
}

/// The approval or the question of another scene waits in the open thread too.
pub(crate) fn wait_here(runtime: &mut Runtime<App>, from: &str) {
    let other = scene(from);
    let thread = main_of(&other).thread().expect("a thread");
    let waits = |item: &&Arc<Item>| match &item.kind {
        Kind::Approval(approval) => approval.waiting.pending,
        _ => item.id == "limit",
    };
    let one = Arc::clone(thread.items.iter().find(waits).expect("what waits"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let mut items = thread.items.to_vec();
        items.push(one);
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(runtime);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Over {
    Model,
    Thread,
    Labels,
    Card,
    /// The model menu of the side chat.
    Side,
}

/// A page of a pull request beside what waits, whose labels are chosen from a list.
pub(crate) fn by_labels(asks: &str) -> Runtime<App> {
    let mut runtime = scene_in("links", SIZE, || scenes::NOW);
    wait_here(&mut runtime, asks);
    click(&mut runtime, LINK);
    let main = runtime.state.main_mut().expect("a screen");
    issues_scenes::answer(main, "pullRequests.detail", Ok(edit_detail()));
    issues_scenes::answer(main, "pullRequests.activity", Ok(talk_activity()));
    settle(&mut runtime);
    runtime
}

fn begin(asks: &str, over: Over) -> Runtime<App> {
    match over {
        Over::Labels => by_labels(asks),
        Over::Card => scene_in(asks, NARROW, || scenes::NOW),
        _ => scene(asks),
    }
}

fn lay(runtime: &mut Runtime<App>, what: Over) {
    match what {
        Over::Model => runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            main.open_menu(talia_native::field::Menu::Model);
        }),
        Over::Side => runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            main.open_menu_of(Some(ASIDE), talia_native::field::Menu::Model);
        }),
        Over::Thread => {
            let open = main_of(runtime).thread_id().map(str::to_owned);
            let drawn = runtime.elements().into_iter().find_map(|one| {
                let row = one.path.strip_suffix("/card")?.rsplit('/').next()?;
                (Some(row) != open.as_deref()).then(|| row.to_owned())
            });
            right_click(runtime, &drawn.expect("another thread's row"));
        }
        Over::Labels => click(runtime, "pull-labels"),
        Over::Card => runtime.update(|app, _| {
            app.main_mut().expect("a screen").toggle_card();
        }),
    }
    settle(runtime);
}

/// Space and Return on `button` behind what lies over it: the case, if that answered. With nothing
/// over it each has to answer, on a card that has stood long enough for a key.
fn try_it(
    what: &str,
    button: &'static str,
    begin: impl Fn() -> Runtime<App>,
    lie: Over,
) -> Option<String> {
    let case = format!("{what}: {button} under {lie:?}");
    let mut runtime = begin();
    runtime.frame(1.0);
    lay(&mut runtime, lie);
    assert!(over(&runtime), "{case}: nothing lies over it");
    let before = answers(&runtime);
    let by_tab = go(&mut runtime, button);
    println!("COVERED {case}: by Tab: {by_tab}");
    assert!(over(&runtime), "{case}: closed by itself");
    // A thread's menu lets nothing behind it have the keyboard.
    assert_eq!(is_at(&runtime, button), lie != Over::Thread, "{case}");
    if lie != Over::Thread {
        key(&mut runtime, Key::Text(" ".to_owned()), false);
        key(&mut runtime, Key::Enter, false);
    }
    let answered = answers(&runtime) != before;

    for press in [Key::Text(" ".to_owned()), Key::Enter] {
        let mut runtime = begin();
        runtime.frame(1.0);
        go(&mut runtime, button);
        assert!(is_at(&runtime, button) && !over(&runtime), "{case}: open");
        let said = format!("{case}: {press:?} with nothing open");
        key(&mut runtime, press, false);
        assert_ne!(answers(&runtime), before, "{said}");
    }
    answered.then_some(case)
}

const ALL: [Over; 4] = [Over::Model, Over::Thread, Over::Labels, Over::Card];

#[test]
fn no_key_answers_an_approval_behind_a_menu() {
    let mut wrong = Vec::new();
    for lie in ALL {
        for button in ["approve", "decline"] {
            wrong.extend(try_it("approval", button, || begin("approval", lie), lie));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The switch says nothing by itself: what the button then sends does.
#[test]
fn no_key_turns_the_session_switch_behind_a_menu() {
    let decided = |under: bool, by_key: bool| {
        let mut runtime = scene("approval");
        if under {
            lay(&mut runtime, Over::Model);
        }
        if by_key {
            go(&mut runtime, "session");
            assert!(is_at(&runtime, "session"));
            key(&mut runtime, Key::Text(" ".to_owned()), false);
        }
        if under {
            key(&mut runtime, Key::Escape, false);
            assert!(!over(&runtime));
        }
        click(&mut runtime, "approve");
        answers(&runtime)
    };
    assert_eq!(decided(true, true), decided(false, false));
    assert_ne!(decided(false, true), decided(false, false));
}

#[test]
fn no_key_sends_the_answer_of_a_question_behind_a_menu() {
    let mut wrong = Vec::new();
    for lie in ALL {
        let chosen = || {
            let mut runtime = begin("question", lie);
            click(&mut runtime, "choice:0");
            runtime
        };
        wrong.extend(try_it("question", "answer", chosen, lie));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

pub(crate) fn aside(asks: bool) -> Runtime<App> {
    let mut runtime = scene("tools");
    open_aside(&mut runtime);
    if asks {
        hear(
            &mut runtime,
            &[asked(&[("colour", ["Red", "Blue"])])],
            &waits(),
        );
        return runtime;
    }
    let more = json!({"requestId": "may", "requestKind": "command", "prompt": "make"});
    let may = item("may", "approval_request", more);
    let pending = json!([{"id": "may", "kind": "command", "status": "pending",
        "responseCapability": {"type": "live"}, "createdAt": "2026-12-21T10:00:00.000Z"}]);
    hear(&mut runtime, &[may], &pending);
    runtime
}

#[test]
fn no_key_answers_beside_the_thread_behind_a_menu() {
    let mut wrong = Vec::new();
    for lie in [Over::Side, Over::Thread] {
        wrong.extend(try_it("beside", "approve", || aside(false), lie));
        let chosen = || {
            let mut runtime = aside(true);
            click(&mut runtime, "side-choice:0");
            runtime
        };
        wrong.extend(try_it("beside", "side-answer", chosen, lie));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

type Begin = fn() -> Runtime<App>;

/// A press with the pointer is as it was.
#[test]
fn a_click_answers_as_ever() {
    let cases: [(Begin, &str); 6] = [
        (|| scene("approval"), "approve"),
        (|| scene("approval"), "decline"),
        (|| scene("question"), "choice:0"),
        (|| aside(false), "approve"),
        (|| aside(true), "side-choice:0"),
        (
            || {
                let mut runtime = aside(true);
                click(&mut runtime, "side-choice:0");
                runtime
            },
            "side-answer",
        ),
    ];
    for (begin, button) in cases {
        let mut runtime = begin();
        let before = answers(&runtime);
        // Heard in the press itself, not a frame later.
        assert!(runtime.find(button).is_some(), "no {button}");
        runtime.click(button);
        assert_ne!(answers(&runtime), before, "{button}");
    }
}

/// Search results and what a page asks for in the browser lie beside the conversation: the
/// keyboard still approves there.
#[test]
fn the_keyboard_approves_beside_search_results_and_a_pages_sign_in() {
    for (screen, part) in [("search", "found"), ("browser-sign-in", "browser-sign-in")] {
        for press in [Key::Text(" ".to_owned()), Key::Enter] {
            let mut runtime = scene(screen);
            wait_here(&mut runtime, "approval");
            assert!(runtime.find(part).is_some(), "{screen}: it is shown");
            runtime.update(|_, tx| tx.focus("approve", true));
            settle(&mut runtime);
            assert!(is_at(&runtime, "approve"), "{screen}: at Approve");
            // A card that has only just come takes no key.
            runtime.frame(1.0);
            let before = answers(&runtime);
            key(&mut runtime, press.clone(), false);
            assert_ne!(answers(&runtime), before, "{screen}: {press:?}");
        }
    }
}

/// The web app's choices are buttons (row 436): Tab comes to each, and Space and Return choose.
#[test]
fn tab_comes_to_the_choices_of_a_question_and_return_chooses() {
    for (begin, field, choice) in [
        ((|| scene("question")) as Begin, FIELD, "choice:1"),
        (|| aside(true), "side-field-thread-aside", "side-choice:1"),
    ] {
        for press in [Key::Text(" ".to_owned()), Key::Enter] {
            let mut runtime = begin();
            let before = answers(&runtime);
            assert!(go(&mut runtime, choice), "Tab comes to {choice}");
            assert_eq!(answers(&runtime), before, "{choice}: not yet");
            key(&mut runtime, press.clone(), false);
            assert_ne!(answers(&runtime), before, "{choice}: {press:?}");
        }
        // A click leaves the caret where the answer is typed.
        let mut runtime = begin();
        click(&mut runtime, field);
        assert!(has_caret(&mut runtime, field), "{field} has the caret");
        let before = answers(&runtime);
        click(&mut runtime, choice);
        assert_ne!(answers(&runtime), before, "{choice}: a click");
        assert!(has_caret(&mut runtime, field), "{field} keeps the caret");
    }
}

/// Return goes on being held after it chose or approved: nothing more is answered.
#[test]
fn a_held_return_answers_once() {
    for (scene_, button) in [("question", "choice:0"), ("approval", "approve")] {
        let mut runtime = scene(scene_);
        go(&mut runtime, button);
        assert!(is_at(&runtime, button), "{scene_}: at {button}");
        let before = answers(&runtime);
        stroke(&mut runtime, PhysicalKeyCode::Enter, false);
        let once = answers(&runtime);
        assert_ne!(once, before, "{scene_}");
        for _ in 0..5 {
            stroke(&mut runtime, PhysicalKeyCode::Enter, true);
        }
        assert_eq!(answers(&runtime), once, "{scene_}");
    }
}

/// The lists under the side chat's field come and go before the line of their buttons: the button
/// that opened one is the same one all along (`still::watch`), and no key is taken for an answer.
#[test]
fn a_list_of_the_side_chat_leaves_its_button_where_it_was() {
    for asks in [false, true] {
        for button in ["side-effort", "side-model", "side-access"] {
            let mut runtime = aside(asks);
            if asks {
                click(&mut runtime, "side-choice:0");
            }
            runtime.frame(1.0);
            let before = answers(&runtime);
            runtime.update(move |_, tx| tx.focus(button, true));
            settle(&mut runtime);
            assert!(is_at(&runtime, button), "{button}");
            key(&mut runtime, Key::Enter, false);
            assert!(over(&runtime), "{button}: its list is open");
            key(&mut runtime, Key::Escape, false);
            assert!(!over(&runtime), "{button}: closed");
            for press in [Key::Text("x".to_owned()), Key::Text(" ".to_owned())] {
                key(&mut runtime, press, false);
            }
            assert_eq!(answers(&runtime), before, "{button}, {asks}");
        }
    }
}
