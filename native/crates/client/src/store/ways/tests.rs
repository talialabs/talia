use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use serde_json::json;

use super::super::{Store, Vault};
use super::*;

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
    entry.take(session("http://192.168.1.10:3773", "another"));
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
    only.take(session("http://desk:3773", "made-up"));
    assert_eq!(only.session, session("http://desk:3773", "made-up"));
    assert_eq!(only.origins(), ["http://desk:3773", CONNECT]);
}

#[derive(Debug, Default)]
struct Ring(Mutex<BTreeMap<String, String>>);

impl Vault for Ring {
    fn get(&self, account: &str) -> io::Result<Option<String>> {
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
