//! What comes after a sign-in to Talia Connect: the dialog that offers to link this computer's
//! server, and the question of the first start. The machine's answers are made up; the sign-in is
//! that of a stand-in on this computer.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::Value;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::connect_devices_scenes::requires;
use talia_native::connect_switch_scenes::{asked, linked, no_place, says, told, unlinked};
use talia_native::{LEAST_SIZE, SIZE};
use talia_native_client::connect::Told;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Event, Refusal, settings};

use crate::connect::{Stage, some_frames};
use crate::double_press::{middle, press as hand, wait};
use crate::server::until;
use crate::window::{actions, main_of};
use crate::{goes_on, later, scene, scene_folder, scene_timed, scene_with, settle};

const CARD: &str = "connect-setup-card";

fn element(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
}

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    element(runtime, key).is_some()
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements().into_iter().filter(|one| !one.exiting);
    { all.filter_map(|one| one.text) }.any(|text| text.contains(words))
}

/// The server on this computer is shown and stands so, and nobody is signed in.
fn signed_out(stage: &Stage) -> Runtime<App> {
    signed_out_in(stage, scene_folder())
}

/// The same in an app that keeps its files in `folder`.
fn signed_out_in(stage: &Stage, folder: PathBuf) -> Runtime<App> {
    stage.sets_up.set(true);
    // The account's list is empty: what is in it would become a server of this app.
    stage.there.unlinked.store(true, Ordering::SeqCst);
    let mut runtime = scene_with(folder, "connect-setup", SIZE, goes_on);
    // The scene's account has it, and the saved servers are read again when that goes: these are
    // not on the disk.
    let known = &mut runtime.state.machines.known;
    known.retain(|one| one.environment_id != "studio");
    stage.give_account(&mut runtime);
    until(&mut runtime, "the files", |runtime| !has(runtime, CARD));
    settle(&mut runtime);
    runtime
}

fn sign_in(stage: &Stage, runtime: &mut Runtime<App>) {
    runtime.state.sign_in_to_connect(|_, _, _| ());
    stage.say_yes(runtime);
    until(runtime, "the sign-in", |runtime| {
        runtime.state.connect_who().is_some()
    });
}

/// The time goes on until the dialog can have opened, by the app's clock too.
fn time_goes_on(runtime: &mut Runtime<App>) {
    for _ in 0..4 {
        later(0.6);
        some_frames(runtime);
    }
}

fn opens(runtime: &mut Runtime<App>) {
    until(runtime, "the dialog", |runtime| {
        later(0.1);
        has(runtime, CARD)
    });
    wait(runtime, 1.1);
}

/// The dialog has opened after a sign-in, and has stood for a while.
fn opened(stage: &Stage) -> Runtime<App> {
    let mut runtime = signed_out(stage);
    sign_in(stage, &mut runtime);
    opens(&mut runtime);
    runtime
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    some_frames(runtime);
}

/// What was linked and unlinked, in turn.
fn links(runtime: &Runtime<App>) -> Vec<bool> {
    let all = asked(main_of(runtime)).into_iter();
    all.filter_map(|(_, on)| on).collect()
}

/// The numbers of the calls that change the server's settings.
fn saves(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let all = actions(runtime).iter().filter_map(|one| match one {
        Action::Call { number, call } if call.method == settings::UPDATE => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    all.collect()
}

/// The machine has done it, and says how it stands since.
fn ends(stage: &Stage, runtime: &mut Runtime<App>, done: Told) {
    let failed = matches!(done, Told::Done(Err(_)));
    let main = runtime.state.main_mut().expect("the main screen");
    told(main, done);
    some_frames(runtime);
    let mut state = if failed { unlinked() } else { linked() };
    if !failed {
        state["relayUrl"] = Value::from(stage.there.service.as_str());
    }
    says(runtime.state.main_mut().expect("the main screen"), &state);
    some_frames(runtime);
}

#[test]
fn after_a_sign_in_this_computer_is_offered_and_linked_by_a_press_alone() {
    let stage = Stage::new();
    let mut runtime = opened(&stage);
    assert!(shows(&runtime, "Workshop"));
    time_goes_on(&mut runtime);
    assert_eq!(links(&runtime), Vec::<bool>::new());

    press(&mut runtime, "setup-continue");
    assert_eq!(links(&runtime), [true]);
    // Approval is off: only whoever ticks it has it.
    assert!(has(&runtime, "setup-approval"));
    assert_eq!(saves(&runtime), []);
    // Under way: neither a second press nor Escape does anything.
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-continue");
    runtime.key(KeyEvent::from(Key::Escape));
    some_frames(&mut runtime);
    assert_eq!(links(&runtime), [true]);
    assert!(has(&runtime, CARD));

    ends(&stage, &mut runtime, Told::Done(Ok(None)));
    assert!(has(&runtime, "setup-devices-step"));
    until(&mut runtime, "the account's list", |runtime| {
        shows(runtime, "No other environments are published")
    });
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-done");
    assert!(!has(&runtime, CARD));
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD), "once for a sign-in");
}

