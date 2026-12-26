use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::json;

use super::super::{Store, Vault};
use super::*;
use crate::pull_sharing::{Permission, permission_of};

const CONNECT: &str = "https://0123456789abcdef.connect.invalid";

fn entry(value: Value) -> Entry {
    Entry::read(value).expect("an entry")
}

fn session(origin: &str, token: &str) -> Session {
    Session {
        origin: origin.to_owned(),
        environment_id: "studio".to_owned(),
        label: "Studio".to_owned(),
        token: token.into(),
    }
}

fn two_ways() -> Value {
    json!({
        "origin": "http://studio.tail1234.ts.net:3773", "environmentId": "studio",
        "label": "Studio", "token": "made-up token",
        "routes": [
            { "origin": "http://studio.tail1234.ts.net:3773" },
            { "origin": CONNECT },
        ],
    })
}

#[test]
fn an_entry_of_an_older_app_is_one_way_and_is_written_as_it_was() {
    let old = json!({
        "origin": "http://desk:3773", "environmentId": "studio", "label": "Studio",
        "token": "made-up token",
    });
    let read = entry(old.clone());
    assert_eq!(read.origins(), ["http://desk:3773"]);
    assert_eq!(serde_json::to_value(&read).expect("written"), old);
}

/// What versions from before there were several ways read of an entry.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Older {
    origin: String,
    environment_id: String,
    label: String,
    token: String,
}

#[test]
fn an_older_app_sees_the_machines_own_way_in_a_new_file() {
    let read = entry(two_ways());
    assert_eq!(
        read.origins(),
        ["http://studio.tail1234.ts.net:3773", CONNECT]
    );
    let written = serde_json::to_value(&read).expect("written");
    assert_eq!(written, two_ways());
    let older: Older = serde_json::from_value(written).expect("an older app reads it");
    assert_eq!(older.origin, "http://studio.tail1234.ts.net:3773");
    assert_eq!(older.environment_id, "studio");
    assert_eq!(older.label, "Studio");
    assert_eq!(older.token, "made-up token");
}

#[test]
fn what_cannot_be_understood_of_the_ways_loses_no_machine() {
    let mut odd = two_ways();
    odd["routes"] = json!([
        { "origin": 7 }, { "origin": CONNECT }, null, { "origin": CONNECT },
    ]);
    let odd = entry(odd);
    assert_eq!(
        odd.origins(),
        ["http://studio.tail1234.ts.net:3773", CONNECT]
    );
    let mut odd = two_ways();
    odd["routes"] = json!("none");
    assert_eq!(entry(odd).origins().len(), 1);
    // Never is a machine with a way of its own taken for one of the account alone.
    let mut odd = two_ways();
    odd["origin"] = json!(CONNECT);
    odd["token"] = json!("talia-connect");
    odd["routes"] = json!([{ "origin": CONNECT }, { "origin": "http://desk:3773", "token": "t" }]);
    let odd = entry(odd);
    assert_eq!(odd.session, session("http://desk:3773", "t"));
    assert_eq!(odd.origins(), [CONNECT, "http://desk:3773"]);
}

#[test]
fn a_way_that_is_paired_takes_the_place_of_the_one_before() {
    let mut entry = entry(two_ways());
    entry.take(session("http://192.168.1.10:3773", "another"), None);
    assert_eq!(
        entry.session,
        session("http://192.168.1.10:3773", "another")
    );
    assert_eq!(entry.origins(), ["http://192.168.1.10:3773", CONNECT]);
    assert_eq!(entry.over_account(), Some(CONNECT));
    assert!(entry.leave_account());
    assert_eq!(entry.origins(), ["http://192.168.1.10:3773"]);
    assert_eq!(entry.over_account(), None);

    let mut only = Entry::from(session(CONNECT, "talia-connect"));
    assert!(!only.leave_account());
    only.take(session("http://desk:3773", "made-up"), None);
    assert_eq!(only.session, session("http://desk:3773", "made-up"));
    assert_eq!(only.origins(), ["http://desk:3773", CONNECT]);
}

const LAN: &str = "http://192.168.1.10:3773";
const TAILNET: &str = "http://studio.tail1234.ts.net:3773";

