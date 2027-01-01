//! A browser's tab in this computer's web engine: what the server is told of it, what the person
//! does to it and what its page asks. The engine is a scripted one.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::browser::PAGE;
use talia_native::app::right::Surface;
use talia_native::app::{App, Server, poll};
use talia_native::web_engine::tab::{
    Cannot, Clear, Does, Downloaded, Failed, Fetched, Frame, Hand, News, Place, Profile, Question,
    Way,
};
use talia_native::web_engine::{Lost, scripted::Browsed, scripted::Scripted};
use talia_native_client::browser::Seen;
use talia_native_client::browser::door::Door;
use talia_native_client::browser::host::Host;
use talia_native_client::{Action, Event, NOT_REACHED, News as Said, Refusal, Store};
use tempfile::TempDir;

use crate::browser::{page_zooms, press_with_command};
use crate::{enter, goes_on, later, scene_timed, settle};

mod boxes;
mod mac_run;
mod marks;
mod usual;

struct Trial {
    runtime: Runtime<App>,
    engine: Scripted,
    folder: TempDir,
}

/// The number and what is asked, of the calls of this method.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn on() -> Trial {
    with(|store| {
        let on = |_| json!(true);
        let kept = store.change_device("browserOnThisComputer", on);
        kept.expect("it is kept");
    })
}

/// With what `keeps` has put into the app's folder before it starts.
fn with(keeps: impl FnOnce(&Store)) -> Trial {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_timed("browser", goes_on);
    let engine = Scripted::default();
    let store = Store::new(folder.path().join("talia"));
    keeps(&store);
    let mine = engine.clone();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.load_preferences(store);
        main.set_web_engine(Some(Rc::new(mine)), None);
    });
    settle(&mut runtime);
    Trial {
        runtime,
        engine,
        folder,
    }
}

impl Trial {
    fn tick(&mut self) {
        self.runtime.update(|app, tx| {
            poll(app, 0.0, tx);
        });
        settle(&mut self.runtime);
    }

    /// Opens a tab and has the server name it `id`.
    fn opens(&mut self, url: Option<&str>, id: &str) -> Value {
        let url = url.map(str::to_owned);
        self.runtime.update(move |app, _| {
            { app.main_mut() }.expect("main").new_browser_tab(url);
        });
        self.names(id)
    }

    /// Answers the last `preview.open`.
    fn names(&mut self, id: &str) -> Value {
        let last = calls(&self.runtime, "preview.open").pop();
        self.names_one(last.expect("asked"), id)
    }

    fn names_one(&mut self, (number, asked): (u64, Value), id: &str) -> Value {
        let status = asked["url"].as_str().map_or_else(
            || json!({"_tag": "Idle"}),
            |url| json!({"_tag": "Loading", "url": url, "title": ""}),
        );
        let mut snapshot = json!({"tabId": id, "threadId": asked["threadId"], "runtime":
            asked["runtime"], "navStatus": status, "profileId": asked["profileId"],
            "canGoBack": false, "canGoForward": false});
        if asked["headless"] == true {
            snapshot["headless"] = json!(true);
        }
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Answered {
                number,
                answer: Ok(snapshot),
            });
        });
        self.tick();
        asked
    }

    /// An event of the tabs, or a new connection.
    fn hears(&mut self, news: Said) {
        let main = self.runtime.state.main().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let followed = actions.iter().rev().find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "subscribePreviewEvents" => {
                Some(*number)
            }
            _ => None,
        });
        let number = followed.expect("the tabs are followed");
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Streamed { number, news });
        });
        self.tick();
    }

    /// The server started again and has no tabs: it says so in its first list.
    fn starts_again(&mut self, epoch: &str) {
        let before = calls(&self.runtime, "preview.list").len();
        self.hears(Said::Again);
        assert!(calls(&self.runtime, "preview.list").len() > before);
        self.lists_nothing(epoch);
    }

    fn lists_nothing(&mut self, epoch: &str) {
        let asked = calls(&self.runtime, "preview.list").pop();
        let (number, _) = asked.expect("a list");
        let answer = Ok(json!({"serverEpoch": epoch, "revision": 0, "sessions": []}));
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Answered { number, answer });
        });
        self.tick();
    }

    fn told(&self) -> Vec<Value> {
        let all = calls(&self.runtime, "preview.reportStatus").into_iter();
        all.map(|(_, told)| told).collect()
    }

    fn page(&self, at: usize) -> Rc<Browsed> {
        Rc::clone(&self.engine.1.borrow()[at])
    }

    fn says(&mut self, at: usize, news: Vec<News>) {
        self.page(at).says.borrow_mut().extend(news);
        self.tick();
    }

    fn did(&self, at: usize) -> Vec<Does> {
        self.page(at).did.take()
    }

    /// The element with the keyboard.
    fn focused(&self) -> Option<String> {
        let all = self.runtime.elements();
        { all.iter() }
            .find(|one| one.focused)
            .map(|one| one.path.clone())
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        let all = self.runtime.elements();
        let one = { all.iter() }.find(|one| one.path.ends_with(key));
        one.unwrap_or_else(|| panic!("no {key}")).rect
    }

    fn has_keys(&self, key: &str) -> bool {
        self.focused().is_some_and(|path| path.contains(key))
    }

    fn named(&self, words: &str) -> bool {
        let all = self.runtime.elements();
        { all.iter() }
            .flat_map(|one| [&one.label, &one.text])
            .flatten()
            .any(|said| said.contains(words))
    }
}

fn place(begun: u32, url: &str, title: &str) -> News {
    News::At(Place {
        begun,
        url: url.to_owned(),
        title: title.to_owned(),
        loading: false,
        back: begun > 1,
        forward: false,
    })
}

