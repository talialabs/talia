//! The list of the ways to a machine: their order, the one in use, and taking one away.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_native::app::{Phase, Screen};
use talia_native_client::Action;
use talia_native_testing::PATIENCE;

use super::*;

/// The machine is saved at this door too, behind its first address.
pub(super) fn also_at(stage: &Stage, door: &Door, token: &str) {
    change(stage, |entry| {
        let first = entry["origin"].clone();
        let routes = entry["routes"].as_array_mut().expect("both ways");
        let at = routes.iter().position(|way| way["origin"] == first);
        let way = json!({ "origin": door.origin, "token": token });
        routes.insert(at.expect("the first") + 1, way);
    });
}

fn change(stage: &Stage, change: impl FnOnce(&mut Value)) {
    let file = stage.folder.path().join("app/sessions.json");
    let text = std::fs::read(&file).expect("the file");
    let mut all: Value = serde_json::from_slice(&text).expect("the machines");
    change(&mut all["sessions"][0]);
    std::fs::write(&file, all.to_string()).expect("written");
}

fn account(stage: &Stage) -> String {
    let mut ways = ways(stage).into_iter();
    let connect = ways.find(|way| talia_native_client::connect::over_connect(way));
    connect.expect("the way over the account")
}

/// Waits as [`until`] does, and has the ways looked at again: on a slow machine the first look may
/// take longer than a way gets, and the next one by itself is a minute later.
pub(super) fn until_looked(
    runtime: &mut Runtime<App>,
    what: &str,
    done: impl Fn(&Runtime<App>) -> bool,
) {
    until_asked(runtime, what, done, App::retry_connection);
}

/// The same for the machine's own way, where SSH is not to be begun: "Retry now" would begin it.
pub(super) fn until_its_own_way(runtime: &mut Runtime<App>, door: &Door) {
    until_asked(runtime, "its own way", is_over(door), |app| {
        let main = app.main_mut().expect("the machine is shown");
        main.act(Action::RetryNow);
    });
}

fn until_asked(
    runtime: &mut Runtime<App>,
    what: &str,
    done: impl Fn(&Runtime<App>) -> bool,
    asks: impl Fn(&mut App),
) {
    let start = Instant::now();
    let mut looked = start;
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "not in time: {what}");
        if looked.elapsed() > Duration::from_secs(3) {
            looked = Instant::now();
            asks(&mut runtime.state);
        }
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn is_over(door: &Door) -> impl Fn(&Runtime<App>) -> bool {
    let origin = door.origin.clone();
    move |runtime| over(runtime).as_ref() == Some(&origin)
}

pub(super) fn lists(runtime: &mut Runtime<App>) {
    page(runtime, Page::Environments);
    runtime.frame(FRAME);
    runtime.click(&format!("machine-routes:{MACHINE}"));
    runtime.frame(FRAME);
}

pub(super) fn removes(runtime: &mut Runtime<App>, way: &str) {
    runtime.click(&format!("route-remove:{way}"));
    crate::double_press::wait(runtime, 0.8);
    runtime.click("remove-route-confirm");
}

/// Also an address and what follows it, which are two texts in a line.
pub(super) fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    let texts: Vec<&str> = { elements.iter() }
        .filter_map(|one| one.text.as_deref())
        .collect();
    texts.contains(&words) || { texts.windows(2) }.any(|two| two.join(" ") == words)
}