/// Two ways of the machine's own and the one over the account.
fn three_ways() -> Value {
    let mut three = two_ways();
    three["origin"] = json!(LAN);
    three["token"] = json!("of the lan");
    three["routes"] = json!([
        { "origin": LAN }, { "origin": TAILNET, "token": "of the tailnet" }, { "origin": CONNECT },
    ]);
    three
}

fn order(of: [&str; 3]) -> Vec<String> {
    of.map(str::to_owned).to_vec()
}

#[test]
fn an_older_app_sees_the_first_own_way_in_every_order_with_its_token() {
    let mut entry = entry(three_ways());
    for (wanted, first, token) in [
        ([TAILNET, LAN, CONNECT], TAILNET, "of the tailnet"),
        ([CONNECT, LAN, TAILNET], LAN, "of the lan"),
        ([CONNECT, TAILNET, LAN], TAILNET, "of the tailnet"),
        ([LAN, TAILNET, CONNECT], LAN, "of the lan"),
    ] {
        assert!(entry.order(&order(wanted)));
        assert_eq!(entry.origins(), wanted);
        let written = serde_json::to_value(&entry).expect("written");
        let older: Older = serde_json::from_value(written.clone()).expect("an older app reads it");
        assert_eq!((&*older.origin, &*older.token), (first, token));
        // Nothing is lost on the way through the file.
        entry = Entry::read(written).expect("an entry");
        let own: Vec<_> = { entry.own().into_iter() }
            .map(|one| (one.origin, one.token.0))
            .collect();
        assert_eq!(own.len(), 2);
        assert!(own.contains(&(LAN.to_owned(), "of the lan".to_owned())));
        assert!(own.contains(&(TAILNET.to_owned(), "of the tailnet".to_owned())));
    }
    assert_eq!(serde_json::to_value(&entry).expect("written"), three_ways());
    // One that does not name each way once is of another list.
    assert!(!entry.order(&order([LAN, LAN, CONNECT])));
    assert!(!entry.order(&order([LAN, TAILNET, "http://desk:3773"])));
    assert!(!entry.order(&[LAN.to_owned()]));
    assert_eq!(entry.origins(), [LAN, TAILNET, CONNECT]);
}

#[test]
fn a_way_goes_alone_and_the_last_one_stays() {
    let mut entry = entry(three_ways());
    assert!(!entry.remove("http://desk:3773"));
    assert!(entry.remove(LAN));
    assert_eq!(entry.session, session(TAILNET, "of the tailnet"));
    assert_eq!(entry.origins(), [TAILNET, CONNECT]);
    assert!(entry.remove(TAILNET));
    assert_eq!(entry.session.origin, CONNECT);
    assert_eq!(entry.session.token, no_token());
    assert_eq!(entry.own(), []);
    assert!(!entry.remove(CONNECT), "it is the only one");
    assert_eq!(entry.origins(), [CONNECT]);
}

#[test]
fn one_over_ssh_takes_the_place_of_one_over_ssh() {
    const ONE: &str = "http://one.ssh.invalid";
    const OTHER: &str = "http://other.ssh.invalid";
    let mut entry = entry(three_ways());
    assert_eq!(gives_way(&entry.origins(), ONE, None), Some(LAN));
    assert_eq!(gives_way(&entry.origins(), TAILNET, None), Some(TAILNET));
    entry.take(session(ONE, "over ssh"), None);
    assert_eq!(entry.origins(), [TAILNET, ONE, CONNECT]);
    assert_eq!(gives_way(&entry.origins(), OTHER, None), Some(ONE));
    entry.take(session(OTHER, "over another"), None);
    assert_eq!(entry.origins(), [TAILNET, OTHER, CONNECT]);
    // Paired once more at its own address, a way alone gets the new token.
    entry.take(session(OTHER, "once more"), None);
    assert_eq!(entry.origins(), [TAILNET, OTHER, CONNECT]);
    let own = entry.own();
    assert_eq!(own[0], session(TAILNET, "of the tailnet"));
    assert_eq!(own[1], session(OTHER, "once more"));
}