#[test]
fn a_tab_runs_here_and_the_server_knows_where_it_is() {
    let mut trial = on();
    let asked = trial.opens(Some("https://a.example/"), "tab_5");
    assert_eq!(asked["runtime"], "desktop");
    let page = trial.page(0);
    assert_eq!(page.opened.address, "https://a.example/");
    let Profile::Kept(folder, _) = &page.opened.profile else {
        panic!("a profile that is kept")
    };
    assert!(folder.starts_with(trial.folder.path()));
    assert!(trial.did(0).contains(&Does::Seen(true)));
    assert!(trial.runtime.find(PAGE).is_some());
    // No picture is asked of the server for it, and nobody has to take control.
    assert!(!trial.named("Release control") && !trial.named("Loading the page"));

    trial.says(0, vec![place(2, "https://a.example/b", "A lamp")]);
    assert!(trial.named("A lamp"));
    let live = trial.runtime.state.main().expect("main");
    assert_eq!(*live.page.address.text, *"https://a.example/b");
    later(0.3);
    trial.tick();
    let (_, told) = calls(&trial.runtime, "preview.reportStatus")
        .pop()
        .expect("told");
    assert_eq!(told["tabId"], "tab_5");
    assert_eq!(
        told["navStatus"],
        json!({"_tag": "Success", "url": "https://a.example/b", "title": "A lamp"})
    );

    trial.runtime.click("browser:Back");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Back]);
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "b.example");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Go("https://b.example/".to_owned())]);

    // Another tab in front: the page goes on, unseen. Closing it ends it.
    trial.opens(Some("https://c.example/"), "tab_6");
    assert_eq!(trial.did(0), [Does::Seen(false)]);
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").close_surface("browser:tab_5");
    });
    trial.tick();
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
    let closed = calls(&trial.runtime, "preview.close")
        .pop()
        .expect("closed");
    assert_eq!(closed.1["tabId"], "tab_5");
}

#[test]
fn what_a_page_asks_and_hands_out_is_answered_here() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    trial.did(0);
    let question = |kind, message: &str| {
        News::Asks(Question {
            kind,
            message: message.to_owned(),
            default: String::new(),
        })
    };
    trial.says(0, vec![question("confirm", "Light the lamp?")]);
    assert!(trial.named("Light the lamp?"));
    trial.runtime.click("browser-dialog:Dismiss");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Answer(false, String::new())]);
    trial.says(0, vec![News::Asked]);
    assert!(!trial.named("Light the lamp?"));
    // A server asks for a name while the page asks too: one after the other.
    let host = "b.example:443".to_owned();
    let sign_in = News::SignIn {
        host,
        realm: String::new(),
        again: false,
    };
    trial.says(0, vec![question("alert", "A lamp."), sign_in]);
    assert!(trial.named("A lamp.") && !trial.named("b.example:443 asks"));
    trial.says(0, vec![News::Asked]);
    assert!(!trial.named("A lamp.") && trial.named("b.example:443 asks"));
    trial.says(0, vec![News::SignedIn]);
    assert!(!trial.named("b.example:443 asks"));
    // Where the page has the keyboard its question gets it, and gives it back.
    trial.runtime.click(PAGE);
    settle(&mut trial.runtime);
    trial.says(0, vec![question("prompt", "Which lamp?")]);
    enter(&mut trial.runtime, "red");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Answer(true, "red".to_owned())]);
    trial.says(0, vec![News::Asked]);
    let all = trial.runtime.elements();
    let focused = all.iter().find(|one| one.focused).expect("one");
    assert!(focused.path.ends_with(PAGE), "{}", focused.path);

    let host = "a.example:443".to_owned();
    let (realm, again) = ("Lamp room".to_owned(), false);
    trial.says(0, vec![News::SignIn { host, realm, again }]);
    assert!(trial.named("a.example:443 asks you to sign in. It says: Lamp room"));
    // A tab that comes back in front still asks.
    trial.opens(Some("https://c.example/"), "tab_6");
    assert!(!trial.named("Lamp room"));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(talia_native::app::right::Surface::Browser("tab_5".into()));
    });
    trial.tick();
    assert!(trial.named("Lamp room"));
    // What was asked in its place, and not drawn yet, is not answered in its name.
    let newer = |host: &str| News::SignIn {
        host: host.to_owned(),
        realm: String::new(),
        again: false,
    };
    trial.did(0);
    let two = [News::SignedIn, newer("d.example:443")];
    let page = trial.page(0);
    trial.runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        let drawn = main
            .browser_sign_in()
            .expect("a question")
            .challenge
            .clone();
        page.says.borrow_mut().extend(two);
        main.answer_browser_sign_in(&drawn, true);
    });
    trial.tick();
    let signs_in = |did: &Does| matches!(did, Does::SignIn(_));
    assert!(!trial.did(0).iter().any(signs_in));
    assert!(trial.named("d.example:443 asks"));
    trial.runtime.click("browser-sign-in:dismiss");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::SignIn(None)]);
    trial.says(0, vec![News::SignedIn]);

    let held = Rc::new(());
    let file = Downloaded::new(trial.folder.path().join("7"), Rc::clone(&held));
    let what = Fetched {
        name: "../lamp.csv".to_owned(),
        url: "https://a.example/lamp.csv".to_owned(),
        took: Duration::ZERO,
    };
    let size = 12;
    trial.says(0, vec![News::Downloaded { what, size, file }]);
    assert!(trial.named("lamp.csv"));
    assert_eq!(Rc::strong_count(&held), 2);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let id = main.browser_extras.offered[0].download.id.clone();
        assert_eq!(main.browser_extras.offered[0].download.name, "lamp.csv");
        main.dismiss_browser_download(&id);
    });
    assert_eq!(Rc::strong_count(&held), 1, "the engine throws it away");
}

#[test]
fn the_keyboard_comes_back_to_the_page_and_reaches_its_address() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    trial.runtime.click(PAGE);
    settle(&mut trial.runtime);
    let to_address = |trial: &mut Trial| {
        let mac = cfg!(target_os = "macos");
        trial.runtime.key(KeyEvent {
            key: Key::Command('l'),
            mods: Mods {
                cmd: true,
                ctrl: !mac,
                logo: mac,
                ..Mods::default()
            },
        });
        settle(&mut trial.runtime);
    };
    let sign_in = || News::SignIn {
        host: "a.example:443".to_owned(),
        realm: String::new(),
        again: false,
    };
    trial.says(0, vec![sign_in()]);
    assert!(trial.has_keys("browser-username"), "{:?}", trial.focused());
    trial.runtime.click("browser-sign-in:dismiss");
    settle(&mut trial.runtime);
    trial.says(0, vec![News::SignedIn]);
    assert!(trial.has_keys(PAGE), "{:?}", trial.focused());

    // From the question too it is the tab's key, and not that of the pull requests.
    trial.says(0, vec![sign_in()]);
    to_address(&mut trial);
    assert!(trial.has_keys("browser-address"), "{:?}", trial.focused());
    trial.says(0, vec![News::SignedIn]);
    assert!(trial.has_keys("browser-address"), "{:?}", trial.focused());

    // The page of a new tab comes in the place of the one with the keyboard, and hears of it.
    trial.runtime.click(PAGE);
    settle(&mut trial.runtime);
    trial.opens(Some("https://c.example/"), "tab_6");
    trial.tick();
    trial.tick();
    assert!(trial.has_keys(PAGE), "{:?}", trial.focused());
    let main = trial.runtime.state.main().expect("main");
    assert!(main.page.live.as_ref().is_some_and(|live| live.has_keys));

    // With the keyboard nowhere, an address after the key does not become a message.
    trial.runtime.update(|_, tx| tx.blur());
    settle(&mut trial.runtime);
    assert_eq!(trial.focused(), None);
    to_address(&mut trial);
    assert!(trial.has_keys("browser-address"), "{:?}", trial.focused());
}

