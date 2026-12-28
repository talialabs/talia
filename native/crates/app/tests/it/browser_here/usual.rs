//! Where new tabs open for somebody who has chosen nothing.

use talia_native::web_engine::tab::Tabs;
use talia_native_client::browser_settings::{AUTO_SHOW, ON_THIS_COMPUTER, SETTLED, starts_on};

use super::*;
use crate::beside;

const AT: &str = "https://a.example/";

/// The app as it starts, with nothing chosen.
fn usual() -> Trial {
    with(|store| store.settle_browser().expect("settled"))
}

impl Trial {
    fn configures(&mut self, change: impl Fn(&mut Value) + 'static) {
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            let mut config = main.server_config().value().clone();
            change(&mut config);
            main.set_config(&config);
        });
    }

    fn keeps(&self, key: &str) -> Option<Value> {
        let main = self.runtime.state.main().expect("main");
        main.device().kept(key).cloned()
    }
}

/// Which pages run on this computer without a word of the person's; macOS 13 is the exception.
fn runtime() -> &'static str {
    if starts_on() { "desktop" } else { "server" }
}

#[test]
fn a_new_tab_runs_here_with_nothing_chosen() {
    let mut trial = usual();
    assert_eq!(trial.opens(Some(AT), "tab_5")["runtime"], runtime());
    assert_eq!(trial.keeps(ON_THIS_COMPUTER), None);
}

/// Its folder could not be read or written at the start: nothing runs here that would make the folder
/// by which the next start would take the person for one who had this on.
#[test]
fn before_it_is_settled_no_page_runs_here() {
    let mut trial = with(|_| {});
    assert_eq!(trial.opens(Some(AT), "tab_5")["runtime"], "server");
    assert!(trial.engine.1.borrow().is_empty());
}

#[test]
fn who_switched_it_off_once_stays_off() {
    let mut trial = with(|store| {
        let page = store.browser_folder().join("profiles/one/two");
        std::fs::create_dir_all(page).unwrap();
        store.settle_browser().unwrap();
    });
    assert_eq!(trial.keeps(ON_THIS_COMPUTER), Some(json!(false)));
    assert_eq!(trial.opens(Some(AT), "tab_5")["runtime"], "server");
}

#[test]
fn a_server_elsewhere_that_lets_nobody_to_its_ports_has_the_tab() {
    for closes in [
        |config: &mut Value| config["settings"]["enablePreviewTunnel"] = json!(false),
        |config: &mut Value| {
            config["managedPolicy"] = json!({"limits": {"previewTunnel": false}});
        },
    ] {
        let mut trial = on();
        trial.engine.4.set(true);
        trial.opens(Some(AT), "tab_5");
        trial.configures(closes);
        // Any page, as in upstream's desktop app: not only its `localhost`.
        for (url, tab) in [(AT, "tab_6"), ("http://localhost:5173/", "tab_7")] {
            assert_eq!(trial.opens(Some(url), tab)["runtime"], "server");
        }
        assert_eq!(trial.engine.1.borrow().len(), 1, "the one from before");
        // Which runs on: the engine's list and this are not all that have it.
        assert!(Rc::strong_count(&trial.page(0)) > 2);
        // Open again: the next one runs here.
        trial.configures(|config| {
            config["settings"]["enablePreviewTunnel"] = json!(true);
            config["managedPolicy"] = Value::Null;
        });
        assert_eq!(trial.opens(Some(AT), "tab_8")["runtime"], "desktop");
    }
}

/// The sign-ins of the tab are in the server's browser.
#[test]
fn a_tab_of_the_servers_browser_stays_there_when_the_server_starts_again() {
    let mut trial = on();
    trial.hosts();
    let headless = json!({"headless": true, "automationOwner": null, "reveal": true});
    trial.agents("opened", "tab_7", &headless);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        // The scene has one of its own, which would open again too.
        main.close_surface("browser:tab-1");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    // The server keeps no tab over that, so the app asks for it anew each time.
    for (run, tab) in [("two", "tab_8"), ("three", "tab_9")] {
        let before = calls(&trial.runtime, "preview.open").len();
        trial.starts_again(run);
        assert_eq!(calls(&trial.runtime, "preview.open").len(), before + 1);
        let asked = trial.names(tab);
        assert_eq!(asked["runtime"], "server");
        assert_eq!(asked["headless"], true);
        assert_eq!(asked["url"], AT);
        assert!(trial.engine.1.borrow().is_empty(), "no page runs here");
    }
}

