//! Cookies of another browser for a profile of the browser here, by the buttons that a person presses.
//! The other browser is a made-up one in a folder that is thrown away.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_managed_policy::Places;
use talia_native::app::outside::{Claimed, Start, claim_in};
use talia_native::app::{App, poll};
use talia_native::web_engine::scripted::Scripted;
use talia_native::web_engine::tab::{Clear, Import, Tabs};
use talia_native_client::Store;
use talia_native_client::browser_import::{Computer, Platform, Reason, Secret, Secrets};
use talia_native_client::browser_settings::ON_THIS_COMPUTER;
use talia_native_client::browser_settings::profiles::PROFILES;
use talia_native_client::outside::Request;
use talia_native_testing::PATIENCE;

use crate::window::main_of;
use crate::{goes_on, scene_timed, settle};

const VALUE: &str = "made-up-value-7431";
const HELIUM: &str = "home/Library/Application Support/net.imput.helium";

/// A Keychain that gives out one made-up password, or nothing.
#[derive(Default)]
struct MadeUp {
    refuses: bool,
    asked: AtomicUsize,
}

impl Secrets for MadeUp {
    fn keychain(&self, _: &str, _: &str) -> Result<Secret, Reason> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        if self.refuses {
            return Err(Reason::NeedsKeychainApproval);
        }
        Secret::new("made-up password".to_owned()).ok_or(Reason::KeychainItemMissing)
    }

    fn keyring(&self, _: &str) -> Result<Secret, Reason> {
        Err(Reason::KeychainUnavailable)
    }
}

struct Trial {
    runtime: Runtime<App>,
    engine: Scripted,
    folder: tempfile::TempDir,
    secrets: Arc<MadeUp>,
    /// How often System Settings was opened.
    opened: Arc<Mutex<u32>>,
}

/// A Helium with a profile that has two cookies that can be taken, and one that no browser would.
fn helium(folder: &Path) {
    let profile = folder.join(HELIUM).join("Default");
    std::fs::create_dir_all(&profile).expect("a folder");
    let database = rusqlite::Connection::open(profile.join("Cookies")).expect("a database");
    let made = database.execute_batch(&format!(
        "create table meta (key text primary key, value);
         insert into meta values ('version', 23);
         create table cookies (host_key text, name text, value text, encrypted_value blob,
             path text, expires_utc integer, is_secure integer, is_httponly integer,
             samesite integer, top_frame_site_key text);
         insert into cookies values
             ('app.example', 'session', '{VALUE}', x'', '/', 0, 1, 1, 1, ''),
             ('.shop.example', 'basket', '{VALUE}', x'', '/', 0, 1, 0, -1, ''),
             ('odd.example', '__Host-a', '{VALUE}', x'', '/', 0, 0, 0, 1, '');"
    ));
    made.expect("made");
}

fn computer(folder: &Path, secrets: Arc<MadeUp>, opened: &Arc<Mutex<u32>>) -> Computer {
    let home = folder.join("home");
    let opened = Arc::clone(opened);
    Computer {
        platform: Platform::Mac,
        config_home: home.join(".config"),
        chrome_config_home: home.join(".config"),
        home,
        secrets,
        asks_access: Arc::new(move || {
            *opened.lock().expect("not poisoned") += 1;
            true
        }),
        policy: Places {
            file: folder.join("policy.json"),
            profile: None,
        },
        ..Computer::this()
    }
}

fn trial_in(scene: &str, secrets: MadeUp) -> Trial {
    let folder = tempfile::tempdir().expect("a folder");
    helium(folder.path());
    let secrets = Arc::new(secrets);
    let opened = Arc::default();
    let computer = computer(folder.path(), Arc::clone(&secrets), &opened);
    let engine = Scripted::default();
    let store = Store::new(folder.path().join("talia"));
    store
        .change_device(ON_THIS_COMPUTER, |_| json!(true))
        .expect("kept");
    let mut runtime = scene_timed(scene, goes_on);
    let (mine, state) = (engine.clone(), folder.path().join("userdata"));
    runtime.update(move |app, _| {
        app.browser_import.computer = Some(computer);
        let main = app.main_mut().expect("the main screen");
        main.load_preferences(store);
        main.set_web_engine(Some(Rc::new(mine)), None);
        main.note_server_here(Some(state));
        // As the app has it once it is connected.
        main.quotes.environment = "env-here".into();
    });
    settle(&mut runtime);
    Trial {
        runtime,
        engine,
        folder,
        secrets,
        opened,
    }
}

