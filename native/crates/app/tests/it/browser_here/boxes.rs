//! A computer whose web engine has no sandbox for a page: no website runs there, and the person hears why.

use std::rc::Rc;

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::web_engine::tab::{Tabs, Unfit};
use talia_native_client::{Action, Event};

use super::{Lost, Said, Server, Surface, Trial, calls, on, place};
use crate::{enter, settle};

const AT: &str = "https://a.example/";
const WHY: &str = "It needs bubblewrap. Install that, then check again.";
const RUN: &str = "sudo make-a-sandbox";

impl Trial {
    fn is(&mut self, tabs: Tabs) {
        self.engine.5.borrow_mut().0 = Some(tabs);
        self.tick();
    }

    fn cannot(&mut self) {
        self.is(Tabs::Not(Unfit {
            why: WHY.to_owned(),
            command: Some(RUN.to_owned()),
            is_boxless: true,
        }));
    }

    fn asks_for(&mut self, url: &str) {
        let url = Some(url.to_owned());
        self.runtime.update(move |app, _| {
            app.main_mut().expect("main").new_browser_tab(url);
        });
        settle(&mut self.runtime);
    }

    fn runs(&self) -> usize {
        self.engine.1.borrow().len()
    }

    fn settings(&mut self) {
        self.runtime.update(|app, _| {
            app.main_mut().expect("main").open_settings(Page::Browser);
        });
        settle(&mut self.runtime);
    }
}

fn asked(runtime: &Runtime<App>) -> usize {
    calls(runtime, "preview.open").len()
}

#[test]
fn a_tab_waits_until_it_is_known_where_it_opens() {
    let mut trial = on();
    trial.engine.5.take();
    trial.is(Tabs::Untried);
    assert_eq!(
        trial.engine.5.borrow().1,
        1,
        "it is tried once it is needed"
    );
    let before = asked(&trial.runtime);
    trial.asks_for(AT);
    assert_eq!(asked(&trial.runtime), before);
    trial.is(Tabs::Run);
    assert_eq!(asked(&trial.runtime), before + 1);
    assert_eq!(trial.names("tab_5")["runtime"], "desktop");
    assert_eq!(trial.page(0).opened.address, AT);
}

#[test]
fn with_the_setting_off_nothing_is_tried() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("browserOnThisComputer", json!(false));
    });
    trial.is(Tabs::Untried);
    trial.asks_for(AT);
    assert_eq!(trial.names("tab_5")["runtime"], "server");
    assert_eq!((trial.engine.5.borrow().1, trial.runs()), (0, 0));
}

#[test]
fn without_a_sandbox_tabs_open_in_the_servers_browser_and_it_is_said_once() {
    let mut trial = on();
    trial.is(Tabs::Trying);
    trial.asks_for(AT);
    trial.cannot();
    assert_eq!(trial.names("tab_5")["runtime"], "server");
    assert_eq!(trial.runs(), 0);
    let title = "New tabs open in the server's browser";
    assert!(trial.named(title) && trial.named(WHY));
    // Once, also over a start of the app: it is kept.
    let kept = trial.runtime.state.main().expect("main").device();
    let told = kept.value("browserOnThisComputerTold");
    let told = told.as_str().expect("words");
    assert!(
        told.starts_with("Websites run on this computer only inside a sandbox")
            && told.ends_with(WHY)
    );
    trial.runtime.click("notice-1/close");
    crate::later(1.0);
    trial.tick();
    assert!(!trial.named(title));
    let next = trial.opens(Some("https://b.example/"), "tab_6");
    assert_eq!(next["runtime"], "server");
    assert!(!trial.named(title));

    // Beside the setting it stays, with what to do.
    trial.settings();
    assert!(trial.named(WHY) && trial.named(RUN) && trial.named("Copy command"));
    // The row is near the end of the page.
    trial.runtime.wheel(800.0, 450.0, -2000.0);
    settle(&mut trial.runtime);
    trial.runtime.click("browser-check-again");
    settle(&mut trial.runtime);
    assert_eq!(trial.engine.5.borrow().1, 1);
    assert!(trial.named("Checking") && !trial.named(WHY));
    trial.is(Tabs::Run);
    assert!(!trial.named("Checking") && !trial.named(WHY));
}

#[test]
fn a_tab_from_before_says_why_it_does_not_run() {
    let mut trial = on();
    trial.asks_for(AT);
    trial.is(Tabs::Trying);
    trial.names("tab_5");
    // Nothing false is said while it waits.
    assert!(trial.runs() == 0 && !trial.named("on the server's computer"));
    trial.cannot();
    assert!(trial.named("This page can't run on this computer.") && trial.named(RUN));
    assert_eq!(trial.runs(), 0);
    // "Refresh" tries it too.
    trial.runtime.click("browser:Refresh");
    settle(&mut trial.runtime);
    assert_eq!(trial.engine.5.borrow().1, 1);
    trial.cannot();
    trial.runtime.click("browser-check-again");
    trial.is(Tabs::Run);
    assert_eq!(trial.runs(), 1);
    assert_eq!(trial.page(0).opened.address, AT);
}