/// "Pair again" at one of several ways, with a link that has another address.
#[test]
fn the_way_that_was_meant_gives_its_place_and_no_other() {
    let new = "https://studio.example.com";
    let mut one = entry(three_ways());
    one.take(session(new, "a new one"), Some(TAILNET));
    assert_eq!(one.origins(), [LAN, new, CONNECT]);
    assert_eq!(one.session, session(LAN, "of the lan"));
    // It went meanwhile: then nothing else goes for it.
    let mut one = entry(three_ways());
    one.take(session(new, "a new one"), Some("http://desk:3773"));
    assert_eq!(one.origins(), [LAN, TAILNET, new, CONNECT]);
    // At the address of another one, that one is paired anew.
    let mut one = entry(three_ways());
    one.take(session(LAN, "once more"), Some(TAILNET));
    assert_eq!(one.origins(), [LAN, TAILNET, CONNECT]);
    assert_eq!(one.session, session(LAN, "once more"));
}

#[derive(Debug, Default)]
struct Ring(Mutex<BTreeMap<String, String>>, Mutex<(bool, u32)>);

impl Vault for Ring {
    fn get(&self, account: &str) -> io::Result<Option<String>> {
        let mut asked = self.1.lock().expect("how it answers");
        asked.1 += 1;
        if asked.0 {
            return Err(io::Error::other("refused"));
        }
        Ok(self.0.lock().expect("the entries").get(account).cloned())
    }