fn trial() -> Trial {
    trial_in("settings-browser", MadeUp::default())
}

impl Trial {
    fn tick(&mut self) {
        self.runtime.update(|app, tx| {
            poll(app, 0.0, tx);
        });
        settle(&mut self.runtime);
    }

    fn element(&self, key: &str) -> Option<ElementInfo> {
        let mut all = self.runtime.elements().into_iter();
        all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
    }

    fn says(&self, key: &str) -> String {
        let words = self.element(key).and_then(|one| one.text);
        words.unwrap_or_default()
    }

    fn press(&mut self, key: &str) {
        assert!(self.element(key).is_some(), "no {key}");
        self.runtime.click(key);
        settle(&mut self.runtime);
    }

    /// Waits for what a thread does.
    fn until(&mut self, about: &str, is: impl Fn(&Self) -> bool) {
        let end = Instant::now() + PATIENCE;
        while !is(self) {
            assert!(
                Instant::now() < end,
                "{about}: {}",
                self.says("browser-import-title")
            );
            std::thread::yield_now();
            self.tick();
        }
    }

    fn title(&mut self, words: &str) {
        self.until(words, |trial| trial.says("browser-import-title") == words);
    }

    fn opens_menu(&mut self) {
        self.press("browser-profile-new-trigger");
        self.until("what there is to import from", |trial| {
            trial.element("browser-import-from:Helium").is_some()
                || trial
                    .element("browser-import-says")
                    .is_some_and(|_| !trial.is_looking())
        });
    }

    fn is_looking(&self) -> bool {
        let all = self.runtime.elements();
        all.iter()
            .any(|one| one.text.as_deref() == Some("Looking for browsers\u{2026}"))
    }

    fn chooses_helium(&mut self) {
        self.opens_menu();
        self.press("browser-import-from:Helium");
    }

    /// What the web engine was given.
    fn given(&mut self) -> Import {
        self.until("the cookies to come to the web engine", |trial| {
            !trial.engine.7.borrow().is_empty()
        });
        self.engine.7.borrow_mut().remove(0)
    }

    fn profiles(&self) -> Vec<Value> {
        let kept = main_of(&self.runtime).device().value(PROFILES);
        kept.as_array().cloned().unwrap_or_default()
    }

    fn file(&self) -> PathBuf {
        self.folder.path().join("policy.json")
    }

    /// Nothing of a cookie is in a file of talia's.
    fn kept_no_cookie(&self) {
        let mut folders = vec![self.folder.path().join("talia")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let bytes = std::fs::read(&path).unwrap_or_default();
                let words = String::from_utf8_lossy(&bytes);
                assert!(!words.contains(VALUE), "{}", path.display());
            }
        }
        let shown = self.runtime.elements();
        assert!(
            !shown.iter().any(|one| {
                let words = [&one.text, &one.label];
                words
                    .into_iter()
                    .flatten()
                    .any(|words| words.contains(VALUE))
            }),
            "it is shown"
        );
    }
}