impl Trial {
    /// Shows a tab that a person has opened at the server, whose page no browser has yet.
    fn shows(&mut self, id: &str) {
        self.agents(
            "opened",
            id,
            &json!({"automationOwner": null, "reveal": true}),
        );
        let shown = Surface::Browser(id.to_owned());
        self.runtime.update(move |app, _| {
            app.main_mut().expect("main").open_surface(shown);
        });
        self.tick();
    }

    /// Whether the server is asked for pictures of the tab.
    fn is_watched(&self, id: &str) -> bool {
        let main = self.runtime.state.main().expect("main");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        actions.iter().any(|action| match action {
            Action::Watch { watch, .. } => watch.path.contains(id),
            _ => false,
        })
    }
}

/// The app was closed with a tab that ran here, and the server went on. Were the server asked for its
/// pictures now, its own browser would have it for good, without the sign-ins.
#[test]
fn at_the_start_a_tab_waits_until_the_server_knows_this_app() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").awaits_server_here();
    });
    trial.engine.5.borrow_mut().0 = Some(Tabs::Trying);
    trial.shows("tab_7");
    assert!(!trial.is_watched("tab_7"));
    trial.engine.5.borrow_mut().0 = Some(Tabs::Run);
    // It is this app's now, which begins its page.
    trial.hosts();
    later(10.0);
    trial.tick();
    assert!(!trial.is_watched("tab_7"));
}

#[test]
fn a_tab_does_not_wait_for_ever_for_the_server_to_know_this_app() {
    let awaits = |trial: &mut Trial| {
        trial.runtime.update(|app, _| {
            app.main_mut().expect("main").awaits_server_here();
        });
    };
    let mut trial = on();
    awaits(&mut trial);
    trial.shows("tab_7");
    assert!(!trial.is_watched("tab_7"));
    later(3.1);
    trial.tick();
    assert!(trial.is_watched("tab_7"));
    // One that the server's browser has does not wait at all.
    let mut trial = on();
    awaits(&mut trial);
    let headless = json!({"headless": true, "automationOwner": null, "reveal": true});
    trial.agents("opened", "tab_7", &headless);
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    assert!(trial.is_watched("tab_7"));
}

/// After an update the server's folder is known only when the new version has shown that it runs: the time that is
/// left then is the whole one.
#[test]
fn the_wait_counts_from_when_the_servers_folder_is_known() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").awaits_server_here();
    });
    trial.shows("tab_7");
    later(2.5);
    trial.tick();
    let folder = trial.folder.path().to_owned();
    trial.runtime.update(move |app, _| {
        { app.main_mut() }
            .expect("main")
            .note_server_here(Some(folder));
    });
    trial.tick();
    later(2.5);
    trial.tick();
    assert!(!trial.is_watched("tab_7"));
    later(0.6);
    trial.tick();
    assert!(trial.is_watched("tab_7"));
}

#[test]
fn where_the_server_has_another_app_a_tab_waits_only_a_moment() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").awaits_server_here();
    });
    let number = trial.hosts_not_yet();
    trial.shows("tab_7");
    trial.host_says(number, Seen::Lost);
    assert!(!trial.is_watched("tab_7"), "it is asked again first");
    later(1.1);
    trial.tick();
    assert!(trial.is_watched("tab_7"));
}

/// That is told once, and nobody may look at a tab before much later.
#[test]
fn a_refusal_from_before_a_tab_waits_makes_that_short_too() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.awaits_server_here();
        // The scene's own tab would wait first, and that is done once.
        main.close_surface("browser:tab-1");
    });
    let number = trial.hosts_not_yet();
    trial.host_says(number, Seen::Lost);
    later(60.0);
    trial.shows("tab_7");
    assert!(!trial.is_watched("tab_7"), "it is asked again first");
    later(1.1);
    trial.tick();
    assert!(trial.is_watched("tab_7"));
}

#[test]
fn a_late_refusal_leaves_time_to_ask_the_server_again() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").awaits_server_here();
    });
    let number = trial.hosts_not_yet();
    trial.shows("tab_7");
    // Nothing happened meanwhile that the app would have looked at the clock for.
    later(1.5);
    trial.host_says(number, Seen::Lost);
    assert!(!trial.is_watched("tab_7"));
    later(1.1);
    trial.tick();
    assert!(trial.is_watched("tab_7"));
}

