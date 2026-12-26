//! "Add route": one more way to a machine that is saved, and nothing that is there changes for it.

use serde_json::json;
use talia_native::app::{Phase, Screen};
use talia_native_client::ssh::{Saved, Target};
use talia_native_testing::token_of;
use tokio::sync::Semaphore;

use super::list::{is_over, lists, says, until_looked};
use super::shut::{NEW, Ssh, locked_stage, program};
use super::*;

pub(super) const PAIRING: &str = "machine/oauth/token";

/// Whoever pairs with the machine gets this token.
pub(super) fn gives(stage: &Stage, token: &str) {
    let given = (200, json!({ "access_token": token }));
    { stage.there.instead.lock().expect("instead") }.insert(PAIRING.to_owned(), given);
}

/// From now on this is the token that is good at the machine's own addresses. Who is inside stays.
pub(super) fn takes(stage: &Stage, token: &str) {
    *stage.there.paired.lock().expect("the token") = Some(token.to_owned());
}

/// The page that "Add route" of the machine's list opens.
pub(super) fn opens(runtime: &mut Runtime<App>) {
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

pub(super) fn presses(runtime: &mut Runtime<App>, origin: &str) {
    let Screen::Pairing(pairing) = &mut runtime.state.screen else {
        panic!("no pairing screen");
    };
    pairing.link = TextEdit::new(format!("{origin}/pair#token=a-code"));
    runtime.frame(FRAME);
    runtime.click("connect");
}

pub(super) fn refusal(runtime: &Runtime<App>) -> Option<String> {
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

pub(super) fn draft(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("its screen");
    main.draft.text.to_string()
}

/// A machine that is paired at an open door, connected there, with words in its field.
pub(super) fn at_its_door(stage: &Stage, door: &Door) -> Runtime<App> {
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

/// Nobody is signed in: the key is this device's own.
#[test]
fn a_new_address_is_good_with_this_devices_key_alone_and_the_first_stays_as_it_is() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let new = Door::to(&stage.there.machine);
    new.opens();
    { stage.there.printed.lock().expect("the codes") }.insert("a-code".to_owned(), true);
    opens(&mut runtime);
    presses(&mut runtime, &new.origin);
    until_looked(&mut runtime, "the new address", is_over(&new));
    let sent = sent_to(&stage, &new.origin);
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|sent| sent.starts_with("DPoP ")));
    assert_eq!(sent_to(&stage, &door.origin), [format!("Bearer {TOKEN}")]);

    let opened = stage.store().open_ways(MACHINE, &[], None);
    let opened = opened.expect("it is saved").into_iter();
    let saved: Vec<_> = opened.map(|one| one.expect("its token")).collect();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].origin, new.origin);
    assert!(token_of(&saved[0]).starts_with("DPoP "));
    assert_eq!(token_of(&saved[1]), TOKEN);

    // It is opened so after a restart, too.
    drop(runtime);
    door.shuts();
    let mut runtime = stage.app();
    until_looked(&mut runtime, "the new address", is_over(&new));
    let sent = sent_to(&stage, &new.origin);
    assert!(sent.iter().all(|sent| sent.starts_with("DPoP ")));
}

/// A code that a starting server printed, where the plain sign-in could not be had.
#[test]
fn who_is_let_in_for_an_hour_only_is_told_so() {
    let stage = Stage::new();
    let mut runtime = stage.app();
    let door = Door::to(&stage.there.machine);
    door.opens();
    { stage.there.printed.lock().expect("the codes") }.insert("a-code".to_owned(), false);
    let there = &stage.there.gives_nothing_plain;
    there.store(true, Ordering::SeqCst);
    presses(&mut runtime, &door.origin);
    let title = "Pair A machine again in an hour";
    let told = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        let mut said = main.notices_said().into_iter();
        said.find(|(_, said, _)| said == title)
    };
    until(&mut runtime, "the words", |runtime| told(runtime).is_some());
    let (_, _, words) = told(&runtime).expect("it is said");
    let expected = "It gave this device a sign-in for one hour only. After that, pair it again \
                    with a new code.";
    assert_eq!(words.as_deref(), Some(expected));
    until(&mut runtime, "the connection", |runtime| {
        over(runtime).is_some()
    });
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
    // What another screen of it would not have.
    write_on_an_issue(&mut runtime, "Half a comment");
    lists(&mut runtime);
    runtime.click(&format!("add-route:{MACHINE}"));
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    takes(&stage, NEW);
    presses(&mut runtime, &new.origin);
    until(&mut runtime, "the list again", |runtime| {
        runtime.state.main().is_some()
    });
    let broke = Cell::new(false);
    until_looked(&mut runtime, "its own address", |runtime| {
        broke.set(broke.get() || over(runtime).is_none());
        is_over(&new)(runtime)
    });
    assert!(!broke.get(), "it was connected all the while");
    assert_eq!(ways(&stage), [&*new.origin, &*connect]);
    assert_eq!(draft(&runtime), "half a message");
    let comment = written_on_an_issue(&runtime);
    assert_eq!(comment.as_deref(), Some("Half a comment"));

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