#[test]
fn tabs_that_a_restart_of_the_server_took_go_on_under_their_new_names() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_1");
    trial.opens(Some("https://b.example/"), "tab_2");
    trial.says(0, vec![place(1, "https://a.example/", "Lamp A")]);
    trial.says(1, vec![place(1, "https://b.example/", "Lamp B")]);
    let (asked, told) = (
        calls(&trial.runtime, "preview.open").len(),
        trial.told().len(),
    );
    trial.starts_again("two");
    later(0.3);
    trial.tick();
    assert_eq!(trial.told().len(), told, "those names are nobody's now");
    let again = calls(&trial.runtime, "preview.open").split_off(asked);
    let of = |url: &str| {
        let one = again.iter().find(|one| one.1["url"] == url);
        one.expect("opened again").clone()
    };
    let (a, b) = (of("https://a.example/"), of("https://b.example/"));
    assert_eq!((&a.1["runtime"], again.len()), (&json!("desktop"), 3));
    // The names the other way round, and an event of another device's tab between them.
    trial.names_one(b, "tab_1");
    let thread = trial.runtime.state.main().expect("main").thread_id();
    let closed = json!({"type": "closed", "threadId": thread, "tabId": "tab_2",
        "serverEpoch": "two", "revision": 3});
    trial.hears(Said::Values(vec![closed]));
    trial.names_one(a, "tab_2");
    assert_eq!(trial.engine.1.borrow().len(), 2, "no page began anew");
    for at in [0, 1] {
        assert_eq!(Rc::strong_count(&trial.page(at)), 3, "it runs on");
    }
    assert!(calls(&trial.runtime, "preview.close").is_empty());
    later(0.3);
    trial.tick();
    let told = trial.told().split_off(told);
    let mut at: Vec<_> = { told.iter() }
        .map(|told| (told["tabId"].as_str(), told["navStatus"]["url"].as_str()))
        .collect();
    at.sort_unstable();
    assert_eq!(
        at,
        [
            (Some("tab_1"), Some("https://b.example/")),
            (Some("tab_2"), Some("https://a.example/")),
        ]
    );
    // Each is the tab's that has its name now.
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(talia_native::app::right::Surface::Browser("tab_2".into()));
    });
    trial.tick();
    let main = trial.runtime.state.main().expect("main");
    assert_eq!(*main.page.address.text, *"https://a.example/");
}

#[test]
fn a_lost_tab_that_gets_the_same_name_again_keeps_its_page() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_1");
    // What the page made itself is no address for the server.
    trial.says(0, vec![place(2, "blob:https://a.example/1", "Made here")]);
    let mine = |trial: &Trial| {
        let all = calls(&trial.runtime, "preview.open").into_iter().rev();
        let mut of = all.filter(|one| one.1["runtime"] == "desktop");
        of.next().expect("opened again")
    };
    trial.starts_again("two");
    let (number, asked) = mine(&trial);
    assert_eq!(asked["url"], Value::Null);
    // The connection is lost before the answer: the next one asks again, and the page runs on.
    trial.runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: String::new(),
        });
        main.heard(Event::Answered { number, answer });
    });
    trial.starts_again("two");
    let again = mine(&trial);
    assert!(again.0 > number);
    trial.names_one(again, "tab_1");
    assert_eq!(trial.engine.1.borrow().len(), 1);
    assert_eq!(Rc::strong_count(&trial.page(0)), 3);
    assert!(calls(&trial.runtime, "preview.close").is_empty());
}

/// A tab that this one's page opened.
fn by_page(opener: &Browsed) -> Rc<Browsed> {
    Browsed::new(talia_native::web_engine::tab::Opened {
        address: "https://a.example/new".to_owned(),
        profile: opener.opened.profile.clone(),
        downloads: opener.opened.downloads.clone(),
        with_server: opener.opened.with_server,
        drives: opener.opened.drives,
        waker: None,
    })
}

fn popup(new: &Rc<Browsed>, is_window: bool, by_agent: bool) -> News {
    News::Popup {
        tab: Rc::new(Rc::clone(new)),
        is_window,
        by_agent,
    }
}

#[test]
fn a_page_opens_another_tab_in_its_own_profile() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    let opened = trial.page(0);
    let new = by_page(&opened);
    trial.says(0, vec![popup(&new, false, false)]);
    let asked = trial.names("tab_6");
    assert_eq!(
        (&asked["runtime"], &asked["url"]),
        (&json!("desktop"), &Value::Null)
    );
    assert_eq!(asked["profileId"], "default");
    new.says
        .borrow_mut()
        .push(place(1, "https://a.example/new", "New lamp"));
    trial.tick();
    assert!(trial.named("New lamp"));
    assert_eq!(trial.engine.1.borrow().len(), 1, "it runs already");
    assert!(new.did.borrow().contains(&Does::Seen(true)));
    // The page closes itself.
    new.says.borrow_mut().push(News::Closed);
    trial.tick();
    assert_eq!(Rc::strong_count(&new), 1);
}