impl Trial {
    /// A tab of the server's runs here, and the server starts again. Its watch, which is lost with it, and how many tabs
    /// were asked for before.
    fn loses_the_server(&mut self) -> (u64, usize) {
        let number = self.hosts();
        self.opens(Some(AT), "tab_7");
        assert_eq!(self.pages(), 1);
        let asked = calls(&self.runtime, "preview.open").len();
        self.host_says(number, Seen::Lost);
        self.starts_again("two");
        (number, asked)
    }

    fn pages(&self) -> usize {
        self.engine.1.borrow().len()
    }

    /// The last time that the tab was asked for again.
    fn asks_again(&self, asked: usize) -> Option<(u64, Value)> {
        let again = calls(&self.runtime, "preview.open").split_off(asked);
        again.into_iter().rfind(|one| one.1["url"] == AT)
    }

    fn times_asked(&self, asked: usize) -> usize {
        let again = calls(&self.runtime, "preview.open").split_off(asked);
        again.iter().filter(|one| one.1["url"] == AT).count()
    }
}

/// Asked for before the server knows this app again, the tab would be its own browser's for good, and its page here with
/// the sign-ins would go.
#[test]
fn a_lost_tab_is_opened_again_only_when_the_server_knows_this_app() {
    let mut trial = on();
    let (number, asked) = trial.loses_the_server();
    let page = trial.page(0);
    let had = Rc::strong_count(&page);
    assert_eq!(trial.asks_again(asked), None);
    trial.host_says(number, Seen::Open);
    let again = trial.asks_again(asked).expect("asked for");
    assert_ne!(again.1["runtime"], "desktop", "agents work in it again");
    trial.names_one(again, "tab_1");
    assert_eq!(trial.pages(), 1, "no page began anew");
    assert_eq!(Rc::strong_count(&page), had, "it runs on");
}

#[test]
fn a_lost_tab_stays_here_where_the_server_does_not_get_to_know_this_app() {
    let mut trial = on();
    let (_, asked) = trial.loses_the_server();
    let page = trial.page(0);
    let had = Rc::strong_count(&page);
    later(3.1);
    trial.tick();
    let again = trial.asks_again(asked).expect("asked for");
    assert_eq!(again.1["runtime"], "desktop", "as this app's own");
    trial.names_one(again, "tab_1");
    assert_eq!((trial.pages(), Rc::strong_count(&page)), (1, had));
}

/// As [`Trial::loses_the_server`], but nobody has looked at the tab since the app was started: it has no page yet.
fn loses_an_unseen_tab() -> (Trial, u64, usize) {
    let (mut trial, number) = has_an_unseen_tab();
    let asked = calls(&trial.runtime, "preview.open").len();
    trial.host_says(number, Seen::Lost);
    trial.starts_again("two");
    assert_eq!(trial.times_asked(asked), 0);
    (trial, number, asked)
}

fn has_an_unseen_tab() -> (Trial, u64) {
    let mut trial = with(|store| {
        // In the small player over the conversation it would be looked at.
        for (key, value) in [(ON_THIS_COMPUTER, true), (AUTO_SHOW, false)] {
            store.change_device(key, |_| json!(value)).expect("kept");
        }
    });
    let person = json!({"automationOwner": null, "reveal": true});
    trial.agents("opened", "tab_7", &person);
    let number = trial.hosts();
    assert_eq!(trial.pages(), 0);
    (trial, number)
}

/// Its sign-ins are on this computer all the same.
#[test]
fn a_lost_tab_that_nobody_has_looked_at_waits_as_well() {
    let (mut trial, number, asked) = loses_an_unseen_tab();
    trial.host_says(number, Seen::Open);
    let again = trial.asks_again(asked).expect("asked for");
    assert_ne!(again.1["runtime"], "desktop", "agents can work in it");
    assert!(again.1["headless"].is_null());
    later(3.1);
    trial.tick();
    assert_eq!(trial.times_asked(asked), 1);

    let (mut trial, _, asked) = loses_an_unseen_tab();
    later(3.1);
    trial.tick();
    let again = trial.asks_again(asked).expect("asked for");
    assert_eq!(again.1["runtime"], "desktop", "as this app's own");
    trial.tick();
    assert_eq!(trial.times_asked(asked), 1);
}

/// The connection to the app breaks and the server goes on: for a moment it would draw such a tab itself, and then for good.
#[test]
fn a_tab_that_is_first_looked_at_while_the_connection_is_broken_waits_for_the_next() {
    for comes_back in [true, false] {
        let (mut trial, number) = has_an_unseen_tab();
        trial.host_says(number, Seen::Lost);
        trial.runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.open_surface(Surface::Browser("tab_7".into()));
        });
        trial.tick();
        assert!(!trial.is_watched("tab_7"));
        if comes_back {
            trial.host_says(number, Seen::Open);
        }
        later(3.1);
        trial.tick();
        assert_eq!(trial.is_watched("tab_7"), !comes_back);
        assert_eq!(trial.pages(), usize::from(comes_back));
    }
}

