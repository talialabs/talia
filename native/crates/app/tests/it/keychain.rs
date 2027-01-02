//! The app with its tokens in a vault that takes its time or says no, as a Keychain does.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use talia_native::app::{App, Phase, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::{Store, Vault};
use talia_native_testing::Home;

use crate::machines::{draft, open, serve_two, show, write};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::window::toasted;
use crate::{FRAME, enter};

#[derive(Debug, Default)]
pub(crate) struct Keychain {
    entries: Mutex<BTreeMap<String, String>>,
    /// While a test holds it, the system has not been answered.
    pub(crate) asking: Mutex<()>,
    refuses_get: AtomicBool,
    pub(crate) refuses_set: AtomicBool,
    refuses_delete: AtomicBool,
    /// How many of the next `set`s are refused.
    refusals: AtomicUsize,
}

impl Vault for Keychain {
    fn get(&self, account: &str) -> io::Result<Option<String>> {
        drop(self.asking.lock());
        if self.refuses_get.load(Ordering::SeqCst) {
            return Err(io::Error::other("Denied"));
        }
        let entries = self.entries.lock().expect("entries");
        Ok(entries.get(account).cloned())
    }

    fn set(&self, account: &str, token: &str) -> io::Result<()> {
        drop(self.asking.lock());
        let once = self
            .refusals
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            });
        if once.is_ok() || self.refuses_set.load(Ordering::SeqCst) {
            return Err(io::Error::other("Denied"));
        }
        let mut entries = self.entries.lock().expect("entries");
        entries.insert(account.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> io::Result<bool> {
        drop(self.asking.lock());
        if self.refuses_delete.load(Ordering::SeqCst) {
            return Err(io::Error::other("Denied"));
        }
        self.entries.lock().expect("entries").remove(account);
        Ok(true)
    }
}

fn start(store: &Store) -> Runtime<App> {
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime
}

fn phase(runtime: &Runtime<App>) -> Option<&Phase> {
    match &runtime.state.screen {
        Screen::Pairing(pairing) => Some(&pairing.phase),
        Screen::Main(_) => None,
    }
}

fn unopened(runtime: &Runtime<App>) -> bool {
    matches!(phase(runtime), Some(Phase::Unopened { words, .. })
        if words == "The Keychain did not give the token: Denied")
}

#[test]
fn the_window_goes_on_while_the_keychain_asks_and_a_no_is_not_a_sign_out() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, links_a) = serve_two(&tokio, &first);
    let (b, links_b) = serve_two(&tokio, &second);
    let keychain = Arc::new(Keychain::default());
    let store = Store::in_home(&own.path().join("home")).kept_in(keychain.clone());

    let mut runtime = start(&store);
    runtime.click("link");
    enter(&mut runtime, &links_a[0]);
    until(&mut runtime, "the first server saved", |runtime| {
        open(runtime).is_some() && store.machines().len() == 1
    });
    let id_a = store.machines()[0].environment_id.clone();
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &links_b[0]);
    until(&mut runtime, "the second server saved", |runtime| {
        open(runtime).is_some() && store.machines().len() == 2
    });
    let id_b = { store.machines().into_iter() }
        .find(|one| one.current)
        .expect("the current one")
        .environment_id;
    assert_ne!(id_a, id_b);
    assert_eq!(keychain.entries.lock().expect("entries").len(), 2);
    drop(runtime);

    // The next start: the window draws while the system waits for its answer.
    let asking = keychain.asking.lock().expect("held");
    // The app itself has an empty window for a moment, as the form would only flash.
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.state.starts_empty();
    for _ in 0..5 {
        runtime.frame(FRAME);
        if phase(&runtime) != Some(&Phase::Opening) {
            assert!(runtime.find("pairing").is_none());
        }
    }
    until(
        &mut runtime,
        "the form that says what is waited for",
        |runtime| phase(runtime) == Some(&Phase::Opening) && runtime.find("pairing").is_some(),
    );
    drop(runtime);
    let mut runtime = start(&store);
    for _ in 0..5 {
        runtime.frame(FRAME);
    }
    assert_eq!(phase(&runtime), Some(&Phase::Opening));
    keychain.refuses_get.store(true, Ordering::SeqCst);
    drop(asking);
    until(&mut runtime, "the refusal", unopened);
    assert_eq!(store.machines().len(), 2);
    assert!(runtime.find("cancel-pairing").is_none());

    // Asked once more, and allowed this time.
    keychain.refuses_get.store(false, Ordering::SeqCst);
    runtime.click("try-again");
    until(&mut runtime, "the server", |runtime| {
        runtime.state.main().is_some()
    });
    show(&mut runtime, "one");

    // Another server that is refused does not take the first one away, which needs no asking.
    keychain.refuses_get.store(true, Ordering::SeqCst);
    crate::machines::open_unopened(&mut runtime, &id_a);
    until(&mut runtime, "the refusal", unopened);
    runtime.click(&format!("open:{id_b}"));
    assert_eq!(open(&runtime), Some("one"));

    // And it can be let go of from there.
    crate::machines::open_unopened(&mut runtime, &id_a);
    until(&mut runtime, "the refusal", unopened);
    runtime.click("forget");
    assert_eq!(store.machines().len(), 2);
    wait_out_a_double_click(&mut runtime);
    runtime.click("remove-confirm");
    until(&mut runtime, "the other server", |runtime| {
        runtime.state.main().is_some() && store.machines().len() == 1
    });
    assert_eq!(keychain.entries.lock().expect("entries").len(), 1);

    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

