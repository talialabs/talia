//! The app with its tokens in a vault that takes its time or says no, as a Keychain does.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use talia_native::app::{App, Phase, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::{Store, Vault};
use talia_native_testing::Home;

use crate::machines::{open, serve_two, show};
use crate::server::{now, until};
use crate::{FRAME, enter};

#[derive(Debug, Default)]
struct Keychain {
    entries: Mutex<BTreeMap<String, String>>,
    /// While a test holds it, the system has not been answered.
    asking: Mutex<()>,
    refuses_get: AtomicBool,
    refuses_set: AtomicBool,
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
        if self.refuses_set.load(Ordering::SeqCst) {
            return Err(io::Error::other("Denied"));
        }
        let mut entries = self.entries.lock().expect("entries");
        entries.insert(account.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, account: &str) -> io::Result<()> {
        self.entries.lock().expect("entries").remove(account);
        Ok(())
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
    until(&mut runtime, "the first server", |runtime| {
        open(runtime).is_some()
    });
    let id_a = store.machines()[0].environment_id.clone();
    runtime.click("environments");
    runtime.click("add-environment");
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
    runtime.click("environments");
    runtime.click(&format!("environment:{id_a}"));
    until(&mut runtime, "the refusal", unopened);
    runtime.click(&format!("open:{id_b}"));
    assert_eq!(open(&runtime), Some("one"));

    // And it can be let go of from there.
    runtime.click("environments");
    runtime.click(&format!("environment:{id_a}"));
    until(&mut runtime, "the refusal", unopened);
    runtime.click("forget");
    assert_eq!(store.machines().len(), 2);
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
        let notice = runtime.state.main().and_then(|main| main.notice.as_deref());
        notice.is_some_and(|said| said.starts_with("You will have to pair again"))
    });
    assert_eq!(store.machines(), []);
    runtime.frame(FRAME);
    runtime.click("environments");
    let listed = runtime.state.machines.known[0].environment_id.clone();
    assert!(runtime.find(&format!("environment:{listed}")).is_some());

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

    drop(runtime);
    tokio.block_on(server.kill());
}