#[test]
fn the_ways_are_put_in_another_order_and_taken_away_one_by_one() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let second = Door::to(&stage.there.machine);
    second.opens();
    also_at(&stage, &second, TOKEN);
    let connect = account(&stage);
    let mut runtime = stage.app();
    until_looked(&mut runtime, "the second address", is_over(&second));
    lists(&mut runtime);
    assert!(says(&runtime, "3 routes") && says(&runtime, "In use"));
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");

    // The buttons do what a drag does.
    assert_eq!(ways(&stage), [&*door.origin, &*second.origin, &*connect]);
    runtime.click(&format!("route-up:{}", second.origin));
    until(&mut runtime, "the order", |_| {
        ways(&stage) == [&*second.origin, &*door.origin, &*connect]
    });
    assert_eq!(stage.store().machines()[0].origin, second.origin);
    assert!(token(&stage));
    // One that is given up changes nothing.
    runtime.state.drag_way(MACHINE, &connect, 0);
    runtime.state.let_way_go(false);
    some_frames(&mut runtime);
    assert_eq!(ways(&stage), [&*second.origin, &*door.origin, &*connect]);
    assert!(is_over(&second)(&runtime));

    // What is put first is used, also over the account.
    runtime.state.drag_way(MACHINE, &connect, 0);
    runtime.state.let_way_go(true);
    until(&mut runtime, "the way over the account", is_over_account);
    assert_eq!(ways(&stage), [&*connect, &*second.origin, &*door.origin]);
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "a way", |runtime| over(runtime).is_some());
    until(&mut runtime, "the way over the account", is_over_account);
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");

    // The one in use goes, and then the first of its own.
    lists(&mut runtime);
    removes(&mut runtime, &connect);
    until(&mut runtime, "the second address", is_over(&second));
    assert_eq!(ways(&stage), [&*second.origin, &*door.origin]);
    door.opens();
    removes(&mut runtime, &second.origin);
    until(&mut runtime, "the first address", is_over(&door));
    assert_eq!(ways(&stage), [&*door.origin]);
    assert!(token(&stage));
    // The last one stays, and what was typed.
    runtime.frame(FRAME);
    assert!(says(&runtime, "Routes"));
    let remove = format!("route-remove:{}", door.origin);
    assert!(runtime.find(&remove).is_none());
    let main = runtime.state.main().expect("its screen");
    assert!(main.draft.text.contains("half a message"));
    // The account does not bring its way back by itself.
    asks_again(&mut runtime);
    some_frames(&mut runtime);
    assert_eq!(ways(&stage), [&*door.origin]);
}

/// The machine answers at another door too, and says so itself. Where that is, as it tells it.
pub(super) fn also_tells(stage: &Stage) -> (Door, String) {
    let near = Door::to(&stage.there.machine);
    near.opens();
    // The number that every computer has beside 127.0.0.1, as one of the machine alone.
    let found = near.origin.replace("127.0.0.1", "0.0.0.0");
    let told = json!([{"httpBaseUrl": found, "kind": "lan"}]);
    *stage.there.endpoints.lock().expect("the addresses") = Some(told);
    (near, found)
}

fn at(found: &str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| over(runtime).as_deref() == Some(found)
}

const QUESTION: &str = "Found at home, not encrypted. Others in this network could read along and \
                        give commands.";

/// How often the person was told that there is such an address.
fn told_of_it(runtime: &Runtime<App>) -> usize {
    let main = runtime.state.main().expect("its screen");
    let said = main.notices_said().into_iter();
    said.filter(|(_, title, _)| title.ends_with("can be reached directly"))
        .count()
}

/// The machine tells an address at home itself: it is shown, used once the person says so, and is
/// nothing that is saved.
#[test]
fn an_address_the_machine_tells_waits_for_a_yes_that_can_be_taken_back() {
    let (stage, _own) = stage();
    let (_near, found) = also_tells(&stage);
    let mut runtime = with_both(&stage);
    until_looked(&mut runtime, "the message", |runtime| {
        told_of_it(runtime) == 1
    });
    assert!(is_over_account(&runtime));
    let main = runtime.state.main_mut().expect("its screen");
    main.close_settings();
    runtime.frame(FRAME);
    // It leads to the question.
    let elements = runtime.elements();
    let show = { elements.iter() }.find(|one| one.path.ends_with("/actions/action"));
    let show = show.expect("the button of the message").path.clone();
    runtime.click(&show);
    let press = format!("route-unencrypted:{found}");
    until(&mut runtime, "the question", |runtime| {
        runtime.find(&press).is_some()
    });
    assert!(says(&runtime, QUESTION) && says(&runtime, "Use it") && says(&runtime, &found));
    assert!(says(&runtime, "3 routes"));
    for (button, there) in [
        ("remove", false),
        ("up", true),
        ("down", true),
        ("grip", true),
    ] {
        let of = |way: &str| runtime.find(&format!("route-{button}:{way}")).is_some();
        assert!(of(&found) == there && of(&account(&stage)), "{button}");
    }

    // Not pressed, nothing happens, and it is not said again.
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    until_looked(&mut runtime, "the answer of the address", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.view.unencrypted.answers.is_some())
    });
    some_frames(&mut runtime);
    assert_eq!(told_of_it(&runtime), 0);

    lists(&mut runtime);
    runtime.click(&press);
    until(&mut runtime, "the address it told", at(&found));
    assert_eq!(ways(&stage).len(), 2);
    runtime.frame(FRAME);
    assert!(says(&runtime, "In use") && says(&runtime, "Stop using it"));
    let words = format!("{found} · found automatically, not encrypted");
    assert!(says(&runtime, &words) && !says(&runtime, QUESTION));

    // The next start goes there too, until the yes is taken back.
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "the address it told", at(&found));
    lists(&mut runtime);
    runtime.click(&press);
    until(&mut runtime, "the way over the account", is_over_account);
    until(&mut runtime, "the question", |runtime| {
        says(runtime, QUESTION)
    });
    assert!(!stage.store().allows_unencrypted(MACHINE));
    signs_out(&mut runtime);
    until(&mut runtime, "the end of it", |runtime| {
        over(runtime).is_none()
    });
}