#[test]
fn a_new_profile_gets_the_cookies_and_is_listed_once_it_has_them() {
    let mut trial = trial();
    trial.chooses_helium();
    trial.title("Import from Helium");
    assert!(trial.element("browser-import-source:Default").is_some());
    assert_eq!(trial.secrets.asked.load(Ordering::Relaxed), 0);
    trial.press("browser-import-start");
    let given = trial.given();
    assert_eq!(trial.says("browser-import-title"), "Importing cookies");
    // It stays while they are on their way.
    trial.runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut trial.runtime);
    assert!(trial.element("browser-import").is_some());
    let mut names: Vec<&str> = given.cookies.iter().map(|one| one.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["basket", "session"]);
    assert!(given.cookies.iter().all(|one| one.value == VALUE));
    assert!(trial.profiles().is_empty(), "it is not there yet");
    given.done.send(Vec::new()).expect("it is waited for");
    trial.title("Imported 2 cookies");
    assert!(
        trial
            .says("browser-import-about")
            .starts_with("Added to Helium for ")
    );
    assert!(
        trial
            .says("browser-import-about")
            .ends_with(" 1 cookie skipped.")
    );
    let listed = trial.profiles();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["name"], "Helium");
    trial.kept_no_cookie();
    trial.press("browser-import-done");
    assert!(trial.element("browser-import").is_none());
}

#[test]
fn what_the_web_engine_does_not_take_is_said() {
    let mut trial = trial();
    trial.chooses_helium();
    trial.press("browser-import-start");
    trial.given().done.send(vec![1]).expect("waited for");
    trial.title("Imported 1 cookie");
    let skipped = trial.element("browser-import-skipped");
    assert!(skipped.is_some(), "the sites are named");
}

#[test]
fn a_profile_that_is_there_gets_them_and_stays_as_it_is() {
    let mut trial = trial();
    trial.press("browser-profile-new-trigger");
    trial.press("browser-profile-blank");
    let before = trial.profiles();
    let id = before[0]["id"].as_str().expect("an id").to_owned();
    trial.chooses_helium();
    trial.press(&format!("browser-import-into:{id}"));
    trial.press("browser-import-start");
    trial.given().done.send(Vec::new()).expect("waited for");
    trial.title("Imported 2 cookies");
    assert_eq!(trial.profiles(), before);
}

/// As in the web app, whose choices are buttons: the arrows only go along.
#[test]
fn an_arrow_does_not_choose_whose_cookies_are_replaced() {
    let mut trial = trial();
    trial.press("browser-profile-new-trigger");
    trial.press("browser-profile-blank");
    let id = trial.profiles()[0]["id"]
        .as_str()
        .expect("an id")
        .to_owned();
    trial.chooses_helium();
    let chosen = |trial: &Trial| {
        let tree = trial.runtime.accessibility_tree();
        let name = trial.element("browser-import-into-new").expect("the card");
        let name = name.accessible_name.expect("its name");
        let node = { tree.nodes.iter() }.find(|(_, node)| node.label() == Some(name.as_str()));
        format!("{:?}", node.expect("its node").1.toggled()) == "Some(True)"
    };
    assert!(chosen(&trial));
    let new = "browser-import-into-new";
    trial.runtime.update(|_, tx| tx.focus(new, true));
    settle(&mut trial.runtime);
    // Over the default profile, which stands between them.
    for _ in 0..2 {
        trial.runtime.key(KeyEvent::from(Key::Down));
        settle(&mut trial.runtime);
    }
    let other = format!("browser-import-into:{id}");
    assert!(trial.element(&other).expect("the other card").focused);
    assert!(chosen(&trial));
    trial.runtime.key(KeyEvent::from(Key::Text(" ".into())));
    settle(&mut trial.runtime);
    assert!(!chosen(&trial));
}

#[test]
fn a_store_that_does_not_open_leaves_no_profile_behind() {
    let mut trial = trial();
    trial.chooses_helium();
    trial.press("browser-import-start");
    let given = trial.given();
    let profile = given.profile.clone();
    drop(given);
    trial.title("Couldn\u{2019}t import from Helium");
    assert!(trial.profiles().is_empty());
    let cleared = trial.engine.2.borrow().clone();
    assert_eq!(cleared, [(profile, Clear::All)]);
    // It can be tried again.
    trial.press("browser-import-again");
    trial.given().done.send(Vec::new()).expect("waited for");
    trial.title("Imported 2 cookies");
}