#[test]
fn a_page_that_fails_or_ends_says_so_and_can_be_tried_again() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    trial.did(0);
    let failed = |begun| {
        News::Failed(Failed {
            begun,
            url: "https://gone.example/".to_owned(),
            code: -105,
            description: "ERR_NAME_NOT_RESOLVED".to_owned(),
        })
    };
    // The engine is at the page before again: the tab stays where it failed.
    trial.says(
        0,
        vec![failed(2), place(2, "https://a.example/", "The old lamp")],
    );
    assert!(trial.named("DNS address could not be found"));
    assert!(!trial.named("The old lamp"));
    assert!(trial.runtime.find(PAGE).is_none(), "it takes no press");
    // Back is to that page, where the engine still is.
    trial.runtime.click("browser:Back");
    settle(&mut trial.runtime);
    assert!(trial.did(0).is_empty() && trial.runtime.find(PAGE).is_some());
    assert!(trial.named("The old lamp"));
    trial.says(0, vec![failed(2)]);
    trial.runtime.click("browser-again");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Go("https://gone.example/".to_owned())]);
    trial.says(0, vec![place(3, "https://gone.example/", "There")]);
    assert!(trial.named("There") && !trial.named("DNS address"));

    // The word on where it was comes after it.
    let after = place(3, "https://gone.example/", "There");
    trial.says(0, vec![News::Crashed(3), after]);
    assert!(trial.named("This page stopped."));
    trial.runtime.click("browser-again");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Go("https://gone.example/".to_owned())]);

    // The engine does not run at all: the tab says why, and new ones are the server's.
    *trial.page(0).ends.borrow_mut() = Some(Lost::Engine("No WebKitGTK.".to_owned()));
    trial.tick();
    assert!(trial.named("No WebKitGTK."));
    let asked = trial.opens(Some("https://a.example/"), "tab_7");
    assert_eq!(asked["runtime"], "server");
}

/// WebKit goes to none of some ports, and shows an empty page without a word.
#[test]
fn a_port_that_no_browser_goes_to_is_no_empty_page() {
    let mut trial = on();
    trial.opens(Some("http://a.example:6000/"), "tab_5");
    trial.did(0);
    trial.says(0, vec![place(2, "about:blank", "")]);
    assert!(trial.named("a.example:6000 isn’t responding"));
    assert!(trial.named("Browsers don't open pages on port 6000"));
    // That empty page is not what "Back" goes to.
    trial.says(0, vec![place(2, "about:blank", "")]);
    trial.runtime.click("browser:Back");
    settle(&mut trial.runtime);
    assert_eq!(trial.did(0), [Does::Back]);
    trial.says(0, vec![place(3, "https://a.example/", "The lamp")]);
    assert!(trial.named("The lamp") && !trial.named("isn’t responding"));
    // One that a page went to by itself is one.
    trial.says(0, vec![place(4, "about:blank", "")]);
    assert!(!trial.named("isn’t responding"));
}

#[test]
fn what_is_not_of_this_computer_stays_the_servers() {
    let mut trial = on();
    for address in [
        "http://localhost:5173/",
        "http://127.0.0.1:1/",
        "http://[::1]/",
        "localhost:5173",
        "0.0.0.0:80/a",
    ] {
        assert_eq!(trial.opens(Some(address), "tab_s")["runtime"], "server");
    }
    assert!(trial.engine.1.borrow().is_empty());
    // An empty tab that is sent there goes on in the server's browser, in its place.
    assert_eq!(trial.opens(None, "tab_5")["runtime"], "desktop");
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "localhost:3000");
    settle(&mut trial.runtime);
    let asked = trial.names("tab_t");
    assert_eq!(asked["runtime"], "server");
    assert!(trial.engine.1.borrow().is_empty());
    let closed = calls(&trial.runtime, "preview.close")
        .pop()
        .expect("closed");
    assert_eq!(closed.1["tabId"], "tab_5");
    // A page that leads there is not shown this computer's: the person can have it opened there.
    trial.opens(Some("https://a.example/"), "tab_6");
    trial.did(0);
    trial.says(
        0,
        vec![place(2, "http://localhost:3000/", "Not the server's")],
    );
    assert!(trial.named("This address is on the server's computer."));
    assert!(!trial.named("Not the server's") && trial.runtime.find(PAGE).is_none());
    assert_eq!(trial.did(0), [Does::Stop]);
    let url = "http://127.0.0.1:3000/".to_owned();
    let by_agent = false;
    trial.says(0, vec![News::Opens { url, by_agent }]);
    assert_eq!(trial.names("tab_v")["runtime"], "server");
    // Off again, and nothing opens here.
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("browserOnThisComputer", json!(false));
    });
    let asked = trial.opens(Some("https://a.example/"), "tab_u");
    assert_eq!(asked["runtime"], "server");
}

impl Trial {
    /// The doors that the client was asked for, and those that were given up.
    fn doors(&self) -> (Vec<(u64, Door)>, Vec<u64>) {
        let main = self.runtime.state.main().expect("the main screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let (mut asked, mut left) = (Vec::new(), Vec::new());
        for action in actions {
            match action {
                Action::Door { number, door } => asked.push((*number, door.clone())),
                Action::Unwatch { number } => left.push(*number),
                _ => {}
            }
        }
        left.retain(|left| asked.iter().any(|(number, _)| number == left));
        (asked, left)
    }

    fn door_says(&mut self, number: u64, seen: Seen) {
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Seen { number, seen });
        });
        self.tick();
    }
}

fn wishes(wish: u64) -> News {
    News::Local { wish, cannot: None }
}

fn no_door(wish: u64) -> Does {
    Does::Door(Way { wish, proxy: None })
}

fn failed(begun: u32, url: &str) -> News {
    News::Failed(Failed {
        begun,
        url: url.to_owned(),
        code: -102,
        description: "ERR_CONNECTION_REFUSED".to_owned(),
    })
}