/// An order is on the disk a moment after it shows. The app waits for that when it quits; a test that
/// drops it does not, as with [`until_forgotten`].
fn until_ordered(stage: &Stage, runtime: &mut Runtime<App>, order: &[&str]) {
    let server = stage.folder.path().join("app/servers").join(MACHINE);
    let kept = || {
        let mut copies = std::fs::read_dir(&server).ok()?.flatten();
        copies.find_map(|copy| {
            let text = std::fs::read(copy.path().join("found.json")).ok()?;
            serde_json::from_slice::<Value>(&text).ok()
        })
    };
    until(runtime, "the order on the disk", |_| {
        kept().is_some_and(|file| file["told"]["order"] == json!(order))
    });
}

/// It has a place among the others that the person can change, also behind the account.
#[test]
fn an_address_the_machine_tells_can_be_moved() {
    let stage = Stage::new();
    let (_near, found) = also_tells(&stage);
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the way over the account", is_over_account);
    runtime.state.use_unencrypted(MACHINE, true);
    until(&mut runtime, "the address it told", at(&found));
    let connect = account(&stage);
    let listed = |runtime: &Runtime<App>| -> Vec<String> {
        let top = |way: &str| {
            let grip = runtime.find(&format!("route-grip:{way}"));
            grip.expect("its grip").1
        };
        let mut ways = vec![found.clone(), connect.clone()];
        ways.sort_by(|one, other| top(one).total_cmp(&top(other)));
        ways
    };
    lists(&mut runtime);
    assert_eq!(listed(&runtime), [&*found, &*connect]);
    runtime.click(&format!("route-down:{found}"));
    until(&mut runtime, "the way over the account", is_over_account);
    until(&mut runtime, "the order", |runtime| {
        listed(runtime) == [&*connect, &*found]
    });
    // It is nothing that is saved.
    assert_eq!(ways(&stage), [&*connect]);

    // The next start goes by it.
    until_ordered(&stage, &mut runtime, &[&connect, &found]);
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    lists(&mut runtime);
    until(&mut runtime, "both", |runtime| {
        runtime.find(&format!("route-up:{found}")).is_some()
    });
    assert_eq!(listed(&runtime), [&*connect, &*found]);
    runtime.state.drag_way(MACHINE, &connect, 1);
    runtime.state.let_way_go(true);
    until(&mut runtime, "the address it told", at(&found));
    until(&mut runtime, "the order", |runtime| {
        listed(runtime) == [&*found, &*connect]
    });
}

/// The first one was for what lay there before, as a route that goes lets the next come up.
#[test]
fn the_second_of_two_quick_presses_allows_no_address_without_encryption() {
    use crate::double_press::{middle, places, press, wait};
    let (stage, _own) = stage();
    let (_near, found) = also_tells(&stage);
    let mut runtime = with_both(&stage);
    lists(&mut runtime);
    let button = format!("route-unencrypted:{found}");
    until_looked(&mut runtime, "the question", |runtime| {
        runtime.find(&button).is_some()
    });
    let connect = account(&stage);
    runtime.update(|app, _| app.ask_to_remove_way(Some((MACHINE, &connect))));
    wait(&mut runtime, 1.1);
    let there = |runtime: &Runtime<App>| runtime.find("remove-route-over").is_some();
    assert!(there(&runtime));
    let place = places(&runtime, &button)[0];
    press(&mut runtime, middle(place));
    runtime.update(|app, _| app.ask_to_remove_way(None));
    let mut frames = 0;
    while there(&runtime) {
        runtime.frame(FRAME);
        frames += 1;
        assert!(frames < 30, "too late for a second press");
    }
    assert_eq!(places(&runtime, &button), [place], "it lies elsewhere now");
    press(&mut runtime, middle(place));
    some_frames(&mut runtime);
    assert!(!stage.store().allows_unencrypted(MACHINE));
    assert!(says(&runtime, QUESTION));

    wait(&mut runtime, 1.1);
    press(&mut runtime, middle(place));
    until(&mut runtime, "the yes", |_| {
        stage.store().allows_unencrypted(MACHINE)
    });
}

