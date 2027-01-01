//! SSH behind another way, which may ask for a password: when it is begun, and what a page that is
//! left makes of it. Beside them, what is asked where a machine is known without an address.

use serde_json::json;
use talia_native_client::ssh::{Saved, Target};
use tokio::sync::Semaphore;

use super::add::{
    PAIRING, at_its_door, at_ssh, chooses_ssh, draft, gives, opens, over_ssh, presses, takes,
};
use super::list::{is_gone, is_over, says, until_its_own_way, until_looked};
use super::shut::{NEW, Ssh};
use super::*;

thread_local! {
    /// When this test began. Its time stands still unless it moves it on.
    static BEGAN: i64 = now();
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn clock() -> i64 {
    BEGAN.with(|began| began + LATER.get())
}

fn passes(milliseconds: i64) {
    LATER.set(LATER.get() + milliseconds);
}

/// The machine has a way over SSH behind its address.
fn also_over_ssh(stage: &Stage) -> String {
    let origin = over_ssh();
    let way = Session {
        origin: origin.clone(),
        environment_id: MACHINE.to_owned(),
        label: "Workshop".to_owned(),
        token: TOKEN.into(),
    };
    stage.store().add_way(&way).expect("saved");
    Saved::change(&stage.store(), |saved| {
        let target = Target::typed("workshop", "", "").expect("a name");
        saved.machines.insert(MACHINE.to_owned(), target);
    })
    .expect("saved");
    origin
}

fn starts(stage: &Stage, ssh: &Ssh) -> Runtime<App> {
    let host = host_with(stage.store(), clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    at_ssh(&mut runtime, ssh);
    runtime
}

/// The machine at an open door and over SSH, connected at the door.
fn with_ssh() -> (Stage, Door, Ssh, String, Runtime<App>) {
    let (stage, door) = stage();
    let ssh = Ssh::to(&stage.there.machine);
    let origin = also_over_ssh(&stage);
    door.opens();
    let mut runtime = starts(&stage, &ssh);
    until_looked(&mut runtime, "its own way", is_over(&door));
    (stage, door, ssh, origin, runtime)
}

fn is_at(origin: &str) -> impl Fn(&Runtime<App>) -> bool {
    move |runtime| over(runtime).as_deref() == Some(origin)
}

/// Whether SSH is being made or is there.
fn is_begun(runtime: &Runtime<App>) -> bool {
    let ssh = &runtime.state.ssh;
    ssh.connecting(MACHINE) || ssh.linked(MACHINE)
}

fn goes_away(runtime: &mut Runtime<App>, door: &Door) {
    door.shuts();
    until(runtime, "the wait", |runtime| over(runtime).is_none());
    some_frames(runtime);
    assert!(!is_begun(runtime), "it may come right back");
}

/// The connection ends from outside, as when the network goes.
fn ends(ssh: &Ssh) {
    let master = std::fs::read_to_string(ssh.folder.path().join("master")).expect("a master");
    let ended = std::process::Command::new("kill").arg(master).status();
    assert!(ended.expect("kill").success());
}

#[test]
fn ssh_behind_another_way_is_not_begun_before_it_is_needed() {
    let (_stage, door, _ssh, origin, mut runtime) = with_ssh();
    passes(60_000);
    some_frames(&mut runtime);
    assert!(is_over(&door)(&runtime) && !is_begun(&runtime));
    goes_away(&mut runtime, &door);
    passes(2_999);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime), "it may come right back");
    passes(1);
    until_looked(&mut runtime, "SSH", is_at(&origin));
}

/// A computer that woke up, or changed its network: both are away, and the address may be back at
/// once.
#[test]
fn ssh_that_ends_waits_for_the_way_before_it() {
    let (_stage, door, ssh, origin, mut runtime) = with_ssh();
    goes_away(&mut runtime, &door);
    passes(3_000);
    until_looked(&mut runtime, "SSH", is_at(&origin));

    ends(&ssh);
    until(&mut runtime, "the end of it", |runtime| {
        !runtime.state.ssh.linked(MACHINE)
    });
    some_frames(&mut runtime);
    passes(2_999);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime), "it was begun at once");
    passes(1);
    until_looked(&mut runtime, "SSH", is_at(&origin));
}