#[test]
fn a_profile_that_cannot_be_kept_is_not_listed_and_its_cookies_go() {
    let mut trial = trial();
    trial.chooses_helium();
    trial.press("browser-import-start");
    let given = trial.given();
    // A folder stands where the file with the choices is written.
    let kept = trial.folder.path().join("talia");
    std::fs::remove_dir_all(&kept).expect("away");
    std::fs::write(&kept, "in the way").expect("written");
    given.done.send(Vec::new()).expect("waited for");
    trial.title("Couldn\u{2019}t import from Helium");
    assert!(trial.profiles().is_empty());
    assert_eq!(trial.engine.2.borrow().len(), 1);
}

#[test]
fn at_the_limit_only_a_profile_that_is_there_can_get_them() {
    let mut trial = trial();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        for _ in 0..30 {
            main.new_profile();
        }
    });
    settle(&mut trial.runtime);
    let before = trial.profiles();
    trial.opens_menu();
    assert!(trial.element("browser-profile-full").is_some());
    trial.press("browser-import-from:Helium");
    assert!(trial.element("browser-import-into-new").is_none());
    trial.press("browser-import-start");
    trial.given().done.send(Vec::new()).expect("waited for");
    trial.title("Imported 2 cookies");
    assert_eq!(trial.profiles(), before);
}

#[test]
fn a_running_browser_is_to_be_quit_first() {
    let mut trial = trial();
    let lock = trial.folder.path().join(HELIUM).join("SingletonLock");
    let runs = format!("{}-{}", Computer::this().host_name, std::process::id());
    std::os::unix::fs::symlink(runs, &lock).expect("a lock");
    trial.chooses_helium();
    trial.title("Quit Helium to import");
    trial.press("browser-import-quit");
    trial.until("it to be looked at again", |trial| {
        trial.says("browser-import-title") == "Quit Helium to import"
    });
    std::fs::remove_file(&lock).expect("quit");
    trial.press("browser-import-quit");
    trial.title("Import from Helium");
    // It was started again between the choice and the press.
    std::os::unix::fs::symlink("elsewhere-1", &lock).expect("a lock");
    trial.press("browser-import-start");
    trial.title("Quit Helium to import");
    assert!(trial.engine.7.borrow().is_empty());
    assert_eq!(trial.secrets.asked.load(Ordering::Relaxed), 0);
}

#[test]
fn a_keychain_that_the_person_refuses_ends_it() {
    let mut trial = trial_in(
        "settings-browser",
        MadeUp {
            refuses: true,
            ..MadeUp::default()
        },
    );
    trial.chooses_helium();
    trial.press("browser-import-start");
    trial.title("Couldn\u{2019}t import from Helium");
    assert_eq!(
        trial.says("browser-import-about"),
        Reason::NeedsKeychainApproval.words()
    );
    assert!(trial.engine.7.borrow().is_empty() && trial.profiles().is_empty());
    trial.press("browser-import-leave");
    assert!(trial.element("browser-import").is_none());
}

#[test]
fn a_policy_that_forbids_it_or_cannot_be_read_offers_no_browser() {
    let policies = [
        r#"{"schemaVersion":1,"organization":"Example Corp","limits":{"browserCookieImport":false}}"#,
        "{",
    ];
    for policy in policies {
        let mut trial = trial();
        std::fs::write(trial.file(), policy).expect("written");
        trial.opens_menu();
        assert!(trial.element("browser-import-from:Helium").is_none());
        assert!(trial.element("browser-import-says").is_some());
    }
    // One that comes after the browser was chosen counts too.
    let mut trial = trial();
    trial.chooses_helium();
    std::fs::write(trial.file(), policies[0]).expect("written");
    trial.press("browser-import-start");
    trial.title("Couldn\u{2019}t import from Helium");
    assert!(trial.element("browser-import-again").is_none());
    assert!(trial.engine.7.borrow().is_empty());
    assert_eq!(trial.secrets.asked.load(Ordering::Relaxed), 0);
}

