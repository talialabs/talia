//! "Add route": one more way to a machine that is saved, and nothing that is there changes for it.

use serde_json::json;
use talia_native::app::{Phase, Screen};
use talia_native_client::ssh::{Saved, Target};
use tokio::sync::Semaphore;

use super::list::{is_over, lists, says, until_looked};
use super::shut::{NEW, Ssh, locked_stage, program};
use super::*;

const PAIRING: &str = "machine/oauth/token";

/// Whoever pairs with the machine gets this token.
fn gives(stage: &Stage, token: &str) {
    let given = (200, json!({ "access_token": token }));
    { stage.there.instead.lock().expect("instead") }.insert(PAIRING.to_owned(), given);
}

/// From now on this is the token that is good at the machine's own addresses. Who is inside stays.
fn takes(stage: &Stage, token: &str) {
    *stage.there.paired.lock().expect("the token") = Some(token.to_owned());
}

/// The page that "Add route" of the machine's list opens.
fn opens(runtime: &mut Runtime<App>) {
    if !runtime
        .state
        .main()
        .is_some_and(|main| main.settings_page() == Some(Page::Environments))
    {
        lists(runtime);
    }
    runtime.click(&format!("add-route:{MACHINE}"));
    runtime.frame(FRAME);
    assert!(says(runtime, "Add a route to Workshop"));
}

fn presses(runtime: &mut Runtime<App>, origin: &str) {
    let Screen::Pairing(pairing) = &mut runtime.state.screen else {
        panic!("no pairing screen");
    };
    pairing.link = TextEdit::new(format!("{origin}/pair#token=a-code"));
    runtime.frame(FRAME);
    runtime.click("connect");
}

fn refusal(runtime: &Runtime<App>) -> Option<String> {
    match &runtime.state.screen {
        Screen::Pairing(pairing) => match &pairing.phase {
            Phase::Refused(words) => Some(words.clone()),
            _ => None,
        },
        Screen::Main(_) => None,
    }
}

/// The ways that are saved, each with its token.
fn tokens(stage: &Stage) -> Vec<(String, bool, bool)> {
    let opened = stage.store().open_ways(MACHINE, &[], None);
    let opened = opened.expect("it is saved").into_iter();
    let own = opened.map(|one| one.expect("its token"));
    own.map(|one| {
        (
            one.origin.clone(),
            one.token == TOKEN.into(),
            one.token == NEW.into(),
        )
    })
    .collect()
}

/// What was sent to the machine at an address of its own.
fn sent_to(stage: &Stage, origin: &str) -> Vec<String> {
    let host = origin.strip_prefix("http://").expect("plain");
    let signed = stage.there.signed.lock().expect("signed");
    let there = signed.iter().filter(|(to, _)| to == host);
    let mut sent: Vec<_> = there.map(|(_, sent)| sent.clone()).collect();
    sent.dedup();
    sent
}

fn draft(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("its screen");
    main.draft.text.to_string()
}

/// A machine that is paired at an open door, connected there, with words in its field.
fn at_its_door(stage: &Stage, door: &Door) -> Runtime<App> {
    door.opens();
    let mut runtime = stage.app();
    until_looked(&mut runtime, "its own way", is_over(door));
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");
    runtime
}