/// It is another app's then, as one that was opened while the server had that one.
#[test]
fn a_lost_tab_that_never_was_this_apps_is_the_servers_at_once() {
    let mut trial = on();
    let number = trial.hosts_not_yet();
    trial.host_says(number, Seen::Lost);
    let person = json!({"automationOwner": null, "reveal": true});
    trial.agents("opened", "tab_7", &person);
    let asked = calls(&trial.runtime, "preview.open").len();
    trial.starts_again("two");
    let again = trial.asks_again(asked).expect("asked for");
    assert_eq!(again.1["runtime"], "server");
}

#[test]
fn a_lost_tab_that_is_closed_while_it_waits_is_not_opened_again() {
    let mut trial = on();
    let (number, asked) = trial.loses_the_server();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let shown = main.surface().expect("it is shown").id();
        assert!(shown.starts_with("browser:tab_7"), "{shown}");
        main.close_surface(&shown);
    });
    trial.host_says(number, Seen::Open);
    later(3.1);
    trial.tick();
    assert_eq!(trial.asks_again(asked), None);
    // Unless the person wants it back, which is with its address.
    trial.runtime.update(|app, _| {
        assert!(app.main_mut().expect("main").reopen_tab());
    });
    trial.tick();
    assert!(trial.asks_again(asked).is_some());
}

#[test]
fn a_lost_tab_can_be_duplicated_while_it_waits() {
    let mut trial = on();
    let (number, asked) = trial.loses_the_server();
    let runtime = &mut trial.runtime;
    let shown = runtime.state.main().expect("main").surface();
    let tab = beside::tab(runtime, &shown.expect("it is shown").id()).expect("its tab");
    let (x, y) = runtime.find(&tab).expect("its place");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(runtime);
    let item = { runtime.elements().into_iter() }
        .find(|element| element.accessible_name.as_deref() == Some("Duplicate"))
        .expect("the menu's line");
    let [x, y, w, h] = item.rect;
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    assert_eq!(trial.times_asked(asked), 1);
    let copy = trial.asks_again(asked).expect("asked for");
    assert_eq!(copy.1["runtime"], "desktop", "it runs here");
    // The one that waits is not touched by it.
    trial.host_says(number, Seen::Open);
    later(3.1);
    trial.tick();
    assert_eq!(trial.times_asked(asked), 2);
    let again = trial.asks_again(asked).expect("asked for");
    assert_ne!(again.1["runtime"], "desktop");
}

#[test]
fn a_lost_tab_waits_through_another_restart_and_is_asked_for_once() {
    let mut trial = on();
    let (number, asked) = trial.loses_the_server();
    trial.starts_again("three");
    assert_eq!(trial.asks_again(asked), None);
    trial.host_says(number, Seen::Open);
    later(3.1);
    trial.tick();
    assert_eq!(trial.times_asked(asked), 1);
}

/// The switch is about new tabs: this one has its page here.
#[test]
fn a_lost_tab_stays_here_when_the_setting_is_switched_off_while_it_waits() {
    let mut trial = on();
    let (_, asked) = trial.loses_the_server();
    let setting = talia_native_client::preferences::setting(ON_THIS_COMPUTER).expect("it is there");
    trial
        .runtime
        .update(move |app, _| app.set_setting(setting, json!(false)));
    trial.tick();
    let again = trial.asks_again(asked).expect("asked for");
    assert_eq!(again.1["runtime"], "desktop");
}

#[test]
fn the_page_of_a_lost_tab_outlives_a_new_sign_in_while_it_waits() {
    let mut trial = on();
    trial.loses_the_server();
    let page = trial.page(0);
    let had = Rc::strong_count(&page);
    trial.runtime.update(|app, _| app.replace_scripted());
    assert_eq!(Rc::strong_count(&page), had);
}