#[test]
fn the_servers_localhost_opens_here_where_the_engine_takes_a_door() {
    let mut trial = on();
    trial.engine.4.set(true);
    let asked = trial.opens(Some("http://localhost:5173/"), "tab_5");
    assert_eq!(asked["runtime"], "desktop");
    assert_eq!(trial.page(0).opened.address, "http://localhost:5173/");
    assert!(!trial.page(0).opened.with_server);
    // No door before a page goes there, and one for all that wait.
    assert!(trial.doors().0.is_empty());
    trial.opens(Some("https://a.example/"), "tab_6");
    trial.did(0);
    trial.did(1);
    trial.says(0, vec![wishes(7)]);
    trial.says(1, vec![wishes(7)]);
    let (asked, left) = trial.doors();
    let [(number, _)] = asked[..] else {
        panic!("{asked:?}")
    };
    assert!(left.is_empty());
    // It ends before it listened: the page is told so, and its failure has the reason.
    let over = Seen::Over {
        code: 0,
        reason: String::new(),
    };
    trial.door_says(number, over);
    let given = |trial: &Trial| -> Vec<Does> {
        let all = trial.did(0).into_iter().chain(trial.did(1));
        all.filter(|did| matches!(did, Does::Door(_))).collect()
    };
    assert_eq!(given(&trial), [no_door(7)]);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_5".into()));
    });
    trial.tick();
    trial.says(0, vec![failed(1, "http://localhost:5173/")]);
    assert!(trial.named("localhost:5173 isn’t responding"));
    assert!(trial.named("can't open the way to the server's localhost"));
    // Tried again, the engine wishes anew, and what was said of the wish before is old.
    trial.runtime.click("browser-retry");
    trial.says(0, vec![wishes(9), News::Free(7)]);
    let (asked, left) = trial.doors();
    assert_eq!((asked.len(), left.len()), (2, 0));
    trial.says(0, vec![place(2, "http://localhost:5173/", "The lamp")]);
    assert!(trial.named("The lamp"));
    // Not used any more, and wished for once more.
    trial.says(1, vec![News::Free(9)]);
    assert_eq!(trial.doors().1, [asked[1].0]);
    trial.says(1, vec![wishes(12)]);
    // It goes with the last tab.
    for tab in ["browser:tab_5", "browser:tab_6"] {
        assert_eq!(trial.doors().1.len(), 1);
        trial.runtime.update(move |app, _| {
            app.main_mut().expect("main").close_surface(tab);
        });
        trial.tick();
    }
    let (asked, left) = trial.doors();
    assert_eq!(left, [asked[1].0, asked[2].0]);
}

#[test]
fn a_computer_with_a_proxy_opens_no_door() {
    let mut trial = on();
    trial.engine.4.set(true);
    trial.opens(Some("http://localhost:5173/"), "tab_5");
    trial.did(0);
    let cannot = Some(Cannot::Proxy);
    trial.says(0, vec![News::Local { wish: 7, cannot }]);
    assert!(trial.doors().0.is_empty());
    assert_eq!(trial.did(0), [no_door(7)]);
    trial.says(0, vec![failed(1, "http://localhost:5173/")]);
    assert!(trial.named("This computer uses a proxy"));
}

#[test]
fn zoom_words_and_what_is_cleared_reach_the_engine() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    trial.did(0);
    trial.runtime.update(|app, _| {
        use talia_native_client::browser_extras::Adjust;
        let main = app.main_mut().expect("main");
        main.browser_adjust("tab_5", Adjust::HardReload);
        main.browser_adjust("tab_5", Adjust::ClearCookies);
        main.browser_adjust("tab_5", Adjust::Zoom(1.25));
    });
    assert_eq!(trial.did(0), [Does::HardReload]);
    let cleared = trial.engine.2.take();
    assert_eq!(
        cleared,
        [(trial.page(0).opened.profile.clone(), Clear::Cookies)]
    );
    let (_, zoom) = calls(&trial.runtime, "preview.adjust")
        .pop()
        .expect("asked");
    assert_eq!(zoom["zoomFactor"], 1.25);
}

/// Also with a page that runs in the app, which has the keyboard itself.
#[test]
fn the_zoom_keys_are_for_a_page_that_runs_here_too() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    for place in [PAGE, "browser-address"] {
        let before = page_zooms(&trial.runtime).len();
        trial.runtime.click(place);
        settle(&mut trial.runtime);
        assert!(trial.has_keys(place), "{:?}", trial.focused());
        for sign in ['=', '+', '-', '0'] {
            press_with_command(&mut trial.runtime, sign);
        }
        let asked = page_zooms(&trial.runtime).split_off(before);
        assert_eq!(asked, [1.1, 1.1, 0.9, 1.0], "{place}");
    }
    assert_eq!(trial.runtime.state.window_frame.zoom(), 1.0);
}

impl Trial {
    /// The server is on this computer, and has not taken this app in yet.
    fn hosts_not_yet(&mut self) -> u64 {
        let folder = self.folder.path().to_owned();
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            main.note_server_here(Some(folder));
        });
        self.tick();
        let main = self.runtime.state.main().expect("main");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let host = actions.iter().rev().find_map(|action| match action {
            Action::Host { number, .. } => Some(*number),
            _ => None,
        });
        host.expect("it comes as the server's app")
    }

    /// The server is on this computer and takes this app for its own.
    fn hosts(&mut self) -> u64 {
        let number = self.hosts_not_yet();
        self.host_says(number, Seen::Open);
        // The tab that the server had before comes here too; the tests look at those after it.
        let before = std::mem::take(&mut *self.engine.1.borrow_mut());
        assert_eq!(before.len(), 1);
        assert!(before[0].opened.drives);
        number
    }

    fn host_says(&mut self, number: u64, seen: Seen) {
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Seen { number, seen });
        });
        self.tick();
    }

    /// The server's word of a tab that an agent opened.
    fn agents(&mut self, kind: &str, id: &str, more: &Value) {
        let mut snapshot = json!({"tabId": id, "threadId": self.thread(), "runtime": "server",
            "navStatus": {"_tag": "Loading", "url": "https://a.example/", "title": ""},
            "automationOwner": "agent", "reveal": false, "canGoBack": false,
            "canGoForward": false});
        for (name, value) in more.as_object().into_iter().flatten() {
            snapshot[name] = value.clone();
        }
        let event = json!({"type": kind, "threadId": self.thread(), "tabId": id,
            "snapshot": snapshot});
        self.hears(Said::Values(vec![event]));
    }

    fn host(&self) -> Host {
        let main = self.runtime.state.main().expect("main");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let host = actions.iter().rev().find_map(|action| match action {
            Action::Host { host, .. } => Some(host.clone()),
            _ => None,
        });
        host.expect("a host")
    }

    /// An agent presses at 50, 40 of the page of `tab_7`.
    fn points(&mut self) {
        let said = json!({"type": "pointer", "threadId": self.thread(), "tabId": "tab_7",
            "phase": "click", "x": 50, "y": 40});
        self.host().hears(&said.to_string());
        self.tick();
    }

    fn thread(&self) -> String {
        let lists = calls(&self.runtime, "preview.list");
        let (_, asked) = lists.last().expect("the tabs were asked for");
        asked["threadId"].as_str().expect("a thread").to_owned()
    }
}