/// Its address was away, as when Tailscale is off, and SSH carries the machine.
#[test]
fn from_ssh_it_goes_back_to_the_address_without_a_break() {
    talia_native_client::tailscale_has(&[]);
    let (_stage, door, _ssh, origin, mut runtime) = with_ssh();
    goes_away(&mut runtime, &door);
    passes(3_000);
    until_looked(&mut runtime, "SSH", is_at(&origin));
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");

    door.opens();
    // The system says nothing of it and nobody presses anything. By itself the app would look only
    // after a minute, which is longer than this waits.
    talia_native_client::tailscale_has(&[[100, 64, 0, 1].into()]);
    let broke = Cell::new(false);
    until(&mut runtime, "its own way", |runtime| {
        let way = over(runtime);
        broke.set(broke.get() || way.is_none());
        way.as_ref() == Some(&door.origin)
    });
    assert!(!broke.get(), "it was connected all the while");
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.draft.text.to_string(), "half a message");
}

#[test]
fn ssh_that_failed_is_tried_again_once_the_machine_was_reached() {
    let (_stage, door, ssh, origin, mut runtime) = with_ssh();
    runtime.state.ssh.options = ssh.options(false);
    goes_away(&mut runtime, &door);
    passes(3_000);
    let failed = |runtime: &Runtime<App>| runtime.state.ssh.trouble(MACHINE).is_some();
    until(&mut runtime, "the failure", failed);
    runtime.state.ssh.options = ssh.options(true);
    passes(60_000);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime), "it is asked again and again");

    door.opens();
    until_its_own_way(&mut runtime, &door);
    goes_away(&mut runtime, &door);
    passes(3_000);
    until_looked(&mut runtime, "SSH", is_at(&origin));
}

/// The network's failures pass, so SSH behind another way goes on as well, and ends with the need.
#[test]
fn ssh_behind_another_way_is_tried_until_one_of_them_is_there() {
    let (_stage, door, ssh, origin, mut runtime) = with_ssh();
    let file = ssh.folder.path().join("scenario.json");
    let good = std::fs::read_to_string(&file).expect("the scenario");
    let bad = json!({ "says": "ssh: connect to host workshop port 22: Network is unreachable" });
    let fails = |runtime: &mut Runtime<App>| {
        std::fs::write(&file, bad.to_string()).expect("written");
        passes(3_000);
        until(runtime, "the wait for the next try", |runtime| {
            runtime.state.ssh.next_try(MACHINE).is_some()
        });
        std::fs::write(&file, &good).expect("written");
    };
    goes_away(&mut runtime, &door);
    fails(&mut runtime);
    door.opens();
    until_its_own_way(&mut runtime, &door);
    some_frames(&mut runtime);
    assert_eq!(runtime.state.ssh.next_try(MACHINE), None);
    passes(600_000);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime), "nobody needs it");

    goes_away(&mut runtime, &door);
    fails(&mut runtime);
    passes(300_000);
    until_looked(&mut runtime, "SSH", is_at(&origin));
}

/// A computer that comes home: its address answers in a moment, and nobody is to type a password for
/// that. When it does answer, the question goes.
#[test]
fn ssh_that_may_ask_waits_for_the_other_ways_after_a_wake_and_goes_when_one_is_there() {
    let (_stage, door, ssh, _origin, mut runtime) = with_ssh();
    let at = ssh.folder.path();
    let is = |scenario: serde_json::Value| {
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    };
    is(json!({ "says": "ssh: connect to host workshop port 22: Network is unreachable" }));
    goes_away(&mut runtime, &door);
    passes(3_000);
    until(&mut runtime, "the wait for the next try", |runtime| {
        runtime.state.ssh.next_try(MACHINE).is_some()
    });
    is(json!({ "home": at.join("there"), "asks": [["me@workshop's password: ", "made-up"]] }));
    runtime.state.woke(talia_native_client::Wake::Network);
    some_frames(&mut runtime);
    passes(2_999);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime), "it was begun at once");
    passes(1);
    let asks = |runtime: &Runtime<App>| runtime.state.ssh.asked().is_some();
    until(&mut runtime, "the question", asks);

    door.opens();
    until_its_own_way(&mut runtime, &door);
    some_frames(&mut runtime);
    assert!(!asks(&runtime) && !is_begun(&runtime), "nobody needs it");
}