#[test]
fn a_token_the_keychain_did_not_take_can_be_saved_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let keychain = Arc::new(Keychain::default());
    keychain.refuses_set.store(true, Ordering::SeqCst);
    let store = Store::in_home(&own.path().join("home")).kept_in(keychain.clone());

    let mut runtime = start(&store);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "what is said", |runtime| {
        said(runtime).is_some_and(|(_, words)| words.starts_with("Denied. "))
    });
    assert_eq!(store.machines(), []);
    runtime.frame(FRAME);
    crate::machines::environments(&mut runtime);
    let listed = runtime.state.machines.known[0].clone();
    let id = &listed.environment_id;
    assert!(runtime.find(&format!("machine:{id}")).is_some());
    assert!(runtime.find("save-again-here").is_some());
    // The notice names it.
    let named = format!("“{}” was not saved", listed.label);
    assert_eq!(said(&runtime).map(|(title, _)| title), Some(named));

    // The pairing screen offers to save it, and leads back to it though the store has nothing.
    crate::machines::pair_another(&mut runtime);
    assert!(runtime.find("unkept").is_some() && runtime.find("save-again").is_some());
    runtime.click("cancel-pairing");
    assert!(runtime.state.main().is_some());

    crate::machines::pair_another(&mut runtime);
    keychain.refuses_set.store(false, Ordering::SeqCst);
    runtime.click("save-again");
    until(&mut runtime, "the session saved", |runtime| {
        !runtime.state.machines.unsaved() && store.machines().len() == 1
    });
    assert!(
        store
            .load()
            .is_some_and(|session| !session.token.is_empty())
    );
    runtime.frame(FRAME);
    assert!(runtime.find("save-again").is_none());
    runtime.click("cancel-pairing");
    assert_eq!(said(&runtime), None);

    drop(runtime);
    tokio.block_on(server.kill());
}

/// One that was not saved cannot stay saved while it is off. The press says so, and it stays.
#[test]
fn a_server_that_was_not_saved_says_why_it_cannot_be_disconnected() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let keychain = Arc::new(Keychain::default());
    keychain.refuses_set.store(true, Ordering::SeqCst);
    let store = Store::in_home(&own.path().join("home")).kept_in(keychain.clone());

    let mut runtime = start(&store);
    runtime.click("link");
    enter(&mut runtime, &links[0]);
    until(&mut runtime, "what is said", |runtime| {
        said(runtime).is_some_and(|(_, words)| words.starts_with("Denied. "))
    });
    let id = runtime.state.machines.known[0].environment_id.clone();
    crate::machines::environments(&mut runtime);
    assert!(runtime.find(&format!("machine-switch:{id}")).is_some());
    // Not with the pointer: the message that it was not saved may lie over it.
    runtime.update(|app, tx| app.press_switch(&id, tx));
    until(&mut runtime, "why it stays", |runtime| {
        said(runtime).is_some_and(|(title, _)| {
            title == "Could not disconnect server: it is not saved on this device."
        })
    });
    assert!(!runtime.state.is_switched_off(&id));
    assert!(runtime.state.main().is_some());

    drop(runtime);
    tokio.block_on(server.kill());
}

/// The newest message over the screen: its title and its words.
fn said(runtime: &Runtime<App>) -> Option<(String, String)> {
    runtime.state.main()?;
    toasted(runtime)
}

/// Pairs the server with `link` from wherever the app is, and waits for its screen.
fn pair(runtime: &mut Runtime<App>, link: &str) {
    if runtime.state.main().is_some() {
        crate::machines::pair_another(runtime);
    }
    runtime.click("link");
    enter(runtime, link);
    until(runtime, "the server", |runtime| open(runtime).is_some());
}