#[test]
fn a_tab_that_an_agent_opens_runs_here_and_nobody_has_to_look() {
    let mut trial = on();
    let number = trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let page = trial.page(0);
    assert!(page.opened.drives && page.opened.with_server);
    assert_eq!(page.opened.address, "https://a.example/");
    let Profile::Kept(folder, _) = &page.opened.profile else {
        panic!("the person's own profile")
    };
    assert!(folder.starts_with(trial.folder.path()));
    let did = trial.did(0);
    assert!(
        did.contains(&Does::Seen(false)) && did.contains(&Does::Size(1280, 800)),
        "{did:?}"
    );
    // The server says it every second until the page is there, which it is.
    trial.agents("resized", "tab_7", &json!({}));
    assert_eq!(trial.engine.1.borrow().len(), 1);
    // The person looks at it: the same page.
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    assert!(trial.did(0).contains(&Does::Seen(true)));
    assert_eq!(trial.engine.1.borrow().len(), 1);
    // The server knows where its tabs are.
    trial.says(0, vec![place(1, "https://a.example/", "A lamp")]);
    later(0.3);
    trial.tick();
    assert!(trial.told().is_empty());
    // The server drives it by a page of its own from here on: this one ends.
    trial.agents("resized", "tab_7", &json!({"headless": true}));
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
    // One that comes when this app is not the server's app any more has none.
    let over = Seen::Over {
        code: 0,
        reason: String::new(),
    };
    trial.host_says(number, over);
    trial.agents("opened", "tab_8", &json!({}));
    assert_eq!(trial.engine.1.borrow().len(), 1);
}

/// As in upstream's desktop app: a picker is the agent's while one acts, and a download when it began
/// just after that.
#[test]
fn files_of_a_page_are_the_persons_unless_an_agent_acts_in_it() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    let mut serves = tokio::runtime::Builder::new_current_thread();
    let serves = serves.enable_time().build().expect("a runtime");
    let host = trial.host();
    let drives = host.clone();
    serves.spawn(async move { drives.drivers().await });
    let thread = trial.thread();
    let says = |method: &str, params: Value| {
        let message = json!({"id": 1, "method": method, "params": params}).to_string();
        let said = json!({"type": "cdp", "threadId": thread, "tabId": "tab_7", "message": message});
        host.hears(&said.to_string());
        serves.block_on(async {
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
        });
    };
    let picks = |on: bool| says("Page.setInterceptFileChooserDialog", json!({"enabled": on}));
    let asked = |trial: &Trial| trial.named("Choose file");
    let files = || News::Files(false, String::new());

    trial.says(0, vec![files()]);
    assert!(asked(&trial));
    // The page opens another one for an agent, and the engine ends the person's for it. Of the two
    // it says only the last.
    picks(true);
    trial.says(0, vec![files()]);
    assert!(!asked(&trial));
    picks(false);
    trial.says(0, vec![files()]);
    assert!(asked(&trial));

    let mut downloads = |is_broken: bool| {
        let what = Fetched {
            name: "lamp.csv".to_owned(),
            url: "https://a.example/lamp.csv".to_owned(),
            took: Duration::ZERO,
        };
        let path = trial.folder.path().join("7");
        let news = match is_broken {
            true => News::Broken(what),
            false => News::Downloaded {
                what,
                size: 12,
                file: Downloaded::new(path, Rc::new(())),
            },
        };
        trial.says(0, vec![news]);
        let main = trial.runtime.state.main().expect("main");
        main.browser_extras.offered.len()
    };
    let folder = json!({"behavior": "allowAndName", "downloadPath": "/nowhere",
        "eventsEnabled": true});
    says("Browser.setDownloadBehavior", folder);
    assert_eq!(downloads(false), 1);
    says("Input.insertText", json!({"text": "a"}));
    assert_eq!(downloads(false), 1);
    assert_eq!(downloads(true), 1);
}

fn frame(shade: u8) -> News {
    News::Frame(Some(Frame {
        rgba: Arc::new([shade, shade, shade, 255].repeat(64 * 48)),
        size: (64, 48),
        points: (64.0, 48.0),
    }))
}

/// Of a page without any script of ours: the button is there as for one of the server's, and the movie
/// comes into the person's own folder.
#[test]
fn the_person_records_their_own_tab_wherever_it_goes() {
    let mut trial = on();
    trial.opens(Some("https://a.example/"), "tab_5");
    trial.says(0, vec![place(1, "https://a.example/", "A")]);
    assert!(!trial.page(0).opened.drives);
    assert!(!trial.named("Record page"), "there is nowhere to put it");
    let movies = trial.folder.path().join("movies");
    let folder = movies.clone();
    trial.runtime.update(move |app, _| {
        app.downloads = Some(folder);
    });
    trial.tick();
    trial.did(0);
    let saved = || {
        let all = std::fs::read_dir(&movies).into_iter().flatten().flatten();
        all.map(|one| one.path()).collect::<Vec<_>>()
    };
    let asked = |trial: &Trial| {
        let did = trial.did(0);
        did.iter().any(|one| matches!(one, Does::Frame(_)))
    };
    let presses = |trial: &mut Trial| {
        trial.runtime.click("browser-record");
        trial.tick();
    };

    presses(&mut trial);
    let did = trial.did(0);
    assert!(
        did.contains(&Does::Kept(true)) && did.contains(&Does::Frame(true)),
        "{did:?}"
    );
    assert!(trial.named("Stop recording"));
    trial.says(0, vec![frame(10)]);
    trial.says(0, vec![News::Hand(Hand::Move(9.0, 9.0)), frame(90)]);

    // It goes on where nobody looks.
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Diff);
    });
    trial.tick();
    assert!(trial.did(0).contains(&Does::Seen(false)));
    trial.says(0, vec![frame(120)]);
    later(0.1);
    trial.tick();
    assert!(asked(&trial));

    // And under the name that a server started anew gives the tab.
    trial.starts_again("two");
    let mut again = calls(&trial.runtime, "preview.open").into_iter();
    let own = again.rfind(|one| one.1["url"] == "https://a.example/");
    trial.names_one(own.expect("opened again"), "tab_9");
    trial.says(0, vec![frame(200)]);
    later(0.1);
    trial.tick();
    assert!(asked(&trial));
    let shown = Surface::Browser("tab_9".to_owned());
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(shown.clone());
    });
    trial.tick();
    assert!(trial.named("Stop recording"));

    // Its page ends and comes again, and is in the same movie.
    *trial.page(0).ends.borrow_mut() = Some(Lost::Page("It ended.".to_owned()));
    trial.tick();
    assert!(trial.named("Stop recording") && trial.named("This page stopped."));
    trial.runtime.click("browser-again");
    trial.tick();
    let again = trial.page(1).did.take();
    assert!(again.contains(&Does::Kept(true)), "{again:?}");
    trial.says(1, vec![frame(30)]);
    assert!(saved().len() == 1);

    presses(&mut trial);
    for _ in 0..500 {
        // It looks again after a while of the test's own clock.
        later(1.0);
        trial.tick();
        if trial.named("Recording saved") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(trial.named("Recording saved") && trial.named("Add to chat"));
    let all = saved();
    let [movie] = all.as_slice() else {
        panic!("one movie: {all:?}");
    };
    let written = std::fs::read(movie).expect("the movie");
    assert_eq!(&written[4..8], b"ftyp");
    assert!(trial.page(1).did.take().contains(&Does::Kept(false)));

    // A tab that is closed saves what there is.
    presses(&mut trial);
    trial.says(1, vec![frame(30)]);
    trial.runtime.update(|app, _| {
        { app.main_mut() }
            .expect("main")
            .close_surface("browser:tab_9");
    });
    trial.tick();
    assert_eq!(saved().len(), 2);
}