/// Somebody pressed "Retry now", and the computer sleeps while that try hangs: the next one is theirs
/// too. It waits for no other way, and its question stays when one is there.
#[test]
fn a_press_is_kept_when_a_wake_begins_another_try() {
    a_press_is_kept_after(2, |runtime, _| {
        runtime.state.woke(talia_native_client::Wake::Slept);
    });
}

/// A change of the network puts no other try in the place of one that somebody pressed for.
#[test]
fn a_press_is_kept_when_the_network_changes_just_after_it() {
    a_press_is_kept_after(1, |runtime, folder| {
        for _ in 0..4 {
            runtime.state.woke(talia_native_client::Wake::Network);
            some_frames(runtime);
            passes(4_000);
            some_frames(runtime);
        }
        std::fs::write(folder.join("goes-on"), "").expect("the word");
    });
}

/// `tried`: how many tries there are in all, from the press on.
fn a_press_is_kept_after(tried: usize, wakes: impl Fn(&mut Runtime<App>, &std::path::Path)) {
    let (_stage, door, ssh, _origin, mut runtime) = with_ssh();
    let at = ssh.folder.path();
    let is = |scenario: serde_json::Value| {
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    };
    let tries = || {
        let calls = std::fs::read_to_string(at.join("calls")).unwrap_or_default();
        calls.lines().filter(|call| call.contains("\"-M\"")).count()
    };
    is(json!({ "says": "ssh: connect to host workshop port 22: Network is unreachable" }));
    goes_away(&mut runtime, &door);
    passes(3_000);
    until(&mut runtime, "the wait for the next try", |runtime| {
        runtime.state.ssh.next_try(MACHINE).is_some()
    });
    let before = tries();
    let asks = [["me@workshop's password: ", "made-up"]];
    is(json!({ "home": at.join("there"), "hangs": true, "asks": asks }));
    runtime.state.retry_connection();
    until(&mut runtime, "the try that hangs", |_| tries() > before);

    is(json!({ "home": at.join("there"), "asks": asks }));
    wakes(&mut runtime, at);
    let asks = |runtime: &Runtime<App>| runtime.state.ssh.asked().is_some();
    // The time stands still from here: one that nobody pressed for would wait three seconds.
    until(&mut runtime, "the question at once", asks);
    assert_eq!(tries(), before + tried);

    door.opens();
    until_its_own_way(&mut runtime, &door);
    some_frames(&mut runtime);
    assert!(asks(&runtime), "somebody pressed for it");
}

#[test]
fn ssh_that_is_put_first_is_begun_also_after_it_failed() {
    let (stage, door, ssh, origin, mut runtime) = with_ssh();
    runtime.state.ssh.options = ssh.options(false);
    goes_away(&mut runtime, &door);
    passes(3_000);
    until(&mut runtime, "the failure", |runtime| {
        runtime.state.ssh.trouble(MACHINE).is_some()
    });
    door.opens();
    until_its_own_way(&mut runtime, &door);
    runtime.state.ssh.options = ssh.options(true);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime));
    runtime.update(|app, _| app.move_way(MACHINE, &origin, false));
    until_looked(&mut runtime, "SSH", is_at(&origin));
    assert_eq!(ways(&stage), [&*origin, &*door.origin]);
}

fn was_run(ssh: &Ssh) -> bool {
    ssh.folder.path().join("calls").exists()
}

/// Another copy of the app took the way over SSH away, or the whole machine, and this one has not
/// read the list since.
#[test]
fn ssh_that_another_copy_took_away_is_not_begun() {
    for machine in [false, true] {
        let (stage, door, ssh, origin, mut runtime) = with_ssh();
        if machine {
            stage.store().remove(MACHINE).expect("the file");
        } else {
            is_gone(&stage, &origin);
        }
        goes_away(&mut runtime, &door);
        assert_eq!(runtime.state.machines.known.len(), 1);
        passes(3_000);
        some_frames(&mut runtime);
        some_frames(&mut runtime);
        assert!(!is_begun(&runtime) && runtime.state.ssh.trouble(MACHINE).is_none());
        assert!(!was_run(&ssh), "ssh was run");
        assert!(Saved::read(&stage.store()).machines.is_empty());
    }
}

