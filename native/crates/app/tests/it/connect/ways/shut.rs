//! The machine's own way cannot be begun on this computer: the Keychain does not give its token, or
//! nothing can be listened on for SSH.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use serde_json::json;
use talia_native::app::{Phase, Screen};
use talia_native_client::Vault;
use talia_native_client::connection::WayOut;
use talia_native_client::ssh::{Options, Saved, Target};
use talia_native_testing::PATIENCE;

use super::*;

const DENIED: &str = "The Keychain did not give the token: Denied";

/// A Keychain that gives everything but the tokens of paired machines, when a test says so.
#[derive(Debug, Default)]
pub(super) struct Keychain {
    entries: Mutex<BTreeMap<String, String>>,
    refuses: AtomicBool,
    /// It takes no token.
    pub(super) full: AtomicBool,
    /// How often it was asked for a token that it did not give.
    refused: AtomicUsize,
}

fn of_machine(account: &str) -> bool {
    account.starts_with("environment-")
}

impl Vault for Keychain {
    fn get(&self, account: &str) -> io::Result<Option<String>> {
        if of_machine(account) && self.refuses.load(Ordering::SeqCst) {
            self.refused.fetch_add(1, Ordering::SeqCst);
            return Err(io::Error::other("Denied"));
        }
        let entries = self.entries.lock().expect("entries");
        Ok(entries.get(account).cloned())
    }

    fn set(&self, account: &str, token: &str) -> io::Result<()> {
        if of_machine(account) && self.full.load(Ordering::SeqCst) {
            return Err(io::Error::other("Full"));
        }
        let mut entries = self.entries.lock().expect("entries");
        entries.insert(account.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> io::Result<bool> {
        let mut entries = self.entries.lock().expect("entries");
        Ok(entries.remove(account).is_some())
    }
}

impl Keychain {
    /// The token of the pairing, whatever the Keychain says when it is asked for it.
    fn holds_token(&self) -> bool {
        let entries = self.entries.lock().expect("entries");
        let mut tokens = entries.iter().filter(|(account, _)| of_machine(account));
        tokens.any(|(_, token)| token == TOKEN)
    }
}

/// [`stage`] with the tokens in a Keychain.
pub(super) fn locked_stage() -> (Stage, Door, Arc<Keychain>) {
    let (mut stage, door) = stage();
    let plain = stage.store().open(MACHINE).expect("saved");
    let keychain = Arc::new(Keychain::default());
    stage.vault = Some(keychain.clone());
    let session = plain.expect("its token");
    stage.store().save(&session).expect("saved");
    assert!(keychain.holds_token());
    (stage, door, keychain)
}

/// The next start after both ways were there, and the Keychain says no from then on.
fn refused(stage: &Stage, keychain: &Keychain) -> Runtime<App> {
    drop(with_both(stage));
    keychain.refuses.store(true, Ordering::SeqCst);
    stage.app()
}

fn why(runtime: &Runtime<App>) -> Option<(String, WayOut)> {
    match &runtime.state.main()?.view.connection {
        Connection::Blocked { reason, way_out } => Some((reason.to_string(), *way_out)),
        _ => None,
    }
}

fn is_denied(runtime: &Runtime<App>) -> bool {
    why(runtime) == Some((DENIED.to_owned(), WayOut::None))
}

fn is_said(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements
        .iter()
        .any(|one| one.text.as_deref() == Some(words))
}

#[test]
fn a_machine_whose_token_is_not_given_begins_over_the_account_and_goes_over_when_it_is() {
    let (stage, door, keychain) = locked_stage();
    let mut runtime = refused(&stage, &keychain);
    until(&mut runtime, "the way over the account", is_over_account);
    assert_eq!(keychain.refused.load(Ordering::SeqCst), 1, "it asked once");
    assert_eq!(ways(&stage).len(), 2);
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");
    write_on_an_issue(&mut runtime, "Half a comment");
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    let own = format!("machine-own:{MACHINE}");
    let said = format!("This device is not used. {DENIED}");
    assert!(is_said(&runtime, &said));

    // Asked again, and refused again: nothing changes.
    door.opens();
    let again = format!("machine-own-again:{MACHINE}");
    runtime.click(&again);
    until(&mut runtime, "the answer", |_| {
        keychain.refused.load(Ordering::SeqCst) == 2
    });
    some_frames(&mut runtime);
    assert!(is_over_account(&runtime));
    assert!(runtime.find(&own).is_some());

    keychain.refuses.store(false, Ordering::SeqCst);
    // The refusal may be on its way to the window yet: until then a press asks for nothing.
    let mut broke = false;
    let start = Instant::now();
    loop {
        let way = over(&runtime);
        if way.as_ref() == Some(&door.origin) {
            break;
        }
        broke |= way.is_none();
        assert!(start.elapsed() < PATIENCE, "its own way did not come");
        if runtime.find(&again).is_some() {
            runtime.click(&again);
        }
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!broke, "it was connected all the while");
    runtime.frame(FRAME);
    assert!(runtime.find(&own).is_none());
    let main = runtime.state.main().expect("its screen");
    assert_eq!(&*main.draft.text, "half a message");
    let written = written_on_an_issue(&runtime);
    assert_eq!(written.as_deref(), Some("Half a comment"));
}

/// Signed out, it is a machine that is away: it says why, and all of its pairing is there.
#[test]
fn at_the_end_of_the_sign_in_it_stays_and_says_why_it_is_not_connected() {
    let (stage, door, keychain) = locked_stage();
    let mut runtime = refused(&stage, &keychain);
    until(&mut runtime, "the way over the account", is_over_account);
    let main = runtime.state.main_mut().expect("its screen");
    main.draft.insert("half a message");
    signs_out(&mut runtime);
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    until(&mut runtime, "why it is away", is_denied);
    some_frames(&mut runtime);
    assert!(is_denied(&runtime));
    assert!(keychain.holds_token());
    let known = &runtime.state.machines.known;
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].origin, door.origin);
    let main = runtime.state.main().expect("its screen");
    assert_eq!(&*main.draft.text, "half a message");