pub(super) fn over_ssh() -> String {
    let target = Target::typed("workshop", "", "").expect("a name");
    target.saved_origin()
}

pub(super) fn at_ssh(runtime: &mut Runtime<App>, ssh: &Ssh) {
    runtime.state.ssh.options = ssh.options(true);
    runtime.state.ssh.home = Some(ssh.folder.path().join("here"));
}

pub(super) fn chooses_ssh(runtime: &mut Runtime<App>) {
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

/// Another copy of the app removed the machine: the code stays good for "Add environment".
#[test]
fn a_machine_that_is_not_saved_any_more_is_said_before_the_code_is_used() {
    let (stage, door) = stage();
    let mut runtime = at_its_door(&stage, &door);
    let new = Door::to(&stage.there.machine);
    new.opens();
    gives(&stage, NEW);
    opens(&mut runtime);
    stage.store().remove(MACHINE).expect("the file");
    presses(&mut runtime, &new.origin);
    let words = "This machine is not saved any more. Add it as its own environment instead.";
    assert_eq!(refusal(&runtime).as_deref(), Some(words));
    some_frames(&mut runtime);
    assert_eq!(stage.there.count(PAIRING), 0, "the code was used");
    assert_eq!(saved(&stage), []);
}

/// The same for "Add Talia Connect", which would add it as a machine of its own.
#[test]
fn a_machine_that_is_not_saved_any_more_gets_no_way_over_the_account() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until_looked(&mut runtime, "its own way", is_over(&door));
    heard_again(&stage, &mut runtime);
    opens(&mut runtime);
    stage.store().remove(MACHINE).expect("the file");
    // As a person's press on "Remove" notes it. Else the account brings the machine back.
    let noted = stage.store().note_removed(MACHINE, None);
    noted.expect("the file");
    runtime.click("add-route-of-account");
    let words = "This machine is not saved any more. Add it as its own environment instead.";
    assert_eq!(refusal(&runtime).as_deref(), Some(words));
}

/// The page stays with the reason, as upstream's dialog does, and the next press works.
#[test]
fn a_way_over_the_account_that_cannot_be_saved_is_said_on_the_page() {
    let (stage, door) = stage();
    door.opens();
    let mut runtime = signed_in(&stage);
    until_looked(&mut runtime, "its own way", is_over(&door));
    heard_again(&stage, &mut runtime);
    opens(&mut runtime);
    // It stands where the new file is written.
    let stands = stage.folder.path().join("app/sessions.json.new");
    std::fs::create_dir(&stands).expect("a folder");
    runtime.click("add-route-of-account");
    until(&mut runtime, "the refusal", |runtime| {
        refusal(runtime).is_some()
    });
    std::fs::remove_dir(&stands).expect("the folder");
    let words = refusal(&runtime).expect("why");
    assert!(
        words.starts_with("The route could not be saved: "),
        "{words}"
    );
    assert_eq!(ways(&stage), [&*door.origin]);
    runtime.frame(FRAME);
    runtime.click("add-route-of-account");
    until(&mut runtime, "the list again", |runtime| {
        runtime.state.main().is_some()
    });
    assert_eq!(ways(&stage).len(), 2);
}