/// The same where SSH comes first and has ended.
#[test]
fn ssh_that_ended_is_not_begun_again_when_another_copy_took_it_away() {
    let (stage, door, ssh, origin, mut runtime) = with_ssh();
    runtime.update(|app, _| app.move_way(MACHINE, &origin, false));
    until_looked(&mut runtime, "SSH", is_at(&origin));
    is_gone(&stage, &origin);
    let calls = ssh.folder.path().join("calls");
    std::fs::remove_file(&calls).expect("it was run");
    ends(&ssh);
    until(&mut runtime, "the end of it", |runtime| {
        !runtime.state.ssh.linked(MACHINE)
    });
    until_its_own_way(&mut runtime, &door);
    assert!(!is_begun(&runtime));
    // To look whether it is still there is not to begin it.
    let calls = std::fs::read_to_string(calls).unwrap_or_default();
    assert!(!calls.contains("\"-M\""), "it was run: {calls}");
}

/// What cannot be read says nothing about what was taken away.
#[test]
fn ssh_is_begun_when_the_list_cannot_be_read() {
    let (stage, door, _ssh, origin, mut runtime) = with_ssh();
    goes_away(&mut runtime, &door);
    let file = stage.folder.path().join("app/sessions.json");
    let kept = std::fs::read(&file).expect("the list");
    std::fs::write(&file, "{").expect("written");
    passes(3_000);
    until_looked(&mut runtime, "SSH", is_at(&origin));
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));
    std::fs::write(&file, kept).expect("written");
}

/// The address went just before the computer slept. The time that it slept is no wait.
#[test]
fn the_wait_for_another_way_begins_anew_after_a_sleep() {
    let (_stage, door, ssh, origin, mut runtime) = with_ssh();
    goes_away(&mut runtime, &door);
    passes(3_600_000);
    some_frames(&mut runtime);
    passes(2_999);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime) && !was_run(&ssh), "it slept");
    passes(1);
    until_looked(&mut runtime, "SSH", is_at(&origin));
}

/// Started away from home: until the sign-in is read and Talia Connect carries the machine, it
/// takes longer than an address does.
#[test]
fn talia_connect_before_ssh_gets_the_longer_wait() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let ssh = Ssh::to(&stage.there.machine);
    let origin = also_over_ssh(&stage);
    let connect = ways(&stage).pop().expect("the account");
    let order = [door.origin.clone(), connect, origin];
    assert!(stage.store().order_ways(MACHINE, &order).expect("the file"));
    assert_eq!(ways(&stage), order);
    let mut runtime = starts(&stage, &ssh);
    some_frames(&mut runtime);
    passes(9_999);
    some_frames(&mut runtime);
    assert!(!is_begun(&runtime) && !was_run(&ssh), "it had no time");
    stage.give_account(&mut runtime);
    until(&mut runtime, "the way over the account", is_over_account);
    assert!(!was_run(&ssh));
}

/// Away from home a machine of the account is reached without a password.
#[test]
fn ssh_is_not_begun_while_the_account_carries_the_machine() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let ssh = Ssh::to(&stage.there.machine);
    let origin = also_over_ssh(&stage);
    assert_eq!(ways(&stage)[..2], [&*door.origin, &*origin]);
    let mut runtime = starts(&stage, &ssh);
    stage.give_account(&mut runtime);
    until(&mut runtime, "the way over the account", is_over_account);
    passes(60_000);
    some_frames(&mut runtime);
    passes(60_000);
    some_frames(&mut runtime);
    assert!(is_over_account(&runtime) && !is_begun(&runtime));
    assert!(!was_run(&ssh), "ssh was run");
}

/// Whoever pairs with the machine from now on waits until the test lets it. What was asked before is
/// forgotten: a connection over the account gets its token at the same place.
fn holds_pairing(stage: &Stage) -> Arc<Semaphore> {
    stage.there.heard.lock().expect("heard").clear();
    let held = Arc::new(Semaphore::new(0));
    { stage.there.held.lock().expect("what waits") }.insert(PAIRING.to_owned(), Arc::clone(&held));
    held
}

fn until_paired(runtime: &mut Runtime<App>, stage: &Stage) {
    until(runtime, "the question", |_| stage.there.count(PAIRING) == 1);
}