/// It stood on one line, and its box cut it off on both sides.
#[test]
fn that_there_is_no_other_machine_is_read_whole_at_every_width() {
    for size in [SIZE, LEAST_SIZE] {
        let runtime = scene_with(scene_folder(), "connect-setup-no-others", size, goes_on);
        let within = element(&runtime, "setup-machines").expect("the box").rect;
        let mut all = runtime.elements().into_iter();
        let words = all.find(|one| {
            let mut text = one.text.iter();
            text.any(|text| text.starts_with("No other environments"))
        });
        let words = words.expect("the words");
        let ([x, _, w, _], [left, _, width, height]) = (within, words.rect);
        assert!(
            left >= x && left + width <= x + w,
            "{size:?}: {words:?} in {within:?}"
        );
        // A line is under 20 high.
        assert!(height > 30.0, "{size:?}: {words:?}");
        // As far from the one side as from the other.
        let (before, after) = (left - x, x + w - left - width);
        assert!(
            (before - after).abs() < 1.0,
            "{size:?}: {before} and {after}"
        );
    }
}

#[test]
fn a_failure_stays_in_the_dialog_and_leads_to_the_account() {
    let stage = Stage::new();
    let mut runtime = opened(&stage);
    press(&mut runtime, "setup-continue");
    ends(&stage, &mut runtime, Told::Done(Err(no_place())));
    assert!(has(&runtime, "setup-publish-step"));
    assert!(shows(&runtime, "its 5 machines, which"));
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-account");
    assert!(!has(&runtime, CARD));
    let page = main_of(&runtime).settings_page();
    assert_eq!(page, Some(Page::Connect));
}

#[test]
fn approval_is_saved_before_the_machine_is_linked() {
    let stage = Stage::new();
    let mut runtime = opened(&stage);
    press(&mut runtime, "setup-approval");
    press(&mut runtime, "setup-continue");
    let saved = saves(&runtime);
    let (number, payload) = saved.last().expect("it is saved");
    assert!(payload.to_string().contains("requireConnectDeviceApproval"));
    assert_eq!(links(&runtime), Vec::<bool>::new());

    // It was not saved: nothing is linked.
    let refused = Refusal {
        tag: String::new(),
        text: "The disk is full.".to_owned(),
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: *number,
        answer: Err(refused),
    });
    some_frames(&mut runtime);
    assert_eq!(links(&runtime), Vec::<bool>::new());
    assert!(has(&runtime, "setup-problem"));

    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-continue");
    let (number, _) = saves(&runtime).last().cloned().expect("again");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut settings = main.server_config().settings().clone();
    settings["requireConnectDeviceApproval"] = true.into();
    main.heard(Event::Answered {
        number,
        answer: Ok(settings),
    });
    some_frames(&mut runtime);
    assert_eq!(links(&runtime), [true]);
}

#[test]
fn not_now_links_nothing_and_leaves_the_machine_as_it_is() {
    let stage = Stage::new();
    let mut runtime = opened(&stage);
    // It has the keyboard: Return is no yes.
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert!(has(&runtime, "setup-devices-step"));
    // A second Return at once was not meant for "Done".
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert!(has(&runtime, CARD));
    // And back again, with the switch off.
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-step-publish");
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-publish");
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-continue");
    assert!(has(&runtime, "setup-devices-step"));
    assert_eq!(links(&runtime), Vec::<bool>::new());
}

#[test]
fn what_was_meant_for_something_else_presses_nothing() {
    let stage = Stage::new();
    let mut runtime = signed_out(&stage);
    sign_in(&stage, &mut runtime);
    until(&mut runtime, "the dialog", |runtime| {
        later(0.1);
        has(runtime, CARD)
    });
    let at = element(&runtime, "setup-continue")
        .expect("the button")
        .rect;
    hand(&mut runtime, middle(at));
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.key(KeyEvent::from(Key::Enter));
    some_frames(&mut runtime);
    assert!(has(&runtime, "setup-publish-step"));
    assert_eq!(links(&runtime), Vec::<bool>::new());

    // Later Escape closes it, and a press beside it does not.
    wait(&mut runtime, 1.1);
    hand(&mut runtime, [4.0, 4.0]);
    assert!(has(&runtime, CARD));
    runtime.key(KeyEvent::from(Key::Escape));
    some_frames(&mut runtime);
    assert!(!has(&runtime, CARD));
}