#[test]
fn an_address_comes_beside_the_others_and_each_token_goes_to_its_own_address() {
    let (stage, door) = stage();
    drop(with_both(&stage));
    let connect = ways(&stage).pop().expect("the account");
    let mut runtime = at_its_door(&stage, &door);
    let new = Door::to(&stage.there.machine);
    new.opens();
    opens(&mut runtime);
    assert!(
        runtime.find("add-route-of-account").is_none(),
        "it has that"
    );
    gives(&stage, NEW);
    takes(&stage, NEW);
    presses(&mut runtime, &new.origin);
    until(&mut runtime, "the list again", |runtime| {
        runtime.state.main().is_some()
    });
    assert!(says(&runtime, "Route added"));
    assert!(says(&runtime, "Workshop now has another way to connect."));
    assert!(says(&runtime, "3 routes"));
    // What was just paired is what connects, and the connection there was holds until then.
    let broke = Cell::new(false);
    until_looked(&mut runtime, "the new address", |runtime| {
        broke.set(broke.get() || over(runtime).is_none());
        is_over(&new)(runtime)
    });
    assert!(!broke.get(), "it was connected all the while");
    assert_eq!(ways(&stage), [&*new.origin, &*door.origin, &*connect]);
    let kept = [
        (new.origin.clone(), false, true),
        (door.origin.clone(), true, false),
    ];
    assert_eq!(tokens(&stage), kept);
    assert_eq!(draft(&runtime), "half a message");

    // The first address is asked with its own token once the new one is away.
    takes(&stage, TOKEN);
    new.shuts();
    until_looked(&mut runtime, "the first address", is_over(&door));
    assert_eq!(sent_to(&stage, &door.origin), [format!("Bearer {TOKEN}")]);
    assert_eq!(sent_to(&stage, &new.origin), [format!("Bearer {NEW}")]);
    assert_eq!(draft(&runtime), "half a message");
}

#[test]
fn another_machine_at_the_address_gets_no_code_and_changes_nothing() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    *stage.there.claims.lock().expect("the claim") = Some("environment-2".to_owned());
    opens(&mut runtime);
    presses(&mut runtime, &new.origin);
    until(&mut runtime, "the refusal", |runtime| {
        refusal(runtime).is_some()
    });
    let words = "That address reaches A machine, a different machine. Add it as its own \
                 environment instead.";
    assert_eq!(refusal(&runtime).as_deref(), Some(words));
    assert_eq!(stage.there.count(PAIRING), 0, "the code was used");
    assert_eq!(sent_to(&stage, &new.origin), Vec::<String>::new());
    assert_eq!(tokens(&stage), [(door.origin.clone(), true, false)]);
    assert_eq!(saved(&stage).len(), 1);
    runtime.update(|app, tx| app.leave_pairing(tx));
    assert!(is_over(&door)(&runtime));
    assert_eq!(draft(&runtime), "half a message");
}

#[test]
fn an_address_that_it_has_is_refused_before_the_code_is_used() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    gives(&stage, NEW);
    opens(&mut runtime);
    let environment = "machine/.well-known/t3/environment";
    let asked = stage.there.count(environment);
    presses(&mut runtime, &door.origin);
    let words = "This machine already has a route at that address.";
    assert_eq!(refusal(&runtime).as_deref(), Some(words));
    some_frames(&mut runtime);
    assert_eq!(stage.there.count(PAIRING), 0, "the code was used");
    assert_eq!(stage.there.count(environment), asked);
    assert_eq!(tokens(&stage), [(door.origin.clone(), true, false)]);
}

/// The code is used up, so the way is kept although nobody waits for it, unless the machine went.
#[test]
fn an_answer_that_comes_after_the_page_was_left_is_kept_unless_the_machine_was_removed() {
    for removed in [false, true] {
        let (stage, door) = stage();
        let mut runtime = at_its_door(&stage, &door);
        let new = Door::to(&stage.there.machine);
        new.opens();
        gives(&stage, NEW);
        let held = Arc::new(Semaphore::new(0));
        { stage.there.held.lock().expect("what waits") }
            .insert(PAIRING.to_owned(), Arc::clone(&held));
        opens(&mut runtime);
        presses(&mut runtime, &new.origin);
        until(&mut runtime, "the question", |_| {
            stage.there.count(PAIRING) == 1
        });
        runtime.update(|app, tx| app.leave_pairing(tx));
        if removed {
            runtime.update(|app, tx| app.remove_machine(MACHINE, tx));
        } else {
            // Its page is open again, for another address: the answer is not of that one.
            opens(&mut runtime);
        }
        held.add_permits(1);
        until(&mut runtime, "the answer", |runtime| {
            runtime.state.machines.asking() == 0
        });
        some_frames(&mut runtime);
        if removed {
            assert_eq!(saved(&stage), []);
            continue;
        }
        assert!(matches!(&runtime.state.screen, Screen::Pairing(pairing)
            if pairing.phase == Phase::Editing));
        runtime.update(|app, tx| app.leave_pairing(tx));
        assert_eq!(ways(&stage), [&*new.origin, &*door.origin]);
        assert_eq!(draft(&runtime), "half a message");
    }
}