impl Trial {
    /// Another connection has the place of the first, as after the app's own server came back at another port. It has the
    /// threads, and the server's settings unless they are late.
    fn signs_in_anew(&mut self) -> Value {
        let main = self.runtime.state.main().expect("main");
        let (view, config) = (main.view.clone(), main.server_config().value().clone());
        let store = Store::new(self.folder.path().join("talia"));
        let engine = self.engine.clone();
        self.runtime.update(move |app, tx| {
            app.replace_scripted();
            let main = app.main_mut().expect("main");
            main.load_preferences(store);
            main.set_web_engine(Some(Rc::new(engine)), None);
            main.show(view, tx);
        });
        self.tick();
        config
    }

    fn has_settings(&mut self, config: Value) {
        self.runtime.update(move |app, _| {
            app.main_mut().expect("main").set_config(&config);
        });
        self.tick();
    }
}

/// The app starts its own server again at another port when the one that ended was not its own, and signs in anew: the new
/// screen has to know of the tabs that were lost before it.
#[test]
fn a_tab_that_a_restart_took_comes_back_after_a_new_sign_in() {
    for knows_first in [true, false] {
        let mut trial = on();
        let number = trial.hosts();
        trial.opens(Some(AT), "tab_7");
        let page = trial.page(0);
        let had = Rc::strong_count(&page);
        trial.host_says(number, Seen::Lost);
        let config = trial.signs_in_anew();
        trial.has_settings(config);
        let number = trial.hosts_not_yet();
        if knows_first {
            trial.host_says(number, Seen::Open);
            trial.lists_nothing("two");
        } else {
            trial.lists_nothing("two");
            assert_eq!(trial.times_asked(0), 0, "it waits");
            trial.host_says(number, Seen::Open);
        }
        assert_eq!(trial.times_asked(0), 1);
        let again = trial.asks_again(0).expect("asked for");
        assert_ne!(again.1["runtime"], "desktop", "agents work in it again");
        trial.names_one(again, "tab_1");
        assert_eq!(trial.pages(), 1, "no page began anew");
        assert_eq!(Rc::strong_count(&page), had, "it runs on");
        later(3.1);
        trial.tick();
        assert_eq!(trial.times_asked(0), 1);
    }
}

/// It was asked for, and the connection was gone before the answer.
#[test]
fn after_a_new_sign_in_a_tab_that_could_not_be_opened_again_keeps_its_page() {
    let mut trial = on();
    let (number, asked) = trial.loses_the_server();
    let page = trial.page(0);
    let had = Rc::strong_count(&page);
    trial.host_says(number, Seen::Open);
    let (call, _) = trial.asks_again(asked).expect("asked for");
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: String::new(),
    };
    trial.runtime.update(move |app, _| {
        app.main_mut().expect("main").heard(Event::Answered {
            number: call,
            answer: Err(refusal),
        });
    });
    let config = trial.signs_in_anew();
    trial.has_settings(config);
    let number = trial.hosts_not_yet();
    trial.host_says(number, Seen::Open);
    trial.lists_nothing("three");
    let again = trial.asks_again(0).expect("asked for");
    trial.names_one(again, "tab_1");
    assert_eq!((trial.pages(), Rc::strong_count(&page)), (1, had));
}

/// An agent works unseen in a tab of another thread: nobody asks for it again after a restart.
#[test]
fn the_page_of_an_unseen_tab_ends_with_the_run_of_its_server() {
    let mut trial = on();
    trial.hosts();
    let snapshot = json!({"tabId": "tab_7", "threadId": "another", "runtime": "server",
        "navStatus": {"_tag": "Loading", "url": AT, "title": ""}, "automationOwner": "agent",
        "reveal": false, "canGoBack": false, "canGoForward": false});
    let event = json!({"type": "opened", "threadId": "another", "tabId": "tab_7", "revision": 1,
        "serverEpoch": "one", "snapshot": snapshot});
    trial.hears(Said::Values(vec![event]));
    assert_eq!(trial.pages(), 1);
    let page = trial.page(0);
    assert!(Rc::strong_count(&page) > 2);
    let config = trial.signs_in_anew();
    trial.has_settings(config);
    trial.lists_nothing("two");
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
}

#[test]
fn after_a_new_sign_in_a_tab_that_nobody_has_looked_at_comes_back_too() {
    let (mut trial, number) = has_an_unseen_tab();
    trial.host_says(number, Seen::Lost);
    let config = trial.signs_in_anew();
    trial.has_settings(config);
    trial.lists_nothing("two");
    assert_eq!(trial.times_asked(0), 0, "it waits");
    let number = trial.hosts_not_yet();
    trial.host_says(number, Seen::Open);
    let again = trial.asks_again(0).expect("asked for");
    assert_ne!(again.1["runtime"], "desktop", "agents can work in it");
    assert!(again.1["headless"].is_null());
}