/// As in T3 Code: of the page alone, while nobody looks too, and into the file that the server names.
#[test]
fn an_agent_has_a_page_recorded_that_nobody_looks_at() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let mut serves = tokio::runtime::Builder::new_current_thread();
    let serves = serves.enable_time().build().expect("a runtime");
    let host = trial.host();
    let drives = host.clone();
    serves.spawn(async move { drives.drivers().await });
    let thread = trial.thread();
    let says = |id: u64, method: &str, params: Value| {
        let message = json!({"id": id, "method": method, "params": params}).to_string();
        let said = json!({"type": "cdp", "threadId": thread, "tabId": "tab_7", "message": message});
        host.hears(&said.to_string());
        serves.block_on(async {
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
        });
    };
    let asked = |trial: &Trial| {
        let did = trial.did(0);
        did.iter()
            .filter(|one| matches!(one, Does::Frame(_)))
            .count()
    };
    let films = |trial: &Trial| {
        let folder = trial.folder.path().join("talia/browser/downloads");
        let folder = folder.join(std::process::id().to_string());
        let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
        all.map(|one| one.path()).collect::<Vec<_>>()
    };

    trial.did(0);
    let how = json!({"frameRate": 30, "maxBytes": 50_000_000});
    says(1, "Talia.startRecording", how.clone());
    trial.tick();
    let did = trial.did(0);
    assert!(
        did.contains(&Does::Kept(true)) && did.contains(&Does::Frame(true)),
        "{did:?}"
    );
    trial.says(0, vec![frame(10)]);
    trial.points();
    assert_eq!(films(&trial).len(), 1);

    // It ends with a picture that is newer than the word to end it.
    let to = trial.folder.path().join("it.mp4.partial");
    says(2, "Talia.stopRecording", json!({"path": to}));
    trial.tick();
    assert!(asked(&trial) > 0);
    assert!(!to.exists());
    trial.says(0, vec![frame(200), frame(250)]);
    trial.tick();
    for _ in 0..500 {
        if to.exists() && films(&trial).is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let movie = std::fs::read(&to).expect("the movie");
    assert_eq!(&movie[4..8], b"ftyp");
    assert!(films(&trial).is_empty(), "nothing is left with the app");

    // One of a tab that is closed goes with it.
    says(3, "Talia.startRecording", how);
    trial.tick();
    trial.says(0, vec![frame(10)]);
    assert_eq!(films(&trial).len(), 1);
    let closed = json!({"type": "closed", "threadId": trial.thread(), "tabId": "tab_7"});
    trial.hears(Said::Values(vec![closed]));
    trial.tick();
    assert!(films(&trial).is_empty());
}

/// The person's own pointer is in their movie and never in the agent's, and either ends alone.
#[test]
fn an_agent_and_the_person_record_the_same_page() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let mut serves = tokio::runtime::Builder::new_current_thread();
    let serves = serves.enable_time().build().expect("a runtime");
    let host = trial.host();
    let drives = host.clone();
    serves.spawn(async move { drives.drivers().await });
    let thread = trial.thread();
    let says = |id: u64, method: &str, params: Value| {
        let message = json!({"id": id, "method": method, "params": params}).to_string();
        let said = json!({"type": "cdp", "threadId": thread, "tabId": "tab_7", "message": message});
        host.hears(&said.to_string());
        serves.block_on(async {
            for _ in 0..10 {
                tokio::task::yield_now().await;
            }
        });
    };
    let movies = trial.folder.path().join("movies");
    let folder = movies.clone();
    trial.runtime.update(move |app, _| {
        app.downloads = Some(folder);
        app.toggle_page_recording("tab_7");
    });
    let how = json!({"frameRate": 30, "maxBytes": 50_000_000});
    says(1, "Talia.startRecording", how);
    trial.tick();
    // Nothing of the page itself is another in any picture.
    for step in 0..40_u8 {
        let at = f64::from(step);
        trial.says(0, vec![News::Hand(Hand::Move(at, 20.0)), frame(200)]);
        later(0.04);
        trial.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    let to = trial.folder.path().join("it.mp4.partial");
    says(2, "Talia.stopRecording", json!({"path": to}));
    trial.tick();
    trial.says(0, vec![frame(200), frame(200)]);
    trial.did(0);
    later(0.1);
    trial.tick();
    let did = trial.did(0);
    assert!(
        did.iter().any(|one| matches!(one, Does::Frame(_))),
        "{did:?}"
    );
    // The switch gives the tab back to the server's browser, whose pictures are not for this movie.
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("browserOnThisComputer", json!(false));
    });
    trial.tick();
    let size = |path: Option<std::path::PathBuf>| {
        let written = path.and_then(|path| std::fs::read(path).ok());
        written.filter(|all| all.windows(4).any(|four| four == b"moov"))
    };
    let mine = || std::fs::read_dir(&movies).ok()?.flatten().next();
    let mut both = (None, None);
    for _ in 0..500 {
        both = (size(Some(to.clone())), size(mine().map(|one| one.path())));
        if both.0.is_some() && both.1.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let (Some(agents), Some(mine)) = both else {
        panic!("two movies")
    };
    assert!(
        agents.len() * 3 / 2 < mine.len(),
        "a pointer that moves over a page at rest: {} and {}",
        agents.len(),
        mine.len()
    );
}

