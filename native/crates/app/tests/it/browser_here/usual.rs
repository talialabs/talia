//! Where new tabs open for somebody who has chosen nothing.

use talia_native_client::browser_settings::{ON_THIS_COMPUTER, SETTLED, starts_on};

use super::*;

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