/// A machine that came with the account becomes one of this device's own: it stays when the person
/// signs out.
#[test]
fn a_machine_of_the_account_gets_an_address_of_its_own_and_keeps_its_screen() {
    let stage = Stage::new();
    let mut runtime = signed_in(&stage);
    until(&mut runtime, "the way over the account", is_over_account);
    let connect = ways(&stage).pop().expect("the account");
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");
    lists(&mut runtime);
    runtime.click(&format!("add-route:{MACHINE}"));
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    takes(&stage, NEW);
    presses(&mut runtime, &new.origin);
    until_looked(&mut runtime, "its own address", is_over(&new));
    assert_eq!(ways(&stage), [&*new.origin, &*connect]);
    assert_eq!(draft(&runtime), "half a message");

    signs_out(&mut runtime);
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*new.origin]
    });
    some_frames(&mut runtime);
    assert!(is_over(&new)(&runtime));
    assert_eq!(draft(&runtime), "half a message");
}

#[test]
fn a_machine_that_is_in_the_account_is_offered_the_way_over_it() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until_looked(&mut runtime, "its own way", is_over(&door));
    heard_again(&stage, &mut runtime);
    opens(&mut runtime);
    assert!(says(
        &runtime,
        "This machine is on your Talia Connect account. Use it as a fallback route."
    ));
    runtime.click("add-route-of-account");
    until(&mut runtime, "both", |_| ways(&stage).len() == 2);
    runtime.frame(FRAME);
    assert!(says(&runtime, "Talia Connect route added"));
    let main = runtime.state.main().expect("its screen");
    assert_eq!(main.settings_page(), Some(Page::Environments));
    assert!(is_over(&door)(&runtime));
}

/// The Keychain does not take the new token: that is said on the page, and it is kept nowhere.
#[test]
fn a_way_whose_token_cannot_be_kept_is_not_added() {
    let (stage, door, keychain) = locked_stage();
    let mut runtime = at_its_door(&stage, &door);
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    keychain.full.store(true, Ordering::SeqCst);
    opens(&mut runtime);
    presses(&mut runtime, &new.origin);
    until(&mut runtime, "the refusal", |runtime| {
        refusal(runtime).is_some()
    });
    let words = refusal(&runtime).expect("why");
    assert!(
        words.starts_with("The route could not be saved: "),
        "{words}"
    );
    assert!(!words.contains(NEW));
    assert_eq!(tokens(&stage), [(door.origin.clone(), true, false)]);

    keychain.full.store(false, Ordering::SeqCst);
    takes(&stage, NEW);
    presses(&mut runtime, &new.origin);
    until_looked(&mut runtime, "the new address", is_over(&new));
    assert_eq!(ways(&stage), [&*new.origin, &*door.origin]);
}

fn over_ssh() -> String {
    let target = Target::typed("workshop", "", "").expect("a name");
    target.saved_origin()
}

fn at_ssh(runtime: &mut Runtime<App>, ssh: &Ssh) {
    runtime.state.ssh.options = ssh.options(true);
    runtime.state.ssh.home = Some(ssh.folder.path().join("here"));
}

fn chooses_ssh(runtime: &mut Runtime<App>) {
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:workshop");
}