    // Its row offers to ask once more, which is all that it takes.
    keychain.refuses.store(false, Ordering::SeqCst);
    door.opens();
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    runtime.click(&format!("machine-reconnect:{MACHINE}"));
    until(&mut runtime, "its own way", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
    let main = runtime.state.main().expect("its screen");
    assert_eq!(&*main.draft.text, "half a message");
}

#[test]
fn taken_out_of_the_account_it_stays_and_says_why() {
    let (stage, door, keychain) = locked_stage();
    let mut runtime = refused(&stage, &keychain);
    until(&mut runtime, "the way over the account", is_over_account);
    stage.there.unlinked.store(true, Ordering::SeqCst);
    stage.there.end_sessions();
    asks_again(&mut runtime);
    // It asks once more by itself before it believes that.
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    until(&mut runtime, "why it is away", is_denied);
    assert!(runtime.state.connect_who().is_some());
    assert!(keychain.holds_token());
}

/// Two copies of the app run on the same files, and the Keychain says no to both.
#[test]
fn another_copy_that_signs_out_leaves_it_with_its_pairing() {
    let (stage, door, keychain) = locked_stage();
    let mut runtime = refused(&stage, &keychain);
    let mut other = stage.app();
    for runtime in [&mut runtime, &mut other] {
        until(runtime, "the way over the account", is_over_account);
    }
    signs_out(&mut runtime);
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*door.origin]
    });
    // The other looks for the sign-in once each time that it asks.
    until_forgotten(&stage, &mut runtime);
    asks_again(&mut other);
    until(&mut other, "the end there", |runtime| {
        runtime.state.connect_who().is_none()
    });
    for runtime in [&mut runtime, &mut other] {
        until(runtime, "why it is away", is_denied);
        some_frames(runtime);
        assert!(is_denied(runtime));
    }
    assert_eq!(ways(&stage), [&*door.origin]);
    assert!(keychain.holds_token());

    // Paired anew by the one, at another address: the other goes by that when it is asked to.
    keychain.refuses.store(false, Ordering::SeqCst);
    let moved = Door::to(&stage.there.machine);
    moved.opens();
    let session = Session {
        origin: moved.origin.clone(),
        environment_id: MACHINE.to_owned(),
        label: "Workshop".to_owned(),
        token: TOKEN.into(),
    };
    stage.store().save(&session).expect("saved");
    other.state.retry_connection();
    until(&mut other, "the new address", |runtime| {
        over(runtime).as_ref() == Some(&moved.origin)
    });
}