impl Trial {
    /// The line came back to the same run of the server, which lists the tab as it knows it.
    fn comes_back_to(&mut self, url: &str) {
        self.hears(Said::Again);
        let lists = calls(&self.runtime, "preview.list");
        let (number, asked) = lists.into_iter().next_back().expect("a list");
        let answer = Ok(json!({"serverEpoch": "one", "revision": 9, "sessions": [{
            "tabId": "tab_5", "threadId": asked["threadId"], "runtime": "desktop",
            "navStatus": {"_tag": "Success", "url": url, "title": "A lamp"},
            "canGoBack": false, "canGoForward": false}]}));
        self.runtime.update(move |app, _| {
            let main = app.main_mut().expect("main");
            main.heard(Event::Answered { number, answer });
        });
        crate::later(1.0);
        self.tick();
    }
}

#[test]
fn an_agents_tab_goes_on_while_a_failed_sandbox_is_tried_again() {
    let mut trial = on();
    trial.is(Tabs::Run);
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    let page = trial.page(0);
    let runs = Rc::strong_count(&page);
    // Another page's sandbox failed, which has it tried anew.
    trial.is(Tabs::Untried);
    trial.is(Tabs::Trying);
    trial.is(Tabs::Run);
    assert_eq!((Rc::strong_count(&page), trial.runs()), (runs, 1));
    trial.agents("resized", "tab_7", &json!({}));
    assert_eq!(trial.runs(), 1, "the server still has it here");
    // Where there is none any more the server goes on with it, in its own browser.
    trial.is(Tabs::Trying);
    trial.cannot();
    assert_eq!(Rc::strong_count(&page), 2, "the engine's list and this");
}

/// The server goes on taking this app for the one that draws its tabs, but nothing new runs before it is known that it can.
#[test]
fn a_tab_that_an_agent_opens_while_the_sandbox_is_tried_again_waits_for_the_answer() {
    for works in [true, false] {
        let mut trial = on();
        trial.is(Tabs::Run);
        trial.hosts();
        trial.is(Tabs::Untried);
        trial.agents("opened", "tab_7", &json!({}));
        assert_eq!(trial.runs(), 0);
        trial.is(Tabs::Trying);
        trial.agents("resized", "tab_7", &json!({}));
        assert_eq!(trial.runs(), 0);
        if works {
            trial.is(Tabs::Run);
        } else {
            trial.cannot();
        }
        assert_eq!(trial.runs(), usize::from(works));
    }
}

#[test]
fn a_page_that_runs_is_not_covered_when_new_ones_have_no_sandbox() {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    trial.is(Tabs::Untried);
    trial.is(Tabs::Trying);
    trial.cannot();
    assert!(!trial.named("This page can't run on this computer."));
    assert_eq!(trial.runs(), 1);
    // Once it stopped by itself that is what there is to say.
    *trial.page(0).ends.borrow_mut() = Some(Lost::Page("It ended.".to_owned()));
    trial.tick();
    assert!(trial.named("This page can't run on this computer."));
}

#[test]
fn a_tab_that_can_not_run_keeps_its_address_over_a_new_connection() {
    let mut trial = on();
    trial.asks_for(AT);
    trial.is(Tabs::Trying);
    trial.names("tab_5");
    trial.cannot();
    trial.comes_back_to(AT);
    assert!(trial.named("This page can't run on this computer.") && trial.named(RUN));
    let told = trial.told();
    assert!(!told.is_empty());
    assert!(
        told.iter().all(|one| one["navStatus"]["url"] == AT),
        "{told:?}"
    );
    trial.runtime.click("browser-check-again");
    trial.is(Tabs::Run);
    assert_eq!(trial.page(0).opened.address, AT);
}

#[test]
fn a_tab_keeps_its_address_where_the_engine_does_not_start() {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    *trial.page(0).ends.borrow_mut() = Some(Lost::Engine("No WebKitGTK.".to_owned()));
    trial.tick();
    // Another tab in front, then this one again.
    trial.opens(None, "tab_6");
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_5".to_owned()));
    });
    trial.tick();
    let before = trial.told().len();
    trial.comes_back_to(AT);
    assert!(trial.named("No WebKitGTK."));
    let told = trial.told().split_off(before);
    assert!(!told.is_empty());
    assert!(
        told.iter().all(|one| one["navStatus"]["url"] == AT),
        "{told:?}"
    );
    // What is typed there is answered too.
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "b.example");
    settle(&mut trial.runtime);
    assert!(trial.named("No WebKitGTK."));
    let main = trial.runtime.state.main().expect("main");
    assert_eq!(*main.page.address.text, *"https://b.example/");
}

#[test]
fn the_first_address_of_an_empty_tab_is_kept_when_the_engine_does_not_start() {
    let mut trial = on();
    trial.opens(None, "tab_5");
    trial.engine.6.set(true);
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "b.example");
    settle(&mut trial.runtime);
    assert!(trial.named("It does not start."));
    let main = trial.runtime.state.main().expect("main");
    assert_eq!(*main.page.address.text, *"https://b.example/");
}