/// The server did not start again: the tab was closed while the app did not hear it.
#[test]
fn after_a_new_sign_in_a_tab_that_the_same_server_has_no_more_is_gone() {
    let mut trial = on();
    trial.starts_again("one");
    trial.opens(Some(AT), "tab_5");
    let page = trial.page(0);
    let config = trial.signs_in_anew();
    trial.has_settings(config);
    trial.lists_nothing("one");
    assert_eq!(trial.times_asked(0), 0);
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
}

/// Whether the tabs of a server elsewhere may run here is among its settings, which come a moment after its threads. Its own
/// browser would have the tab for good.
#[test]
fn a_new_tab_waits_until_the_servers_settings_are_there() {
    for lets in [true, false] {
        let mut trial = on();
        let mut config = trial.signs_in_anew();
        trial.runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.new_browser_tab(Some(AT.to_owned()));
        });
        trial.tick();
        assert_eq!(trial.times_asked(0), 0);
        config["settings"]["enablePreviewTunnel"] = json!(lets);
        trial.has_settings(config);
        assert_eq!(trial.times_asked(0), 1);
        let asked = trial.asks_again(0).expect("asked for");
        let runs = if lets { "desktop" } else { "server" };
        assert_eq!(asked.1["runtime"], runs);
    }
}

/// As with every press that needs the server: it is told, and does not happen by itself an hour later.
#[test]
fn a_new_tab_does_not_wait_for_ever_for_a_server_that_is_away() {
    let mut trial = on();
    let config = trial.signs_in_anew();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.new_browser_tab(Some(AT.to_owned()));
    });
    trial.tick();
    later(14.0);
    trial.tick();
    assert!(!trial.named("Unable to open browser"));
    later(1.1);
    trial.tick();
    assert!(trial.named("Unable to open browser. Not sent: it took more than 15 seconds."));
    trial.has_settings(config);
    assert_eq!(trial.times_asked(0), 0);
}

/// The server says that its browser has it only a moment after it says that it is there.
#[test]
fn what_a_page_of_the_servers_browser_opens_is_not_loaded_here_as_well() {
    let mut trial = on();
    trial.hosts();
    let person = json!({"headless": true, "automationOwner": null, "reveal": true});
    trial.agents("opened", "tab_7", &person);
    let popup = json!({"openerTabId": "tab_7", "automationOwner": null, "reveal": null});
    trial.agents("opened", "tab_8", &popup);
    assert!(trial.engine.1.borrow().is_empty());
}

/// A tab that the person sends to the server's browser does not come back to this app, which draws
/// the tabs of a server on this computer.
#[test]
fn a_tab_that_is_sent_to_the_servers_browser_stays_there() {
    let mut trial = on();
    trial.hosts();
    assert!(trial.opens(Some(AT), "tab_7")["headless"].is_null());
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").goes_to_the_server(None);
    });
    let (_, asked) = calls(&trial.runtime, "preview.open").pop().expect("asked");
    assert_eq!(
        (&asked["runtime"], &asked["headless"]),
        (&json!("server"), &json!(true))
    );
    assert_eq!(asked["url"], AT);
}

/// By the arrow it is as if nothing had been chosen; by the switch it is chosen.
#[test]
fn the_switch_is_kept_and_the_arrow_forgets_it() {
    let mut trial = usual();
    let setting = talia_native_client::preferences::setting(ON_THIS_COMPUTER).expect("it is there");
    for on in [false, true] {
        trial
            .runtime
            .update(move |app, _| app.set_setting(setting, json!(on)));
        assert_eq!(trial.keeps(ON_THIS_COMPUTER), Some(json!(on)));
    }
    trial.runtime.update(move |app, _| {
        app.main_mut().expect("main").take_back(setting);
    });
    assert_eq!(trial.keeps(ON_THIS_COMPUTER), None);
    assert_eq!(trial.keeps(SETTLED), Some(json!(true)));
}

/// The folder with the profiles is how it is known who had this on before it was the default. That a
/// file's page and an MCP app make none is tested with them (`file_tools/page.rs`, `mcp_frame.rs`).
#[test]
fn a_browsers_tab_is_given_its_folder_of_the_profiles() {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    let store = Store::new(trial.folder.path().join("talia"));
    let page = trial.page(0);
    let Profile::Kept(folder, _) = &page.opened.profile else {
        panic!("a profile that is kept")
    };
    assert!(folder.starts_with(store.browser_folder().join("profiles")));
}