#[test]
fn a_sign_in_that_cannot_be_read_takes_nothing_from_it() {
    let (stage, door, keychain) = locked_stage();
    drop(with_both(&stage));
    keychain.refuses.store(true, Ordering::SeqCst);
    let file = stage.folder.path().join("app/connect.json");
    let good = std::fs::read(&file).expect("the sign-in");
    std::fs::write(&file, "{ no").expect("damaged");
    let mut runtime = stage.app();
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    some_frames(&mut runtime);
    assert!(over(&runtime).is_none());
    assert_eq!(ways(&stage).len(), 2);
    assert!(keychain.holds_token());

    // Its own way does not wait for that file.
    keychain.refuses.store(false, Ordering::SeqCst);
    door.opens();
    runtime.state.retry_connection();
    until(&mut runtime, "its own way", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
    door.shuts();
    std::fs::write(&file, good).expect("whole again");
    until(&mut runtime, "the way over the account", is_over_account);
    assert_eq!(ways(&stage).len(), 2);
}

/// The one shown last has no other way: it is not opened, as before, and the Keychain is not asked
/// for the other one either, which needs no word of its.
#[test]
fn one_refusal_is_not_followed_by_a_question_for_each_machine() {
    let (stage, _door, keychain) = locked_stage();
    drop(with_both(&stage));
    let desk = Session {
        origin: "http://127.0.0.1:1".to_owned(),
        environment_id: "environment-2".to_owned(),
        label: "Desk".to_owned(),
        token: "another made-up token".into(),
    };
    stage.store().save(&desk).expect("saved");
    keychain.refuses.store(true, Ordering::SeqCst);
    let mut runtime = stage.app();
    until(&mut runtime, "the workshop", |runtime| {
        is_connected(runtime, MACHINE)
    });
    assert_eq!(keychain.refused.load(Ordering::SeqCst), 1);
    assert!(matches!(&runtime.state.screen, Screen::Pairing(pairing)
        if matches!(&pairing.phase, Phase::Unopened { environment_id, .. }
            if environment_id == "environment-2")));
}

/// A machine with two addresses of its own and the way over the account.
#[test]
fn one_of_several_ways_without_its_token_leaves_the_others_and_offers_a_pairing_for_it_alone() {
    let (stage, door, keychain) = locked_stage();
    drop(with_both(&stage));
    let second = Door::to(&stage.there.machine);
    super::list::also_at(&stage, &second, TOKEN);
    stage.store().settle().expect("settled");
    keychain.refuses.store(true, Ordering::SeqCst);
    // A refusal is not followed by a question for the next way.
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    some_frames(&mut runtime);
    assert_eq!(keychain.refused.load(Ordering::SeqCst), 1);
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    runtime.click(&format!("machine-routes:{MACHINE}"));
    runtime.frame(FRAME);
    for one in [&door, &second] {
        assert!(
            runtime
                .find(&format!("route-again:{}", one.origin))
                .is_some()
        );
    }
    drop(runtime);

    // The token of the first is gone for good. The second is not touched by that.
    keychain.refuses.store(false, Ordering::SeqCst);
    let first = format!("{MACHINE} {}", door.origin);
    { keychain.entries.lock().expect("entries") }.remove(&first);
    second.opens();
    let mut runtime = stage.app();
    super::list::until_looked(&mut runtime, "the second own way", |runtime| {
        over(runtime).as_ref() == Some(&second.origin)
    });
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    runtime.click(&format!("machine-routes:{MACHINE}"));
    runtime.frame(FRAME);
    let pair = |one: &Door| format!("route-pair:{}", one.origin);
    assert!(runtime.find(&pair(&second)).is_none());
    runtime.click(&pair(&door));
    runtime.frame(FRAME);
    assert!(matches!(&runtime.state.screen, Screen::Pairing(pairing)
        if pairing.link.text.contains(&door.origin)));
}

/// With a Keychain the file is written beside the window. The answer to the first press does not
/// bring back the order before the second one, and a third goes on from there.
#[test]
fn quick_moves_go_on_from_the_newest_order() {
    let (stage, _door, _keychain) = locked_stage();
    let mut runtime = with_both(&stage);
    let connect = ways(&stage).pop().expect("the account");
    for _ in 0..2 {
        let second = Door::to(&stage.there.machine);
        super::list::also_at(&stage, &second, TOKEN);
    }
    // It reads the file anew.
    runtime.state.add_machine();
    runtime.update(|app, tx| app.leave_pairing(tx));
    super::list::lists(&mut runtime);
    let shown = |runtime: &Runtime<App>| {
        let keys = runtime.elements().into_iter().filter_map(|one| one.key);
        let ways = keys.filter_map(|key| key.strip_prefix("route:").map(str::to_owned));
        ways.collect::<Vec<_>>()
    };
    assert_eq!(shown(&runtime).last(), Some(&connect));
    // Nothing is written while another copy of the app holds the file.
    let held = stage.store().try_hold().expect("the lock");
    runtime.update(|app, _| app.move_way(MACHINE, &connect, false));
    runtime.update(|app, _| app.move_way(MACHINE, &connect, false));
    runtime.frame(FRAME);
    let wished = shown(&runtime);
    assert_eq!(wished.iter().position(|way| *way == connect), Some(1));
    drop(held);
    until(&mut runtime, "both kept", |runtime| {
        assert_eq!(shown(runtime), wished, "an older answer was shown");
        ways(&stage) == wished
    });
    runtime.update(|app, _| app.move_way(MACHINE, &connect, false));
    until(&mut runtime, "the third", |_| ways(&stage)[0] == connect);
}

/// The other end of SSH: a scripted `ssh`, and a folder whose record names the machine's port.
pub(super) struct Ssh {
    pub(super) folder: TempDir,
}

impl Ssh {
    pub(super) fn to(machine: &str) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let at = folder.path();
        let home = at.join("there");
        for part in [
            "here/.ssh",
            "there/.local/share/talia-app",
            "there/.talia/userdata",
            "temp",
        ] {
            std::fs::create_dir_all(at.join(part)).expect("a folder");
        }
        std::fs::write(at.join("here/.ssh/config"), "Host workshop\n").expect("the settings");
        // What it is asked for is a code to pair with.
        let talia = "#!/bin/sh\necho 'Token: a-code'\n";
        program(&home.join(".local/share/talia-app/talia"), talia);
        let port = machine.rsplit(':').next().expect("a port");
        // It runs for as long as this test does.
        let record = format!("{{\"pid\":{},\"port\":{port}}}", std::process::id());
        std::fs::write(home.join(".talia/userdata/server-runtime.json"), record).expect("written");
        let scenario = json!({ "home": home, "asks": [] });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
        program(&at.join("away"), "#!/bin/sh\nexit 255\n");
        program(
            &at.join("ssh"),
            include_str!("../../../../../client/tests/it/fake_ssh.py"),
        );
        Self { folder }
    }

    /// `ssh` as this computer has it, at home or away from it.
    pub(super) fn options(&self, home: bool) -> Options {
        let at = self.folder.path();
        Options {
            ssh: at.join(if home { "ssh" } else { "away" }),
            config: None,
            temp: at.join("temp"),
            patience: PATIENCE,
        }
    }
}