#[test]
fn a_way_over_ssh_whose_code_is_used_is_kept_after_the_page_was_left() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let ssh = Ssh::to(&stage.there.machine);
    at_ssh(&mut runtime, &ssh);
    gives(&stage, NEW);
    let held = holds_pairing(&stage);
    opens(&mut runtime);
    chooses_ssh(&mut runtime);
    until_paired(&mut runtime, &stage);
    runtime.update(|app, tx| app.leave_pairing(tx));
    some_frames(&mut runtime);
    assert_eq!(ways(&stage), [&*door.origin]);
    held.add_permits(1);
    let origin = over_ssh();
    until(&mut runtime, "both ways", |_| {
        ways(&stage) == [&*door.origin, &*origin]
    });
    some_frames(&mut runtime);
    assert!(says(
        &runtime,
        "Workshop can now be reached over SSH workshop."
    ));
    assert!(runtime.state.ssh.linked(MACHINE));
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));
    assert!(is_over(&door)(&runtime));
    assert_eq!(draft(&runtime), "half a message");
}

/// Each try uses a code up, and leaves a client of this app on the machine.
#[test]
fn a_machine_that_is_still_being_added_over_ssh_is_not_added_twice() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let ssh = Ssh::to(&stage.there.machine);
    at_ssh(&mut runtime, &ssh);
    gives(&stage, NEW);
    let held = holds_pairing(&stage);
    opens(&mut runtime);
    chooses_ssh(&mut runtime);
    until_paired(&mut runtime, &stage);
    runtime.update(|app, tx| app.leave_pairing(tx));
    some_frames(&mut runtime);
    let words = "This machine is still being added over SSH. Try again in a moment.";
    for route in [true, false] {
        if route {
            opens(&mut runtime);
        } else {
            runtime.state.add_machine();
            runtime.frame(FRAME);
        }
        chooses_ssh(&mut runtime);
        some_frames(&mut runtime);
        let form = runtime.state.ssh.form.as_ref().expect("the form");
        assert_eq!(form.problem.as_deref(), Some(words));
        assert!(!runtime.state.ssh.adding());
        runtime.update(|app, tx| app.leave_pairing(tx));
        some_frames(&mut runtime);
    }
    held.add_permits(1);
    until(&mut runtime, "both ways", |_| {
        ways(&stage) == [&*door.origin, &*over_ssh()]
    });
    assert_eq!(stage.there.count(PAIRING), 1, "a second code was used");
}

/// Nothing is left on the other machine by then.
#[test]
fn ssh_that_still_asks_for_a_password_is_given_up_with_the_page() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let ssh = Ssh::to(&stage.there.machine);
    let at = ssh.folder.path();
    let asks =
        json!({ "home": at.join("there"), "asks": [["me@workshop's password: ", "made-up"]] });
    std::fs::write(at.join("scenario.json"), asks.to_string()).expect("the scenario");
    at_ssh(&mut runtime, &ssh);
    opens(&mut runtime);
    chooses_ssh(&mut runtime);
    until(&mut runtime, "the question", |runtime| {
        runtime.state.ssh.asked().is_some()
    });
    runtime.update(|app, tx| app.leave_pairing(tx));
    some_frames(&mut runtime);
    assert!(runtime.state.ssh.asked().is_none() && !runtime.state.ssh.adding());
    assert_eq!(stage.there.count(PAIRING), 0);
    assert_eq!(ways(&stage), [&*door.origin]);
}

/// "Add environment" over SSH, left when the code was used: a machine that is not known is added,
/// and one that is saved at an address keeps that.
#[test]
fn an_environment_over_ssh_is_kept_after_the_page_was_left_unless_it_has_to_be_asked() {
    for known in [false, true] {
        let (stage, door) = stage();
        let mut runtime = at_its_door(&stage, &door);
        let ssh = Ssh::to(&stage.there.machine);
        at_ssh(&mut runtime, &ssh);
        gives(&stage, NEW);
        if !known {
            *stage.there.claims.lock().expect("the claim") = Some("environment-2".to_owned());
        }
        let held = holds_pairing(&stage);
        runtime.state.add_machine();
        runtime.frame(FRAME);
        chooses_ssh(&mut runtime);
        until_paired(&mut runtime, &stage);
        runtime.update(|app, tx| app.leave_pairing(tx));
        some_frames(&mut runtime);
        held.add_permits(1);
        if known {
            let words = format!(
                "The server reached over SSH says it is the one saved with the address {}. \
                 Nothing was saved. Pair it again to choose.",
                door.origin
            );
            until(&mut runtime, "the words", |runtime| says(runtime, &words));
            assert_eq!(ways(&stage), [&*door.origin]);
            assert!(Saved::read(&stage.store()).machines.is_empty());
        } else {
            until(&mut runtime, "the machine", |_| saved(&stage).len() == 2);
            let machines = Saved::read(&stage.store()).machines;
            assert!(machines.contains_key("environment-2"));
            assert!(runtime.state.ssh.linked("environment-2"));
        }
        assert_eq!(draft(&runtime), "half a message");
    }
}