#[test]
fn where_no_tabs_run_no_browser_is_looked_for() {
    let mut trial = trial();
    trial.engine.5.borrow_mut().0 = Some(Tabs::Not(talia_native::web_engine::tab::Unfit {
        why: "This system has no engine.".to_owned(),
        command: None,
        is_boxless: false,
    }));
    trial.press("browser-profile-new-trigger");
    trial.tick();
    assert!(!trial.is_looking());
    assert!(trial.element("browser-import-says").is_some());
    assert!(trial.element("browser-import-from:Helium").is_none());
}

#[test]
fn a_server_elsewhere_gets_no_cookies() {
    let mut trial = trial();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").note_server_here(None);
    });
    trial.opens_menu();
    trial.runtime.click("browser-import-from:Helium");
    settle(&mut trial.runtime);
    assert!(trial.element("browser-import").is_none());
}

/// That macOS keeps a file back cannot be made up, so the dialog begins at that step.
#[test]
fn safari_waits_for_full_disk_access_and_goes_on_with_it() {
    let mut trial = trial_in("browser-import-access", MadeUp::default());
    trial.press("browser-import-allow");
    trial.until("System Settings", |trial| {
        *trial.opened.lock().expect("not poisoned") == 1
    });
    assert!(trial.element("browser-import-allowed").is_none());
    let safari = trial
        .folder
        .path()
        .join("home/Library/Containers/com.apple.Safari/Data/Library/Cookies");
    std::fs::create_dir_all(&safari).expect("a folder");
    std::fs::write(safari.join("Cookies.binarycookies"), b"cook\0\0\0\0").expect("written");
    let end = Instant::now() + PATIENCE;
    while trial.element("browser-import-allowed").is_none() {
        assert!(Instant::now() < end, "it is never seen");
        crate::later(1.0);
        trial.tick();
    }
    trial.press("browser-import-continue");
    trial.title("Import from Safari");
}

/// `Press` has a private field, so only the file of the buttons can make one, and what looks at a
/// browser or takes from it wants one. This holds the two ways around that shut.
#[test]
fn only_a_press_of_the_person_leads_to_the_browsers_of_this_computer() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut folders = vec![sources.clone()];
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("the sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let words = std::fs::read_to_string(&path).unwrap_or_default();
            let name = path.strip_prefix(&sources).expect("inside").display();
            for what in ["Press(())", "list_now", "read_now", "Computer::this"] {
                if words.contains(what) {
                    found.push(format!("{name}: {what}"));
                }
            }
        }
    }
    found.sort();
    assert_eq!(
        found,
        [
            "app/browser_import.rs: list_now",
            "app/browser_import.rs: read_now",
            "app/outside.rs: Computer::this",
            "browser_import_view.rs: Press(())",
        ]
    );
}

/// A program could press the buttons there, or have the dialog shown as a scene.
#[test]
fn an_app_that_a_program_can_drive_has_no_computer() {
    assert!(!Start::of_tooling().is_by_hand(None));
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("own"));
    let Claimed::Runs(start) = claim_in(&store, Request::default(), None, false) else {
        panic!("no other app runs");
    };
    assert!(start.is_by_hand(None));
    assert!(start.is_by_hand(Some(OsStr::new(""))));
    assert!(!start.is_by_hand(Some(OsStr::new("/run/inspect"))));
}

#[test]
fn nothing_is_looked_at_before_the_menu_is_opened() {
    let mut trial = trial();
    for _ in 0..3 {
        crate::later(5.0);
        trial.tick();
    }
    assert!(trial.element("browser-import-from:Helium").is_none());
    assert!(!trial.is_looking());
    assert_eq!(trial.secrets.asked.load(Ordering::Relaxed), 0);
    // A test has no computer of its own either: a scene finds nothing.
    let scene = crate::scene("settings-browser");
    assert!(scene.state.browser_import.computer.is_none());
}