pub(super) fn program(file: &PathBuf, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::write(file, text).expect("the script");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("a program");
}

/// The machine is saved over SSH, and this computer is away from home. Gives its address too.
fn ssh_stage(folder: impl FnOnce(&mut Stage)) -> (Stage, Ssh, String) {
    let mut stage = Stage::new();
    folder(&mut stage);
    *stage.there.paired.lock().expect("the token") = Some(TOKEN.to_owned());
    let ssh = Ssh::to(&stage.there.machine);
    stage.ssh = Some((ssh.options(false), false));
    let target = Target::typed("workshop", "", "").expect("a name");
    let origin = target.saved_origin();
    let session = Session {
        origin: origin.clone(),
        environment_id: MACHINE.to_owned(),
        label: "Workshop".to_owned(),
        token: TOKEN.into(),
    };
    stage.store().save(&session).expect("saved");
    Saved::change(&stage.store(), |saved| {
        saved.machines.insert(MACHINE.to_owned(), target);
    })
    .expect("saved");
    (stage, ssh, origin)
}

/// Away from home `ssh` does not get there. The machine's door is open all the same, and leads
/// nowhere.
#[test]
fn a_machine_over_ssh_is_reached_over_the_account_while_ssh_does_not_get_there() {
    let (stage, ssh, origin) = ssh_stage(|_| ());
    drop(with_both(&stage));
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    until(&mut runtime, "why SSH is not", |runtime| {
        runtime.state.ssh.trouble(MACHINE).is_some()
    });
    runtime.state.ssh.options = ssh.options(true);
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    runtime.click(&format!("machine-connect:{MACHINE}"));
    until(&mut runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
}

/// `ssh` that says nothing holds up no other way (upstream's 9e1d58eb6): its connection is made beside
/// the client, whose door on this computer leads nowhere until then.
#[test]
fn while_ssh_hangs_a_machine_is_reached_over_the_account() {
    let (mut stage, ssh, _) = ssh_stage(|_| ());
    program(
        &ssh.folder.path().join("away"),
        "#!/bin/sh\nexec sleep 60\n",
    );
    stage.ssh = Some((ssh.options(false), false));
    drop(with_both(&stage));
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    assert!(runtime.state.ssh.connecting(MACHINE));
}

#[test]
fn without_a_door_for_ssh_it_is_reached_over_the_account_until_ssh_is_up() {
    // With a Keychain the store answers after the first frame, when there is no door already.
    let (mut stage, ssh, origin) = ssh_stage(|stage| {
        stage.vault = Some(Arc::new(Keychain::default()));
    });
    drop(with_both(&stage));
    stage.ssh = Some((ssh.options(false), true));
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    until(&mut runtime, "why SSH is not", |runtime| {
        runtime.state.ssh.trouble(MACHINE).is_some()
    });
    // SSH gets there, and there is still no port.
    runtime.state.ssh.options = ssh.options(true);
    runtime.state.ssh_connect_asked(MACHINE);
    until(&mut runtime, "why it is not used", |runtime| {
        runtime.state.ssh.trouble(MACHINE) == Some("No port is free here.")
    });
    assert!(is_over_account(&runtime));

    // The end of the sign-in takes only what is the account's.
    signs_out(&mut runtime);
    until(&mut runtime, "its own way alone", |_| {
        ways(&stage) == [&*origin]
    });
    until(&mut runtime, "the wait", |runtime| over(runtime).is_none());
    some_frames(&mut runtime);
    assert!(runtime.state.main().is_some());
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));

    runtime.state.ssh.no_door = false;
    runtime.state.ssh_connect_asked(MACHINE);
    until(&mut runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
}