/// Paired directly it is still nothing among the saved servers, and goes with the account.
#[test]
fn an_address_the_machine_tells_is_paired_directly() {
    let stage = Stage::new();
    let (_near, found) = also_tells(&stage);
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the way over the account", is_over_account);
    runtime.state.use_unencrypted(MACHINE, true);
    until(&mut runtime, "the address it told", at(&found));
    let connect = account(&stage);
    let kept = stage.folder.path().join("app/direct.json");
    let press = format!("route-direct:{found}");
    let remove = format!("route-remove:{found}");
    let paired = format!("{found} · paired directly, not encrypted");
    lists(&mut runtime);
    assert!(says(&runtime, "Pair directly") && runtime.find(&remove).is_none());
    runtime.click(&press);
    until(&mut runtime, "it is paired", |runtime| {
        says(runtime, &paired)
    });
    until(&mut runtime, "the button goes", |runtime| {
        runtime.find(&press).is_none()
    });
    assert!(kept.exists() && at(&found)(&runtime));
    assert_eq!(ways(&stage), [&*connect]);

    // It is there at the next start, until the person takes it away.
    drop(runtime);
    let mut runtime = stage.app();
    until(&mut runtime, "the address it told", at(&found));
    lists(&mut runtime);
    assert!(says(&runtime, &paired));
    removes(&mut runtime, &found);
    let alone = format!("{found} · found automatically, not encrypted");
    until(&mut runtime, "it is found alone", |runtime| {
        says(runtime, &alone) && runtime.find(&press).is_some()
    });
    until(&mut runtime, "nothing is kept", |_| !kept.exists());

    // Signed out, nothing of it is left.
    runtime.click(&press);
    until(&mut runtime, "it is paired", |_| kept.exists());
    signs_out(&mut runtime);
    until(&mut runtime, "the end of it", |_| !kept.exists());
}

/// What the machine gives without Talia Connect is not to last longer than that is out.
#[test]
fn nothing_is_paired_directly_while_talia_connect_is_out() {
    for (scene, is_out) in [
        ("connect-routes-found", false),
        ("connect-routes-out", true),
    ] {
        let runtime = crate::scene(scene);
        let button = "route-direct:http://192.168.1.20:3773";
        let mut all = runtime.elements().into_iter();
        let button = all.find(|one| one.key.as_deref() == Some(button));
        let button = button.expect("the button");
        assert_eq!(button.disabled, is_out, "{scene}");
        let why = button.help.as_deref().expect("its help");
        assert_eq!(why.starts_with("Talia Connect cannot be reached"), is_out);
    }
}

/// Only the account opens such an address: a pairing would be refused there, and one from before is
/// not used.
#[test]
fn nothing_is_paired_directly_where_only_the_account_gets_in() {
    let runtime = crate::scene("connect-routes-at-home");
    let (home, other) = ("http://192.168.1.20:3773", "http://100.80.1.2:3773");
    let offers = |origin: &str| runtime.find(&format!("route-direct:{origin}")).is_some();
    assert!(!offers(home) && offers(other));
    let found = format!("{home} · found automatically, not encrypted");
    assert!(says(&runtime, &found) && !says(&runtime, "paired directly"));
}

/// Over an address that was paired directly no other can be paired, so there is no button that helps.
#[test]
fn a_refused_pairing_says_what_helps_where_nothing_can_be_paired() {
    let runtime = crate::scene("connect-routes-refused");
    let near = "http://192.168.1.20:3773";
    assert!(says(&runtime, "Sign-in refused"));
    assert!(says(
        &runtime,
        "The host refused this device's sign-in. Remove this route, or connect through Talia \
         Connect and pair it again."
    ));
    assert!(runtime.find(&format!("route-direct:{near}")).is_none());
    assert!(runtime.find(&format!("route-remove:{near}")).is_some());
}