#[test]
fn a_tab_that_loads_does_not_go_on_loading_without_an_engine() {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    assert!(trial.named("Stop"));
    *trial.page(0).ends.borrow_mut() = Some(Lost::Engine("No WebKitGTK.".to_owned()));
    trial.tick();
    assert!(trial.named("No WebKitGTK.") && !trial.named("Stop"));
}

#[test]
fn an_agents_tab_goes_back_to_the_server_when_the_engine_is_gone() {
    let mut trial = on();
    trial.hosts();
    trial.agents("opened", "tab_7", &json!({}));
    trial.runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::Browser("tab_7".into()));
    });
    trial.tick();
    trial.says(0, vec![place(1, AT, "A lamp")]);
    *trial.page(0).ends.borrow_mut() = Some(Lost::Engine("No WebKitGTK.".to_owned()));
    trial.tick();
    trial.tick();
    assert!(!trial.named("No WebKitGTK."));
    let main = trial.runtime.state.main().expect("main");
    let live = main.page.live.as_ref();
    assert!(live.is_some_and(|live| live.tab == "tab_7" && !live.here));
    assert_eq!(trial.engine.1.borrow().len(), 1);
}

/// With the server on this computer the person's new tabs are the server's too.
#[test]
fn a_servers_tab_that_can_not_start_goes_back_with_its_address() {
    let mut trial = on();
    trial.hosts();
    trial.engine.6.set(true);
    let asked = trial.opens(Some(AT), "tab_7");
    assert_eq!(asked["runtime"], "server");
    trial.tick();
    trial.tick();
    let main = trial.runtime.state.main().expect("main");
    let live = main.page.live.as_ref();
    assert!(live.is_some_and(|live| live.tab == "tab_7" && !live.here));
    assert_eq!(*main.page.address.text, *AT);
    assert!(!trial.named("It does not start."));
    assert!(trial.engine.1.borrow().is_empty());
}

#[test]
fn a_tab_keeps_its_address_on_a_computer_without_an_engine() {
    let mut trial = on();
    trial.asks_for(AT);
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").set_web_engine(None, None);
    });
    trial.names("tab_5");
    trial.comes_back_to(AT);
    assert!(trial.named("This computer has no web engine that talia can use."));
    let told = trial.told();
    assert!(!told.is_empty() && told.iter().all(|one| one["navStatus"]["url"] == AT));
}

#[test]
fn an_address_typed_in_an_empty_tab_that_can_not_run_is_answered() {
    let mut trial = on();
    trial.runtime.update(|app, _| {
        app.main_mut().expect("main").new_browser_tab(None);
    });
    trial.is(Tabs::Trying);
    trial.names("tab_5");
    trial.cannot();
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "a.example");
    settle(&mut trial.runtime);
    assert!(trial.named("This page can't run on this computer.") && trial.named(RUN));
    trial.runtime.click("browser-check-again");
    trial.is(Tabs::Run);
    assert_eq!(trial.page(0).opened.address, AT);
}

#[test]
fn a_new_address_does_not_have_the_title_of_the_page_before() {
    let mut trial = on();
    trial.opens(Some(AT), "tab_5");
    trial.says(0, vec![place(2, AT, "A lamp")]);
    *trial.page(0).ends.borrow_mut() = Some(Lost::Page("It ended.".to_owned()));
    trial.cannot();
    trial.runtime.click("browser-address");
    enter(&mut trial.runtime, "b.example");
    settle(&mut trial.runtime);
    crate::later(1.0);
    trial.tick();
    assert_eq!(
        trial.told().pop().expect("told")["navStatus"],
        json!({"_tag": "Success", "url": "https://b.example/", "title": ""})
    );
}

#[test]
fn a_tab_that_waits_starts_also_when_its_server_did_so_meanwhile() {
    let mut trial = on();
    trial.asks_for(AT);
    trial.is(Tabs::Trying);
    trial.names("tab_5");
    trial.starts_again("two");
    // The answer comes before the server has given the tab its new name.
    trial.is(Tabs::Run);
    assert_eq!(trial.runs(), 0);
    trial.names("tab_1");
    assert_eq!(trial.runs(), 1);
    assert_eq!(trial.page(0).opened.address, AT);
}

#[test]
fn an_agents_tab_does_not_come_before_there_is_a_sandbox() {
    let mut trial = on();
    trial.is(Tabs::Trying);
    let folder = trial.folder.path().to_owned();
    trial.runtime.update(move |app, _| {
        app.main_mut().expect("main").note_server_here(Some(folder));
    });
    trial.tick();
    let hosts = |trial: &Trial| {
        let main = trial.runtime.state.main().expect("main");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        actions.iter().any(|one| matches!(one, Action::Host { .. }))
    };
    assert!(!hosts(&trial));
    trial.cannot();
    assert!(!hosts(&trial));
    trial.is(Tabs::Run);
    assert!(hosts(&trial));
}