/// One thing at a time, as in upstream's dialog: none of the others drops this one.
#[test]
fn while_ssh_is_added_nothing_else_is() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until_looked(&mut runtime, "its own way", is_over(&door));
    heard_again(&stage, &mut runtime);
    let ssh = Ssh::to(&stage.there.machine);
    at_ssh(&mut runtime, &ssh);
    gives(&stage, NEW);
    let held = holds_pairing(&stage);
    opens(&mut runtime);
    assert!(runtime.find("add-route-of-account").is_some());
    chooses_ssh(&mut runtime);
    until_paired(&mut runtime, &stage);
    runtime.frame(FRAME);
    assert!(runtime.find("add-route-of-account").is_none());
    presses(&mut runtime, "http://127.0.0.1:1");
    runtime.state.pair();
    assert_eq!(runtime.state.machines.asking(), 0);
    held.add_permits(1);
    until(&mut runtime, "the list again", |runtime| {
        runtime.state.main().is_some()
    });
    assert_eq!(ways(&stage), [&*door.origin, &*over_ssh()]);
}

fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    let mut texts = elements.iter().filter_map(|one| one.text.as_deref());
    texts.any(|text| text.contains(words))
}

fn confirms(runtime: &mut Runtime<App>) {
    let start = std::time::Instant::now();
    // A press in the first moment is not taken for an answer.
    while runtime.find("replace-confirm").is_some() {
        assert!(start.elapsed() < talia_native_testing::PATIENCE);
        runtime.click("replace-confirm");
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Whoever answers can say that it is a saved machine, so it is asked. But nothing goes for it, and
/// the made-up address of the account is not shown.
#[test]
fn a_machine_known_over_the_account_alone_is_asked_whether_it_gets_a_way() {
    for by_ssh in [false, true] {
        let stage = Stage::new();
        let mut runtime = signed_in(&stage);
        until(&mut runtime, "the way over the account", is_over_account);
        let connect = ways(&stage).pop().expect("the account");
        let ssh = Ssh::to(&stage.there.machine);
        at_ssh(&mut runtime, &ssh);
        let new = Door::to(&stage.there.machine);
        new.opens();
        gives(&stage, NEW);
        takes(&stage, NEW);
        runtime.state.add_machine();
        runtime.frame(FRAME);
        let (origin, server, what) = if by_ssh {
            chooses_ssh(&mut runtime);
            (over_ssh(), "The server reached over SSH".to_owned(), "SSH")
        } else {
            presses(&mut runtime, &new.origin);
            let server = format!("The server at {}", new.origin);
            (new.origin.clone(), server, "this address")
        };
        until(&mut runtime, "the question", |runtime| {
            runtime.find("replace-confirm").is_some()
        });
        let words = format!(
            "{server} says it is the one that you reach over Talia Connect. Add {what} only if \
             you know that it is your server. Talia Connect stays."
        );
        assert!(says(&runtime, &words));
        assert!(says(&runtime, &format!("Add {what}")));
        assert!(!reads(&runtime, ".invalid") && !reads(&runtime, "Replace"));
        confirms(&mut runtime);
        until(&mut runtime, "both", |_| {
            ways(&stage) == [&*origin, &*connect]
        });
    }
}

#[test]
fn an_answer_after_the_page_was_left_names_no_made_up_address() {
    let stage = Stage::new();
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the way over the account", is_over_account);
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    let held = holds_pairing(&stage);
    runtime.state.add_machine();
    runtime.frame(FRAME);
    presses(&mut runtime, &new.origin);
    until_paired(&mut runtime, &stage);
    runtime.update(|app, tx| app.leave_pairing(tx));
    held.add_permits(1);
    let words = format!(
        "The server at {} says it is the one that you reach over Talia Connect. Nothing was \
         saved. Pair it again to choose.",
        new.origin
    );
    until(&mut runtime, "the words", |runtime| says(runtime, &words));
    assert!(!reads(&runtime, ".invalid"));
}