#[test]
fn it_waits_for_words_that_are_typed_and_for_what_is_open() {
    let stage = Stage::new();
    let mut runtime = signed_out(&stage);
    crate::enter_text(&mut runtime, "half a sen");
    sign_in(&stage, &mut runtime);
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD), "over words");
    let main = runtime.state.main_mut().expect("the main screen");
    main.draft.replace_text("");
    settle(&mut runtime);
    opens(&mut runtime);
}

/// The person has pressed a key or moved the pointer just now.
fn just_now() -> Option<Instant> {
    Some(Instant::now())
}

fn a_second_ago() -> Option<Instant> {
    Instant::now().checked_sub(Duration::from_secs(1))
}

#[test]
fn it_waits_until_the_person_has_rested_for_a_second() {
    let stage = Stage::new();
    let mut runtime = signed_out(&stage);
    runtime.state.rests_by(just_now);
    sign_in(&stage, &mut runtime);
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD), "while the pointer moves");
    runtime.state.rests_by(a_second_ago);
    opens(&mut runtime);
}

#[test]
fn a_machine_of_another_account_is_not_offered_and_says_where_that_ends() {
    let stage = Stage::new();
    let mut runtime = signed_out(&stage);
    runtime.state.rests_by(just_now);
    sign_in(&stage, &mut runtime);
    some_frames(&mut runtime);
    let mut state = linked();
    state["relayUrl"] = Value::from(stage.there.service.as_str());
    state["cloudUserId"] = Value::from("user_9");
    says(runtime.state.main_mut().expect("the main screen"), &state);
    some_frames(&mut runtime);
    runtime.state.rests_by(a_second_ago);
    opens(&mut runtime);
    assert!(has(&runtime, "setup-devices-step"));
    assert!(!has(&runtime, "setup-steps"));
    assert!(!has(&runtime, "setup-continue"));
    assert!(shows(&runtime, "linked to another Talia Connect account"));
    assert!(shows(&runtime, "Settings → Sharing & access"));
    assert_eq!(links(&runtime), Vec::<bool>::new());
}

#[test]
fn a_list_that_cannot_be_read_again_hides_no_machine() {
    let runtime = scene("connect-setup-unlisted");
    assert!(has(&runtime, "setup-unlisted"));
    assert!(has(&runtime, "setup-add:attic"));
    let top = |key: &str| element(&runtime, key).expect("it is there").rect[1];
    assert!(top("setup-unlisted") < top("setup-add:attic"));
}

#[test]
fn approval_is_not_said_to_hold_while_the_server_is_away() {
    let mut runtime = scene_timed("connect-setup", goes_on);
    let main = runtime.state.main_mut().expect("the main screen");
    requires(main, true);
    settle(&mut runtime);
    let unknown = "what it has now is not known, new devices may get in";
    assert!(!shows(&runtime, unknown));
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    view.connection = Connection::Connecting { failures: 3 };
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(shows(&runtime, unknown));
    wait(&mut runtime, 1.1);
    press(&mut runtime, "setup-continue");
    assert!(has(&runtime, "setup-publish-step"));
    assert_eq!(links(&runtime), Vec::<bool>::new());
}

#[test]
fn a_tick_keeps_it_away_for_this_account_after_another_start_too() {
    let stage = Stage::new();
    let folder = scene_folder();
    let mut runtime = signed_out_in(&stage, folder.clone());
    sign_in(&stage, &mut runtime);
    opens(&mut runtime);
    press(&mut runtime, "setup-never");
    runtime.key(KeyEvent::from(Key::Escape));
    some_frames(&mut runtime);
    assert!(!has(&runtime, CARD));
    let leaves = |runtime: &mut Runtime<App>| {
        runtime.state.sign_out_of_connect();
        until(runtime, "the end", |runtime| {
            runtime.state.connect_who().is_none()
        });
        some_frames(runtime);
    };
    leaves(&mut runtime);
    sign_in(&stage, &mut runtime);
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD));
    leaves(&mut runtime);
    drop(runtime);

    // The app is started again: it knows that from its files alone.
    let mut runtime = signed_out_in(&stage, folder);
    sign_in(&stage, &mut runtime);
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD), "after another start");

    // Somebody else has not said so.
    leaves(&mut runtime);
    *stage.there.user.lock().expect("the user") = "user_2".to_owned();
    sign_in(&stage, &mut runtime);
    opens(&mut runtime);
}