    fn set(&self, account: &str, token: &str) -> io::Result<()> {
        assert!(!account.contains("connect.invalid"), "{account}");
        let mut entries = self.0.lock().expect("the entries");
        entries.insert(account.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> io::Result<bool> {
        self.0.lock().expect("the entries").remove(account);
        Ok(true)
    }
}

/// The next version can save a second way of the machine's own, and this one leaves it whole.
#[test]
fn every_way_of_its_own_has_its_token_in_the_keychain() {
    let folder = tempfile::tempdir().expect("a folder");
    let ring = Arc::new(Ring::default());
    let names = || {
        let entries = ring.0.lock().expect("the entries");
        entries
            .iter()
            .map(|(name, token)| format!("{name} {token}"))
            .collect::<Vec<_>>()
    };
    let store = Store::new(folder.path().join("app")).kept_in(ring.clone());
    store.make_folder().expect("a folder");
    let mut three = two_ways();
    let routes = three["routes"].as_array_mut().expect("the ways");
    routes.insert(
        1,
        json!({ "origin": "https://desk.example.com", "token": "second" }),
    );
    let file = json!({ "current": "studio", "sessions": [three] });
    std::fs::write(store.file(), file.to_string()).expect("written");

    assert!(!store.settle().expect("settled"));
    let both = [
        "studio http://studio.tail1234.ts.net:3773 made-up token",
        "studio https://desk.example.com second",
    ];
    assert_eq!(names(), both);
    let text = std::fs::read_to_string(store.file()).expect("the file");
    assert!(
        !text.contains("made-up") && !text.contains("second"),
        "{text}"
    );
    store.settle().expect("settled");
    store.rename("studio", "Renamed").expect("renamed");
    assert_eq!(names(), both, "none is left over");
    let (_, ways) = store.machines_by_way();
    assert_eq!(ways["studio"].len(), 3);
    assert_eq!(store.load().expect("open").token, "made-up token".into());

    // A program that cannot ask the Keychain does not leave the tokens there without a machine.
    let unsigned = Store::new(folder.path().join("app"));
    assert!(unsigned.remove("studio").is_err());
    assert_eq!(unsigned.machines().len(), 1);
    store.remove("studio").expect("removed");
    assert_eq!(names(), Vec::<String>::new());
}

#[test]
fn a_way_goes_with_its_own_token_and_a_refusal_is_not_followed_by_another_question() {
    let folder = tempfile::tempdir().expect("a folder");
    let ring = Arc::new(Ring::default());
    let store = Store::new(folder.path().join("app")).kept_in(ring.clone());
    store.make_folder().expect("a folder");
    let file = json!({ "current": "studio", "sessions": [three_ways()] });
    std::fs::write(store.file(), file.to_string()).expect("written");
    store.settle().expect("settled");

    let opened = |known: &[String], refused| {
        let opened = store
            .open_ways("studio", known, refused)
            .expect("it is saved");
        let one = |opened: Result<Session, crate::store::Unopened>| match opened {
            Ok(session) => (session.origin, Ok(session.token.0)),
            Err(unopened) => (unopened.origin, Err(unopened.why)),
        };
        opened.into_iter().map(one).collect::<Vec<_>>()
    };
    let good = |origin: &str, token: &str| (origin.to_owned(), Ok(token.to_owned()));
    let all = [good(LAN, "of the lan"), good(TAILNET, "of the tailnet")];
    assert_eq!(opened(&[], None), all);
    assert_eq!(opened(&[LAN.to_owned()], None), all[1..]);
    assert_eq!(store.open_ways("another", &[], None), None);

    *ring.1.lock().expect("how it answers") = (true, 0);
    let refused = crate::store::Locked::Refused("refused".to_owned());
    let none = [LAN, TAILNET].map(|one| (one.to_owned(), Err(refused.clone())));
    assert_eq!(opened(&[], None), none);
    assert_eq!(ring.1.lock().expect("how it answers").1, 1);
    assert_eq!(opened(&[], Some(refused)), none);
    assert_eq!(ring.1.lock().expect("how it answers").1, 1);
    ring.1.lock().expect("how it answers").0 = false;

    let unsigned = Store::new(folder.path().join("app"));
    assert!(unsigned.remove_way("studio", LAN).is_err());
    assert!(
        unsigned
            .order_ways("studio", &order([TAILNET, CONNECT, LAN]))
            .expect("the file")
    );
    assert_eq!(
        store.open_ways("studio", &[], None).expect("saved").len(),
        2
    );
    assert_eq!(
        store.load().expect("open"),
        session(TAILNET, "of the tailnet")
    );

    assert!(store.remove_way("studio", TAILNET).expect("the file"));
    let left = ring.0.lock().expect("the entries").clone();
    assert_eq!(left.into_values().collect::<Vec<_>>(), ["of the lan"]);
    assert_eq!(store.load().expect("open"), session(LAN, "of the lan"));
    assert!(store.remove_way("studio", CONNECT).expect("the file"));
    assert!(!store.remove_way("studio", LAN).expect("the file"));
    assert_eq!(store.load().expect("open"), session(LAN, "of the lan"));
}

/// Trust for pull requests belongs to all addresses of a machine (`pullRequestRoutingConnectionKey`).
#[test]
fn trust_stays_in_another_order_and_goes_with_an_address_for_good() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    store.make_folder().expect("a folder");
    let file = json!({ "current": "studio", "sessions": [three_ways()] });
    std::fs::write(store.file(), file.to_string()).expect("written");
    let trusted = || {
        let ways = store.machines_by_way().1["studio"].clone();
        permission_of(&store.pull_sharing(), "studio", &ways)
    };
    let trust = || {
        let ways = store.machines_by_way().1["studio"].clone();
        let kept = store.keep_pull_sharing("studio", &ways, Permission::Read);
        kept.expect("kept");
        assert_eq!(trusted(), Permission::Read);
    };
    trust();
    let other = order([CONNECT, TAILNET, LAN]);
    assert!(store.order_ways("studio", &other).expect("the file"));
    assert_eq!(trusted(), Permission::Read);
    // Paired once more at the same address, it is reached as before.
    store.save(&session(LAN, "once more")).expect("saved");
    assert_eq!(trusted(), Permission::Read);

    assert!(store.remove_way("studio", TAILNET).expect("the file"));
    assert_eq!(trusted(), Permission::Off);
    // Neither does the same address bring it back.
    let mut back = store.read().expect("the file");
    let entry = back.of_mut("studio").expect("it is saved");
    entry.take(session(TAILNET, "again"), Some("none"));
    store.write(&mut back, true).expect("written");
    assert_eq!(store.machines_by_way().1["studio"].len(), 3);
    assert_eq!(trusted(), Permission::Off);
    assert_eq!(store.pull_sharing(), []);

    trust();
    let left = store.leave_account("studio", CONNECT).expect("the file");
    assert_eq!(left, crate::store::Left::Way);
    assert_eq!(store.pull_sharing(), []);
    trust();
    store
        .save(&session("http://desk:3773", "moved"))
        .expect("saved");
    assert_eq!(store.pull_sharing(), []);
}

#[test]
fn a_way_that_could_not_be_taken_out_of_the_file_keeps_its_token() {
    let folder = tempfile::tempdir().expect("a folder");
    let ring = Arc::new(Ring::default());
    let store = Store::new(folder.path().join("app")).kept_in(ring.clone());
    store.make_folder().expect("a folder");
    let file = json!({ "current": "studio", "sessions": [three_ways()] });
    std::fs::write(store.file(), file.to_string()).expect("written");
    store.settle().expect("settled");
    // Nothing can be written there.
    let next = super::super::beside(&store.file(), "new");
    std::fs::create_dir_all(next.join("in the way")).expect("a folder");
    store.remove_way("studio", LAN).expect_err("not written");
    assert_eq!(store.load().expect("open"), session(LAN, "of the lan"));
    std::fs::remove_dir_all(next).expect("gone");
    assert!(store.remove_way("studio", LAN).expect("the file"));
    let left = ring.0.lock().expect("the entries").clone();
    assert_eq!(left.into_values().collect::<Vec<_>>(), ["of the tailnet"]);
}

/// "Add route": nothing that is there gives its place, and no token goes with another address.
#[test]
fn a_way_that_is_added_leaves_every_other_one_and_its_token() {
    let folder = tempfile::tempdir().expect("a folder");
    let ring = Arc::new(Ring::default());
    let store = Store::new(folder.path().join("app")).kept_in(ring.clone());
    store.make_folder().expect("a folder");
    let desk = json!({
        "origin": "http://desk:3773", "environmentId": "desk", "label": "Desk", "token": "of the desk",
    });
    let file = json!({ "current": "desk", "sessions": [three_ways(), desk] });
    std::fs::write(store.file(), file.to_string()).expect("written");
    store.settle().expect("settled");
    let ways = || store.machines_by_way().1.remove("studio").expect("saved");
    let tokens = || ring.0.lock().expect("the entries").clone();
    let before = tokens();

    // At an address that it has, with or without the slash, nothing changes.
    for known in [LAN.to_owned(), format!("{LAN}/")] {
        let added = store.add_way(&session(&known, "another one"));
        assert_eq!(added.expect("the file"), Added::Known);
    }
    assert_eq!(tokens(), before);

    // The kind it is of says its place, and among those it is the first.
    let new = "https://studio.example.com";
    let added = store.add_way(&session(new, "of the new one"));
    assert_eq!(added.expect("the file"), Added::Saved);
    assert_eq!(ways(), [LAN, TAILNET, new, CONNECT]);
    let mut all = before.clone();
    all.insert(format!("studio {new}"), "of the new one".to_owned());
    assert_eq!(tokens(), all);
    let near = "http://192.168.7.7:3773";
    let added = store.add_way(&session(near, "of the near one"));
    assert_eq!(added.expect("the file"), Added::Saved);
    assert_eq!(ways(), [near, LAN, TAILNET, new, CONNECT]);
    // The one that is shown is another one.
    let current = store.load().expect("open").environment_id;
    assert_eq!(current, "desk");

    // One over SSH, and no second one.
    let ssh = |name: &str| {
        let target = crate::ssh::Target::typed(name, "", "").expect("a name");
        target.saved_origin()
    };
    let added = store.add_way(&session(&ssh("studio"), "of the tunnel"));
    assert_eq!(added.expect("the file"), Added::Saved);
    assert_eq!(ways(), [near, LAN, TAILNET, new, &ssh("studio"), CONNECT]);
    let before = tokens();
    let added = store.add_way(&session(&ssh("other"), "of the other tunnel"));
    assert_eq!(added.expect("the file"), Added::OverSsh);
    assert_eq!(tokens(), before);

    // Not where it cannot be written, and not for a server that is gone.
    let next = super::super::beside(&store.file(), "new");
    std::fs::create_dir_all(next.join("in the way")).expect("a folder");
    let late = session("https://late.example.com", "of a late one");
    store.add_way(&late).expect_err("not written");
    assert_eq!(tokens(), before);
    std::fs::remove_dir_all(next).expect("gone");
    store.remove("studio").expect("removed");
    assert_eq!(store.add_way(&late).expect("the file"), Added::Gone);
    let left: Vec<_> = tokens().into_values().collect();
    assert_eq!(left, ["of the desk"]);
}

#[test]
fn a_machine_of_the_account_gets_a_way_of_its_own_and_keeps_that_one() {
    let mut one = entry(json!({
        "origin": CONNECT, "environmentId": "studio", "label": "In the account", "token": "",
    }));
    assert_eq!(one.refuses(LAN), None);
    one.add(session(LAN, "of the lan"));
    assert_eq!(one.origins(), [LAN, CONNECT]);
    // It has the name that the machine itself says.
    assert_eq!(one.session, session(LAN, "of the lan"));
}