#[test]
fn a_way_over_ssh_comes_behind_an_address_and_there_is_one_of_those() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let ssh = Ssh::to(&stage.there.machine);
    at_ssh(&mut runtime, &ssh);
    gives(&stage, NEW);
    opens(&mut runtime);
    chooses_ssh(&mut runtime);
    until(&mut runtime, "the list again", |runtime| {
        runtime.state.main().is_some()
    });
    runtime.frame(FRAME);
    assert!(says(
        &runtime,
        "Workshop can now be reached over SSH workshop."
    ));
    let origin = over_ssh();
    assert_eq!(ways(&stage), [&*door.origin, &*origin]);
    let kept = [
        (door.origin.clone(), true, false),
        (origin.clone(), false, true),
    ];
    assert_eq!(tokens(&stage), kept);
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));
    assert!(is_over(&door)(&runtime));

    takes(&stage, NEW);
    door.shuts();
    until_looked(&mut runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
    assert_eq!(draft(&runtime), "half a message");
    assert_eq!(sent_to(&stage, &door.origin), [format!("Bearer {TOKEN}")]);

    opens(&mut runtime);
    assert!(runtime.find("ssh-open").is_none());
    let words = "This machine already has a route over SSH. Remove that one first to add another.";
    assert!(says(&runtime, words));
}

#[test]
fn another_machine_behind_ssh_is_asked_for_no_code() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let ssh = Ssh::to(&stage.there.machine);
    let asked = ssh.folder.path().join("asked");
    let talia = ssh.folder.path().join("there/.local/share/talia-app/talia");
    let script = format!(
        "#!/bin/sh\ntouch '{}'\necho 'Token: a-code'\n",
        asked.display()
    );
    program(&talia, &script);
    at_ssh(&mut runtime, &ssh);
    gives(&stage, NEW);
    *stage.there.claims.lock().expect("the claim") = Some("environment-2".to_owned());
    opens(&mut runtime);
    chooses_ssh(&mut runtime);
    let problem = |runtime: &Runtime<App>| {
        let form = runtime.state.ssh.form.as_ref()?;
        form.problem.clone()
    };
    until(&mut runtime, "the refusal", |runtime| {
        problem(runtime).is_some()
    });
    let words = problem(&runtime).expect("why");
    assert!(
        words.starts_with("That host reaches A machine, a different machine."),
        "{words}"
    );
    assert!(!asked.exists(), "it was asked for a code");
    assert_eq!(stage.there.count(PAIRING), 0);
    assert_eq!(ways(&stage), [&*door.origin]);
    assert!(Saved::read(&stage.store()).machines.is_empty());
    assert!(!runtime.state.ssh.linked(MACHINE));
}

thread_local! {
    /// How far this test's clock has been moved on.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn clock() -> i64 {
    now() + LATER.get()
}

/// SSH may ask for a password, so it is left alone for as long as the way before it is good.
#[test]
fn ssh_behind_another_way_is_not_begun_before_it_is_needed() {
    let (stage, door) = stage();
    let ssh = Ssh::to(&stage.there.machine);
    let origin = over_ssh();
    stage
        .store()
        .add_way(&Session {
            origin: origin.clone(),
            environment_id: MACHINE.to_owned(),
            label: "Workshop".to_owned(),
            token: TOKEN.into(),
        })
        .expect("saved");
    Saved::change(&stage.store(), |saved| {
        let target = Target::typed("workshop", "", "").expect("a name");
        saved.machines.insert(MACHINE.to_owned(), target);
    })
    .expect("saved");
    door.opens();
    let host = host_with(stage.store(), clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    at_ssh(&mut runtime, &ssh);
    until_looked(&mut runtime, "its own way", is_over(&door));
    let begun = |runtime: &Runtime<App>| {
        let ssh = &runtime.state.ssh;
        ssh.connecting(MACHINE) || ssh.linked(MACHINE) || ssh.trouble(MACHINE).is_some()
    };
    LATER.set(60_000);
    some_frames(&mut runtime);
    assert!(is_over(&door)(&runtime) && !begun(&runtime));

    door.shuts();
    until(&mut runtime, "the wait", |runtime| over(runtime).is_none());
    some_frames(&mut runtime);
    assert!(!begun(&runtime), "it may come right back");
    LATER.set(64_000);
    until_looked(&mut runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
}