#[test]
fn whoever_is_signed_in_at_the_start_is_not_asked() {
    let stage = Stage::new();
    stage.sets_up.set(true);
    stage.there.unlinked.store(true, Ordering::SeqCst);
    let runtime = crate::connect::signed_in(&stage);
    drop(runtime);
    let mut runtime = scene_timed("connect-setup", goes_on);
    let looks = Cell::new(0);
    stage.give_account(&mut runtime);
    until(&mut runtime, "the files", |runtime| {
        looks.set(looks.get() + 1);
        looks.get() > 5 && runtime.state.connect_who().is_some()
    });
    // The scene's own is about the same account, and goes with a press alone.
    wait(&mut runtime, 1.1);
    runtime.key(KeyEvent::from(Key::Escape));
    time_goes_on(&mut runtime);
    assert!(!has(&runtime, CARD));
}

#[test]
fn where_it_cannot_be_linked_the_step_is_left_out_and_says_why() {
    let runtime = scene("connect-setup-left-out");
    assert!(!has(&runtime, "setup-steps"));
    assert!(shows(
        &runtime,
        "Example Corp's policy does not allow Talia Connect."
    ));
    // The machines of the account are there all the same, and one that is saved says how it is.
    assert!(has(&runtime, "setup-add:attic"));
    assert!(!has(&runtime, "setup-add:studio"));
}

#[test]
fn where_a_terminal_does_it_the_command_stands_there_about_this_computer() {
    let runtime = scene("connect-setup-command");
    assert!(shows(&runtime, "run this in a terminal on this computer:"));
    let command = element(&runtime, "setup-command").and_then(|one| one.text);
    let line = "~/.local/share/talia-app/talia connect";
    assert_eq!(command.as_deref(), Some(line));
    assert!(has(&runtime, "setup-command-copy"));
}

/// "Skip for now" is kept, and ends the first start.
#[test]
fn the_first_start_asks_once_and_can_be_skipped() {
    let folder = scene_folder();
    let start = || scene_with(folder.clone(), "welcome-sign-in", SIZE, goes_on);
    let mut runtime = start();
    assert!(shows(
        &runtime,
        "Use your computers from your phone or another computer."
    ));
    assert!(!has(&runtime, "agents"));
    press(&mut runtime, "welcome-skip");
    assert!(!has(&runtime, "welcome"));

    // It was written down: the app that is started again does not ask.
    drop(runtime);
    let runtime = start();
    assert!(!has(&runtime, "welcome-question"));
}

/// The last page of the first start, and somebody signs in on it.
fn signs_in_at_the_first_start(stage: &Stage) -> Runtime<App> {
    stage.there.unlinked.store(true, Ordering::SeqCst);
    let mut runtime = scene_timed("welcome-sign-in", goes_on);
    stage.give_account(&mut runtime);
    until(&mut runtime, "the files", |runtime| {
        element(runtime, "welcome-sign-in").is_some_and(|one| !one.disabled)
    });
    press(&mut runtime, "welcome-sign-in");
    stage.say_yes(&mut runtime);
    runtime
}

#[test]
fn a_sign_in_ends_the_first_start() {
    let stage = Stage::new();
    let mut runtime = signs_in_at_the_first_start(&stage);
    until(&mut runtime, "the end of the first start", |runtime| {
        !has(runtime, "welcome-question")
    });
    // The end of the sign-in does not bring the question back.
    runtime.state.sign_out_of_connect();
    some_frames(&mut runtime);
    assert!(!has(&runtime, "welcome"));
}

/// The dialog that comes with a sign-in stands over the page, which goes with it.
#[test]
fn the_first_start_ends_with_the_dialog_of_its_sign_in() {
    let stage = Stage::new();
    stage.sets_up.set(true);
    let mut runtime = signs_in_at_the_first_start(&stage);
    opens(&mut runtime);
    assert!(has(&runtime, "welcome-question"));
    runtime.key(KeyEvent::from(Key::Escape));
    until(&mut runtime, "the end of the first start", |runtime| {
        !has(runtime, "welcome-question")
    });
    assert!(!has(&runtime, CARD));
}