/// What a machine told over SSH can be taken away and had back. The only way of its own cannot.
#[test]
fn an_address_told_over_ssh_can_be_taken_away_and_used_again() {
    let near = "https://workshop.example.ts.net";
    let ssh = "route-remove:http://0123456789abcdef.ssh.invalid";
    let (remove, again) = (
        format!("route-remove:{near}"),
        format!("route-again:{near}"),
    );
    let runtime = crate::scene("connect-routes-ssh");
    assert!(runtime.find(&remove).is_some() && runtime.find(ssh).is_none());
    assert!(runtime.find(&again).is_none());

    // Away, it stays a route that can be removed.
    let runtime = crate::scene("connect-routes-ssh-away");
    assert!(runtime.find(&remove).is_some() && runtime.find(&again).is_none());

    let runtime = crate::scene("connect-routes-ssh-removed");
    assert!(runtime.find(&again).is_some());
    assert!(runtime.find(&remove).is_none() && runtime.find(ssh).is_none());

    let runtime = crate::scene("connect-routes-ssh-older");
    assert!(says(
        &runtime,
        "This machine is on Tailscale too. Update talia on it to connect that way by itself, or \
         add its Tailscale address with “Add route”."
    ));
}

/// What the account says of the machine is not where it is reached.
#[test]
fn news_of_the_account_leave_an_address_in_use_as_it_is() {
    let stage = Stage::new();
    let (_near, found) = also_tells(&stage);
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the way over the account", is_over_account);
    runtime.state.use_unencrypted(MACHINE, true);
    until(&mut runtime, "the address it told", at(&found));
    heard_again(&stage, &mut runtime);
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.origin, found);
}

/// Without a way of its own it is a machine of the account, which goes with the sign-in.
#[test]
fn a_machine_that_loses_its_own_ways_is_one_of_the_account() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until_looked(&mut runtime, "its own way", is_over(&door));
    heard_again(&stage, &mut runtime);
    page(&mut runtime, Page::Environments);
    let add = format!("connect-add:{MACHINE}");
    until(&mut runtime, "the button", |runtime| {
        runtime.find(&add).is_some()
    });
    runtime.click(&add);
    until(&mut runtime, "both", |_| ways(&stage).len() == 2);
    let connect = account(&stage);
    lists(&mut runtime);
    removes(&mut runtime, &door.origin);
    until(&mut runtime, "the way over the account", is_over_account);
    assert_eq!(ways(&stage), [&*connect]);
    some_frames(&mut runtime);
    assert!(is_over_account(&runtime));
    signs_out(&mut runtime);
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
}

#[test]
fn a_way_on_which_the_sign_in_is_refused_says_so_and_what_helps() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let second = Door::to(&stage.there.machine);
    second.opens();
    also_at(&stage, &second, "a token of before");
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    lists(&mut runtime);
    until_looked(&mut runtime, "the refusal", |runtime| {
        says(runtime, "Sign-in refused")
    });
    let words = "The host refused this device's sign-in. Pair this address again.";
    assert!(says(&runtime, words));
    let pair = |one: &Door| format!("route-pair:{}", one.origin);
    assert!(runtime.find(&pair(&door)).is_none(), "it is only away");
    assert!(runtime.find(&pair(&second)).is_some());

    // Paired once more, that way alone has the new token.
    let session = Session {
        origin: second.origin.clone(),
        environment_id: MACHINE.to_owned(),
        label: "Workshop".to_owned(),
        token: TOKEN.into(),
    };
    stage.store().save(&session).expect("saved");
    drop(runtime);
    let mut runtime = stage.app();
    until_looked(&mut runtime, "the second address", is_over(&second));
    assert_eq!(ways(&stage).len(), 3);
    assert!(token(&stage));
}

/// Takes a way out of the file, as another copy of the app does.
pub(super) fn is_gone(stage: &Stage, way: &str) {
    assert!(stage.store().remove_way(MACHINE, way).expect("the file"));
}