#[test]
fn a_file_that_the_server_reads_has_no_page_here() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({"automationOwner": null}));
    assert!(trial.engine.1.borrow().is_empty());
}

#[test]
fn the_persons_own_tab_is_the_servers_when_it_is_on_this_computer() {
    let mut trial = on();
    trial.hosts();
    let asked = trial.opens(Some("https://a.example/"), "tab_5");
    assert_eq!(asked["runtime"], "server");
    assert!(trial.page(0).opened.drives);
    assert!(trial.did(0).contains(&Does::Seen(true)));
    // The switch: the server's own browser has the tab again, and the page here ends.
    let page = trial.page(0);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("browserOnThisComputer", json!(false));
    });
    trial.tick();
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
}

/// As in upstream's desktop app: the new tab is of no agent, and any can work in it.
#[test]
fn a_tab_that_an_agents_page_opens_is_the_servers_and_stays_behind() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    let first = trial.page(0);
    let seen = |new: &Rc<Browsed>| new.did.borrow().contains(&Does::Seen(true));

    let new = by_page(&first);
    trial.says(0, vec![popup(&new, false, true)]);
    let asked = trial.names("tab_8");
    assert_eq!(asked["runtime"], "server");
    assert!(asked["automationOwner"].is_null() && asked["url"].is_null());
    assert_eq!(asked["profileId"], "default");
    trial.tick();
    assert!(!seen(&new), "the person stays where they are");
    // The server has it to work in, as large as one that nobody has looked at.
    assert!(new.did.borrow().contains(&Does::Size(1280, 800)));
    assert_eq!(trial.engine.1.borrow().len(), 1, "it runs already");

    // The person's own press brings theirs to them.
    let new = by_page(&first);
    trial.says(0, vec![popup(&new, false, false)]);
    assert_eq!(trial.names("tab_9")["runtime"], "server");
    trial.tick();
    assert!(seen(&new));

    // A window of its own is the person's, as one to sign in is, whoever had it opened.
    let new = by_page(&first);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    trial.says(0, vec![popup(&new, true, true)]);
    assert_eq!(trial.names("tab_10")["runtime"], "desktop");
    trial.tick();
    assert!(seen(&new));

    // A link that an agent had opened beside.
    let url = "https://a.example/beside".to_owned();
    let by_agent = true;
    trial.says(0, vec![News::Opens { url, by_agent }]);
    assert_eq!(trial.names("tab_11")["runtime"], "server");
    trial.tick();
    let last = trial.page(1);
    assert_eq!(last.opened.address, "https://a.example/beside");
    assert!(last.opened.drives && !seen(&last));
}

#[test]
fn a_page_that_opened_a_tab_as_the_server_let_go_keeps_it() {
    let mut trial = on();
    let number = trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let new = by_page(&trial.page(0));
    trial.says(0, vec![popup(&new, false, true)]);
    let over = Seen::Over {
        code: 0,
        reason: String::new(),
    };
    trial.host_says(number, over);
    assert_eq!(trial.names("tab_8")["runtime"], "server");
    let closed = calls(&trial.runtime, "preview.close");
    let closed: Vec<_> = closed.iter().map(|one| &one.1["tabId"]).collect();
    assert_eq!(closed, ["tab_8"], "an empty one, for the server's browser");
    // The page runs on, as a tab of the person's.
    assert_eq!(trial.names("tab_9")["runtime"], "desktop");
    let of_a_page = "https://a.example/new";
    new.says.borrow_mut().push(place(1, of_a_page, "New lamp"));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_9".into()));
    });
    trial.tick();
    assert!(trial.named("New lamp") && new.did.borrow().contains(&Does::Seen(true)));
    assert_eq!(calls(&trial.runtime, "preview.close").len(), 1);
}

/// As when it is switched off and on again, or a server elsewhere has the same id.
#[test]
fn a_server_that_is_not_this_computers_any_more_has_no_app_and_gets_it_again() {
    let mut trial = on();
    let number = trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let page = trial.page(0);
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").note_server_here(None);
    });
    trial.tick();
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
    let main = trial.runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let mut ends = actions.iter();
    assert!(
        ends.any(|action| matches!(action, Action::Unwatch { number: ended } if *ended == number))
    );
    // An agent's next tab is the server's own browser's.
    trial.agents("opened", "tab_8", &json!({}));
    assert_eq!(trial.engine.1.borrow().len(), 1);

    let folder = trial.folder.path().to_owned();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.note_server_here(Some(folder));
    });
    trial.tick();
    let main = trial.runtime.state.main().expect("main");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let again = actions.iter().rev().find_map(|action| match action {
        Action::Host { number, .. } => Some(*number),
        _ => None,
    });
    let again = again.filter(|again| *again != number);
    trial.host_says(again.expect("it comes again"), Seen::Open);
    trial.agents("opened", "tab_9", &json!({}));
    let opened = trial.engine.1.borrow();
    let last = opened.last().expect("a page");
    assert!(opened.len() > 1 && last.opened.drives);
}

#[test]
fn an_agents_pointer_takes_no_press_of_the_persons() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    // Smaller than the room for it: it stands in the middle, no larger than it is.
    let small = json!({"viewport": {"_tag": "freeform", "width": 240, "height": 240}});
    trial.agents("resized", "tab_7", &small);
    trial.tick();
    trial.points();
    let page = trial.rect(PAGE);
    let mark = trial.rect("browser-agent-pointer");
    let tip = (mark[0] + 3.0, mark[1] + 3.0);
    assert_eq!(tip, (page[0] + 50.0, page[1] + 40.0));
    // It is over the page, which has the press all the same. For a native view, which has holes under
    // what is drawn over it, only the trial on a Mac shows that.
    assert!(!trial.has_keys(PAGE));
    trial.runtime.pointer_down(tip.0 + 4.0, tip.1 + 6.0);
    trial.runtime.pointer_up(tip.0 + 4.0, tip.1 + 6.0);
    settle(&mut trial.runtime);
    assert!(trial.has_keys(PAGE));
    // Over a page that is a view of the system's the app draws nothing.
    trial.page(0).draws_mark.set(true);
    trial.points();
    assert!(trial.runtime.find("browser-agent-pointer").is_none());
    let mark = trial.page(0).mark.get().expect("the page's own");
    assert_eq!((mark.at, mark.presses), ((50.0, 40.0), true));
}
