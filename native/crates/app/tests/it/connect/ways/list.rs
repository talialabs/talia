//! The list of the ways to a machine: their order, the one in use, and taking one away.

use serde_json::{Value, json};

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

fn is_over(door: &Door) -> impl Fn(&Runtime<App>) -> bool {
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
    crate::double_press::wait(runtime, 0.6);
    runtime.click("remove-route-confirm");
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.text.as_deref() == Some(words))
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
    until(&mut runtime, "the second address", is_over(&second));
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

/// Without a way of its own it is a machine of the account, which goes with the sign-in.
#[test]
fn a_machine_that_loses_its_own_ways_is_one_of_the_account() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "its own way", is_over(&door));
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
    assert!(says(&runtime, "Sign-in refused"));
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
    until(&mut runtime, "the second address", is_over(&second));
    assert_eq!(ways(&stage).len(), 3);
    assert!(token(&stage));
}