/// The way over SSH is one of several: another one leaves it alone, and it goes alone.
#[test]
fn a_way_over_ssh_beside_another_address_ends_with_its_own_removal() {
    let (mut stage, ssh, origin) = ssh_stage(|_| ());
    drop(with_both(&stage));
    let door = Door::to(&stage.there.machine);
    door.opens();
    super::list::also_at(&stage, &door, TOKEN);
    stage.ssh = Some((ssh.options(true), false));
    let mut runtime = stage.app();
    super::list::until_looked(&mut runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
    some_frames(&mut runtime);
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));
    super::list::lists(&mut runtime);
    super::list::removes(&mut runtime, &origin);
    until(&mut runtime, "the address", |runtime| {
        over(runtime).as_ref() == Some(&door.origin)
    });
    assert!(!runtime.state.ssh.linked(MACHINE));
    assert!(Saved::read(&stage.store()).machines.is_empty());
    assert_eq!(ways(&stage).len(), 2);
    assert!(token(&stage));
}

/// What the machine gave over SSH for its other addresses ends with that way, and with the machine.
#[test]
fn what_was_given_over_ssh_ends_with_it() {
    for (whole, tells) in [(true, true), (true, false), (false, true)] {
        let (mut stage, ssh, origin) = ssh_stage(|_| ());
        stage.there.gives_over_ssh.store(true, Ordering::SeqCst);
        let _near = tells.then(|| super::list::also_tells(&stage));
        // It is away, so SSH is used.
        let second = Door::to(&stage.there.machine);
        if !whole {
            let way = Session {
                origin: second.origin.clone(),
                environment_id: MACHINE.to_owned(),
                label: "Workshop".to_owned(),
                token: TOKEN.into(),
            };
            stage.store().add_way(&way).expect("saved");
        }
        stage.ssh = Some((ssh.options(true), false));
        let mut runtime = stage.app();
        super::list::until_looked(&mut runtime, "SSH", |runtime| {
            over(runtime).as_ref() == Some(&origin)
        });
        runtime.state.use_unencrypted(MACHINE, true);
        let learned = stage.folder.path().join("app/learned.json");
        until(&mut runtime, "a session for the other address", |_| {
            let kept = std::fs::read_to_string(&learned).unwrap_or_default();
            !tells || kept.contains("\"given\"")
        });
        if whole {
            runtime.update(|app, tx| app.remove_machine(MACHINE, tx));
        } else {
            super::list::lists(&mut runtime);
            super::list::removes(&mut runtime, &origin);
        }
        until(&mut runtime, "the end of them", |_| {
            let ended = stage.there.ended_ones.lock().expect("the ended ones");
            *ended == [super::super::stand_in::FIRST]
        });
        // How many were asked for stays while the machine does.
        until(
            &mut runtime,
            "no session is kept",
            |_| match std::fs::read_to_string(&learned) {
                Ok(kept) => !whole && !kept.contains("\"given\""),
                Err(_) => true,
            },
        );
    }
}

