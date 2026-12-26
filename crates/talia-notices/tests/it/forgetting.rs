//! Each way in which an address is forgotten, and that nothing goes to it then.

use std::time::Duration;

use serde_json::json;
use talia_auth::Owner;
use talia_connect::NoPushSignature;

use crate::support::{Machine, account, asks};

/// Two devices have notices.
async fn both() -> Machine {
    let machine = Machine::new().await;
    machine.on("phone").await;
    machine.on("tablet").await;
    machine
}

/// Something happens, and only `phones` hear of it.
async fn only(machine: &Machine, phones: &[&str], what: &str) {
    let before = machine.push.got().len();
    machine.thread("one", &asks(3, "a-new-one")).await;
    machine.passes(1).await;
    let got = machine.push.hears_only(before + phones.len(), what).await;
    let mut called: Vec<_> = got[before..].iter().map(|it| it.phone.as_str()).collect();
    called.sort_unstable();
    assert_eq!(called, phones, "{what}");
    assert_eq!(machine.file().exists(), !phones.is_empty(), "{what}");
    for phone in ["phone", "tablet"] {
        let on = machine.state(phone).await["on"].as_bool();
        assert_eq!(on, Some(phones.contains(&phone)), "{what}: {phone}");
    }
}

#[tokio::test]
async fn one_that_turns_them_off() {
    let machine = both().await;
    machine.post("phone", "off", &json!({})).await;
    only(&machine, &["tablet"], "off").await;
}

#[tokio::test]
async fn one_that_is_revoked_even_in_the_same_moment() {
    let machine = both().await;
    let revoked = Owner::Key("phone-key".to_owned());
    machine.world.gone.lock().unwrap().insert(revoked);
    only(&machine, &["tablet"], "revoked").await;
}

#[tokio::test]
async fn one_whose_session_ended_while_nothing_happened() {
    let machine = Machine::new().await;
    machine.on("browser").await;
    assert!(machine.file().exists());
    let ended = Owner::Session("browser".to_owned());
    machine.world.gone.lock().unwrap().insert(ended);
    machine.passes(61).await;
    assert!(!machine.file().exists());
}

#[tokio::test]
async fn all_when_the_machine_leaves_the_account() {
    for now_in in [None, Some(account("another"))] {
        let machine = both().await;
        *machine.world.account.lock().unwrap() = Ok(now_in);
        only(&machine, &[], "another account").await;
    }
}

#[tokio::test]
async fn all_when_the_service_does_not_know_the_machine() {
    let machine = both().await;
    *machine.world.key.lock().unwrap() = Err(NoPushSignature::NotLinked);
    only(&machine, &[], "taken out of the account").await;
}

#[tokio::test]
async fn one_that_the_push_service_does_not_know() {
    for status in [404, 410] {
        let machine = Machine::new().await;
        machine.on("phone").await;
        machine.push.answers([status]);
        machine.thread("one", &asks(2, "a1")).await;
        machine.passes(1).await;
        machine.push.hears(1, "the last one").await;
        let file = machine.file();
        crate::support::soon("it is forgotten", || !file.exists()).await;
        only(&machine, &[], "gone").await;
    }
}

#[tokio::test]
async fn one_that_was_not_here_for_two_weeks() {
    let machine = both().await;
    let day = Duration::from_secs(24 * 3600);
    machine.world.clock.advance(day * 13).await;
    // Opening the page is enough.
    machine.state("tablet").await;
    machine.world.clock.advance(day).await;
    machine.rests().await;
    only(&machine, &["tablet"], "two weeks").await;
}

#[tokio::test]
async fn nobody_is_forgotten_or_called_when_that_is_not_known() {
    let machine = both().await;
    *machine.world.are_owners_read.lock().unwrap() = false;
    machine.thread("one", &asks(3, "a1")).await;
    machine.passes(5).await;
    machine
        .push
        .hears_only(0, "the sessions are not known")
        .await;
    *machine.world.are_owners_read.lock().unwrap() = true;
    let away = NoPushSignature::Away { after: None };
    *machine.world.account.lock().unwrap() = Err(away);
    machine.passes(30).await;
    machine.push.hears_only(0, "the account is not known").await;
    *machine.world.account.lock().unwrap() = Ok(Some(account("the-account")));
    machine.passes(30).await;
    machine.push.hears_only(2, "all is known again").await;
}

#[tokio::test]
async fn a_restart_forgets_nobody_and_a_damaged_file_all() {
    let machine = both().await;
    let machine = machine.restarts(Duration::from_secs(9), |_| {}).await;
    only(&machine, &["phone", "tablet"], "a restart").await;
    std::fs::write(machine.file(), "{\"phones\":").unwrap();
    let machine = machine.restarts(Duration::from_secs(9), |_| {}).await;
    assert_eq!(machine.state("phone").await["on"], false);
}