#[test]
fn a_removal_answered_late_leaves_the_server_paired_again_alone() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let keychain = Arc::new(Keychain::default());
    let store = Store::in_home(&own.path().join("home")).kept_in(keychain.clone());

    let mut runtime = start(&store);
    pair(&mut runtime, &links[0]);
    until(&mut runtime, "the server saved", |_| store.load().is_some());
    let first = store.load().expect("a session");
    show(&mut runtime, "one");
    write(&mut runtime, "half written");

    // A removal that is refused throws no drafts away.
    keychain.refuses_delete.store(true, Ordering::SeqCst);
    crate::machines::forget(&mut runtime, &first.environment_id);
    until(&mut runtime, "the refusal", |runtime| {
        said(runtime).is_some_and(|(title, _)| title.starts_with("Could not remove"))
    });
    assert_eq!(draft(&runtime), "half written");
    keychain.refuses_delete.store(false, Ordering::SeqCst);
    until(&mut runtime, "the draft on disk", |_| {
        on_disk(own.path()).contains("half written")
    });

    let asking = keychain.asking.lock().expect("held");
    crate::machines::forget(&mut runtime, &first.environment_id);
    pair(&mut runtime, &links[1]);
    show(&mut runtime, "one");
    assert_eq!(draft(&runtime), "half written");
    write(&mut runtime, ", typed after pairing again");
    // The app can be quit while the system asks.
    runtime.update(talia_native::app::quit);
    drop(asking);
    until(&mut runtime, "both answered", |_| {
        store.load().is_some_and(|now| now.token != first.token)
    });
    for _ in 0..5 {
        runtime.frame(FRAME);
    }
    assert_eq!(draft(&runtime), "half written, typed after pairing again");

    // And on disk: the next start has them.
    drop(runtime);
    let kept = on_disk(own.path());
    assert!(
        kept.contains("half written, typed after pairing again"),
        "{kept}"
    );

    tokio.block_on(server.kill());
}

/// What is in the drafts' files under `folder`.
fn on_disk(folder: &Path) -> String {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let found = entries.map(|entry| {
        let path = entry.path();
        if path.is_dir() {
            on_disk(&path)
        } else if folder.ends_with("drafts") {
            std::fs::read_to_string(path).unwrap_or_default()
        } else {
            String::new()
        }
    });
    found.collect()
}

#[test]
fn a_refusal_of_an_earlier_pairing_does_not_bring_its_token_back() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let keychain = Arc::new(Keychain::default());
    keychain.refusals.store(1, Ordering::SeqCst);
    let store = Store::in_home(&own.path().join("home")).kept_in(keychain.clone());

    let mut runtime = start(&store);
    let asking = keychain.asking.lock().expect("held");
    pair(&mut runtime, &links[0]);
    pair(&mut runtime, &links[1]);
    drop(asking);
    until(&mut runtime, "the second one saved", |_| {
        store.load().is_some()
    });
    for _ in 0..5 {
        runtime.frame(FRAME);
    }
    assert!(!runtime.state.machines.unsaved());
    assert_eq!(said(&runtime), None);

    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_window_does_not_wait_for_another_app_that_holds_the_lock() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let store = Store::in_home(&own.path().join("home"));

    let mut runtime = start(&store);
    pair(&mut runtime, &links[0]);
    let id = store.load().expect("a session").environment_id;
    let held = store.try_hold().expect("free");
    crate::machines::forget(&mut runtime, &id);
    runtime.frame(FRAME);
    assert!(runtime.state.main().is_some());
    assert_eq!(store.machines().len(), 1);
    drop(held);
    until(&mut runtime, "the removal", |runtime| {
        runtime.state.main().is_none() && store.machines().is_empty()
    });

    drop(runtime);
    tokio.block_on(server.kill());
}

/// The window is empty for a moment only, also where no server is known and another app has the files.
#[test]
fn an_empty_window_becomes_the_form_while_another_app_holds_the_lock() {
    let own = Home::new();
    let store = Store::in_home(&own.path().join("home"));
    let held = store.try_hold().expect("free");
    let host = host_with(store.clone(), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.state.starts_empty();
    runtime.frame(FRAME);
    until(&mut runtime, "the form", |runtime| {
        phase(runtime) == Some(&Phase::Editing) && runtime.find("pairing").is_some()
    });
    drop(held);
}

#[test]
fn a_token_that_stayed_in_the_file_is_told_of() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (home, own) = (Home::new(), Home::new());
    let (server, links) = serve_two(&tokio, &home);
    let plain = Store::in_home(&own.path().join("home"));
    let mut runtime = start(&plain);
    pair(&mut runtime, &links[0]);
    drop(runtime);

    let keychain = Arc::new(Keychain::default());
    keychain.refuses_set.store(true, Ordering::SeqCst);
    let mut runtime = start(&plain.clone().kept_in(keychain));
    until(&mut runtime, "the server and what is said", |runtime| {
        open(runtime).is_some()
            && said(runtime).is_some_and(|(said, _)| said.contains("did not take a token"))
    });

    drop(runtime);
    tokio.block_on(server.kill());
}