/// One copy of the app takes the machine's own way away. The other signs out before it hears of
/// that: the machine has no way left, and neither its screen nor its connection stays.
#[test]
fn signed_out_after_its_own_way_went_the_machine_goes_with_its_screen() {
    let (stage, door) = stage();
    let mut runtime = with_both(&stage);
    door.opens();
    runtime.state.retry_connection();
    until_looked(&mut runtime, "its own way", is_over(&door));
    is_gone(&stage, &door.origin);
    signs_out(&mut runtime);
    until(&mut runtime, "the end of its screen", |runtime| {
        runtime.state.main().is_none()
    });
    assert_eq!(saved(&stage), []);
    assert!(runtime.state.machines.known.is_empty());
    some_frames(&mut runtime);
    assert!(runtime.state.main().is_none());
}

/// What another copy took away is not used any more once this one has read the file.
#[test]
fn a_screen_whose_way_another_copy_took_away_goes_by_what_is_left() {
    let (stage, door) = stage();
    let mut runtime = with_both(&stage);
    door.opens();
    until_looked(&mut runtime, "its own way", is_over(&door));
    is_gone(&stage, &door.origin);
    runtime.state.add_machine();
    some_frames(&mut runtime);
    runtime.update(|app, tx| app.leave_pairing(tx));
    until(&mut runtime, "the way over the account", is_over_account);
    signs_out(&mut runtime);
    until(&mut runtime, "the end of it", |_| saved(&stage).is_empty());
    until(&mut runtime, "the end of its screen", |runtime| {
        runtime.state.main().is_none()
    });
}

/// The list was read, and the way is gone before its token is asked for.
#[test]
fn a_way_that_is_listed_and_not_in_the_file_is_not_asked_for_without_end() {
    let (stage, door) = stage();
    let mut runtime = with_both(&stage);
    let second = Door::to(&stage.there.machine);
    also_at(&stage, &second, TOKEN);
    // It reads the list, and tells nobody of it before the next frame.
    runtime.state.add_machine();
    is_gone(&stage, &second.origin);
    some_frames(&mut runtime);
    assert_eq!(ways(&stage), [door.origin.clone(), account(&stage)]);
    runtime.update(|app, tx| app.leave_pairing(tx));
    until(&mut runtime, "the way over the account", is_over_account);
}

/// The machine answers at a new address when the second one is to be paired again: the first, which
/// works, is not what gives its place.
#[test]
fn pair_again_at_one_way_replaces_that_way_and_no_other() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    door.opens();
    let second = Door::to(&stage.there.machine);
    second.opens();
    also_at(&stage, &second, "a token of before");
    let moved = Door::to(&stage.there.machine);
    moved.opens();
    let given = (200, json!({ "access_token": TOKEN }));
    let path = "machine/oauth/token".to_owned();
    { stage.there.instead.lock().expect("instead") }.insert(path, given);

    let mut runtime = stage.app();
    until_looked(&mut runtime, "its own way", is_over(&door));
    runtime.update(|app, tx| app.pair_way_again(MACHINE, Some(&second.origin), tx));
    let Screen::Pairing(pairing) = &mut runtime.state.screen else {
        panic!("no pairing screen");
    };
    assert!(pairing.link.text.contains(&second.origin));
    pairing.link = rune::TextEdit::new(format!("{}/pair#token=a-code", moved.origin));
    runtime.state.pair();
    until(&mut runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    assert!(matches!(&runtime.state.screen, Screen::Pairing(pairing)
        if matches!(&pairing.phase, Phase::Replace { was, .. } if *was == second.origin)));
    let start = Instant::now();
    // A press in the first moment is not taken for an answer.
    while runtime.find("replace-confirm").is_some() {
        assert!(start.elapsed() < PATIENCE, "the question is not answered");
        runtime.click("replace-confirm");
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(50));
    }
    until(&mut runtime, "it saved", |_| {
        ways(&stage).contains(&moved.origin)
    });
    let now = ways(&stage);
    assert_eq!(now.len(), 3);
    assert!(now.contains(&door.origin) && !now.contains(&second.origin));
}

/// Another copy changed the ways since the list was read.
#[test]
fn an_order_of_other_ways_is_not_kept_and_that_is_said() {
    let (stage, door) = stage();
    let mut runtime = with_both(&stage);
    let connect = account(&stage);
    let second = Door::to(&stage.there.machine);
    also_at(&stage, &second, TOKEN);
    runtime.state.move_way(MACHINE, &connect, false);
    runtime.frame(FRAME);
    assert!(says(&runtime, "The order of the routes was not kept"));
    let now = [&*door.origin, &*second.origin, &*connect];
    assert_eq!(ways(&stage), now);
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    assert!(says(&runtime, "3 routes"));
}