/// What the machine gives when it is paired once more.
pub(super) const NEW: &str = "made-up token of the new pairing";

/// The machine is added over SSH while the token of its old pairing cannot be had. What is new
/// stays: nobody asks for the old token, and how the machine is reached is not forgotten.
fn added_over_ssh(stage: &Stage, runtime: &mut Runtime<App>) {
    let ssh = Ssh::to(&stage.there.machine);
    runtime.state.ssh.options = ssh.options(true);
    runtime.state.ssh.home = Some(ssh.folder.path().join("here"));
    let given = (200, json!({ "access_token": NEW }));
    let path = "machine/oauth/token".to_owned();
    { stage.there.instead.lock().expect("instead") }.insert(path, given);
    *stage.there.paired.lock().expect("the token") = Some(NEW.to_owned());

    runtime.state.add_machine();
    runtime.frame(FRAME);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:workshop");
    until(runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    let start = Instant::now();
    // A press in the first moment is not taken for an answer.
    while runtime.find("replace-confirm").is_some() {
        assert!(start.elapsed() < PATIENCE, "the question is not answered");
        runtime.click("replace-confirm");
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(50));
    }
    let origin = Target::typed("workshop", "", "")
        .expect("a name")
        .saved_origin();
    until(runtime, "SSH", |runtime| {
        over(runtime).as_ref() == Some(&origin)
    });
    until(runtime, "it saved", |_| ways(stage).contains(&origin));
    some_frames(runtime);
    assert_eq!(over(runtime).as_ref(), Some(&origin));
    assert!(runtime.state.ssh.linked(MACHINE));
    assert!(Saved::read(&stage.store()).machines.contains_key(MACHINE));
}

#[test]
fn added_again_over_ssh_the_keychain_is_not_asked_for_the_old_token() {
    let (stage, _door, keychain) = locked_stage();
    let mut runtime = refused(&stage, &keychain);
    until(&mut runtime, "the way over the account", is_over_account);
    added_over_ssh(&stage, &mut runtime);
    assert_eq!(keychain.refused.load(Ordering::SeqCst), 1);
    let entries = keychain.entries.lock().expect("entries");
    let mut tokens = entries.iter().filter(|(account, _)| of_machine(account));
    assert!(tokens.any(|(_, token)| token == NEW));
}

fn has_the_new_token(stage: &Stage) -> bool {
    let opened = stage.store().open(MACHINE).expect("saved");
    opened.expect("its token").token == NEW.into()
}

#[test]
fn a_token_that_is_gone_is_mended_by_a_new_pairing_alone() {
    let (stage, _door, keychain) = locked_stage();
    drop(with_both(&stage));
    { keychain.entries.lock().expect("entries") }.retain(|account, _| !of_machine(account));
    let mut runtime = stage.app();
    until(&mut runtime, "the way over the account", is_over_account);
    page(&mut runtime, Page::Environments);
    runtime.frame(FRAME);
    let why = "Its token is not in the Keychain any more. Pair it again.";
    let said = format!("This device is not used. {why}");
    assert!(is_said(&runtime, &said));
    let again = format!("machine-own-again:{MACHINE}");
    assert!(runtime.find(&again).is_none(), "asking again cannot help");
    runtime.click(&format!("machine-pair:{MACHINE}"));
    runtime.frame(FRAME);
    assert!(matches!(&runtime.state.screen, Screen::Pairing(_)));

    added_over_ssh(&stage, &mut runtime);
    assert!(has_the_new_token(&stage));
}

/// This copy of the app has no Keychain, and the file says that the token is in one, as is the
/// sign-in.
#[test]
fn added_again_over_ssh_without_a_keychain_it_is_known_how_it_is_reached() {
    let (mut stage, _door, _keychain) = locked_stage();
    drop(with_both(&stage));
    stage.vault = None;
    let mut runtime = stage.app();
    until(&mut runtime, "its screen", |runtime| {
        runtime.state.main().is_some()
    });
    added_over_ssh(&stage, &mut runtime);
    assert!(has_the_new_token(&stage));
}
