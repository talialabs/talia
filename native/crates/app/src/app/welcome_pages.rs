//! The pages of the first start after its agents and projects: "Import from T3 Code", where the
//! server found that app on its computer, and Talia Connect, where nobody is signed in. Which one
//! is shown is written down, so that an app that is closed on it goes on there. An import begins
//! when the last page is through: its thread would be covered otherwise.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::app_import::NOT_STARTED;
use super::first_run::Welcome;
use super::notices::Notice;
use super::{App, Main};

/// Where it is written down which page is shown, and of which server.
const KEPT: &str = "talia:first-start-page:v1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    #[default]
    Agents,
    OtherApp,
    Connect,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Kept {
    server: String,
    place: Place,
    imports: bool,
}

impl App {
    fn welcome_mut(&mut self) -> Option<&mut Welcome> {
        self.main_mut()?.first_run.welcome.as_mut()
    }

    fn has_page(&self, place: Place) -> bool {
        match place {
            Place::Agents => true,
            Place::OtherApp => self.main().is_some_and(Main::other_app_is_there),
            Place::Connect => self.may_ask_to_sign_in(),
        }
    }

    /// Shows the next page there is. False after the last one, and for a welcome that was
    /// opened from the settings: it has one page, and writes down no page to come back to. What
    /// came before it is through; `land` is opened at the end.
    pub(super) fn welcome_goes_on(&mut self, land: Option<String>) -> bool {
        let welcome = { self.main() }.and_then(|main| main.first_run.welcome.as_ref());
        let first = welcome.filter(|one| !one.review && !one.reopened);
        let Some(from) = first.map(|one| one.place) else {
            return false;
        };
        let next = { [Place::OtherApp, Place::Connect].into_iter() }
            .find(|next| *next > from && self.has_page(*next));
        let (Some(next), Some(welcome)) = (next, self.welcome_mut()) else {
            return false;
        };
        welcome.goes_to(next, land);
        self.keep_page();
        true
    }

    /// Goes on at the page that was shown when the app was closed.
    pub(super) fn welcome_resumes(&mut self) {
        let Some(kept) = self.kept_page() else {
            return;
        };
        if let Some(welcome) = self.welcome_mut() {
            welcome.goes_to(kept.place, None);
            welcome.imports = kept.imports;
        }
        // T3 Code may be gone since. The last page looks itself whether it is still to be asked.
        if kept.place == Place::OtherApp && !self.has_page(kept.place) {
            self.answer_other_app(false);
        }
    }

    /// "Import" and "Skip for now" on the page of T3 Code. The settings keep the way to it.
    pub fn answer_other_app(&mut self, imports: bool) {
        let Some(welcome) = self
            .welcome_mut()
            .filter(|one| one.place == Place::OtherApp)
        else {
            return;
        };
        welcome.imports = imports;
        if let Some(main) = self.main_mut().filter(|_| !imports) {
            main.first_run.copies_keys = false;
        }
        if !self.welcome_goes_on(None) {
            self.end_first_start();
        }
    }

    /// "Back" on that page, to the agents.
    pub fn leave_other_app_page(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(welcome) = &mut main.first_run.welcome else {
            return;
        };
        if welcome.place != Place::OtherApp {
            return;
        }
        welcome.place = Place::Agents;
        // What was picked is here now.
        if welcome.has_list() {
            main.find_projects();
        }
    }

    /// The last page is through.
    pub(super) fn end_first_start(&mut self) {
        let Some(welcome) = self.close_later_page() else {
            return;
        };
        let there = self.has_page(Place::OtherApp);
        if welcome.imports && there {
            self.import_other_app();
        } else if let Some(main) = self.main_mut() {
            main.first_run.land = welcome.land;
            if welcome.imports {
                let why = "T3 Code is not on this computer any more.";
                main.notify(Notice::info(NOT_STARTED).text(why));
            }
        }
    }

    /// Takes a page after the agents away. It does not come again, and what was chosen on it does
    /// not begin a second time.
    pub(super) fn close_later_page(&mut self) -> Option<Welcome> {
        let main = self.main_mut()?;
        let welcome = main
            .first_run
            .welcome
            .take_if(|one| one.place != Place::Agents)?;
        self.forget_page();
        self.tell_menu_bar();
        Some(welcome)
    }

    fn keep_page(&mut self) {
        let Some(server) = self.this_server() else {
            return;
        };
        let Some(welcome) = self.welcome_mut() else {
            return;
        };
        let kept = json!(Kept {
            server,
            place: welcome.place,
            imports: welcome.imports,
        });
        // One that cannot be written down is not come back to; the settings have both.
        let _ = self.store.change_device(KEPT, |_| kept);
    }

    pub(super) fn kept_page(&self) -> Option<Kept> {
        let server = self.this_server()?;
        let kept = serde_json::from_value::<Kept>(self.store.device().value(KEPT)).ok()?;
        (kept.server == server && kept.place != Place::Agents).then_some(kept)
    }

    pub(super) fn forget_page(&self) {
        if !self.store.device().value(KEPT).is_null() {
            let _ = self.store.change_device(KEPT, |_| Value::Null);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use talia_native_client::Action;
    use talia_native_client::Store;
    use talia_native_client::connect::SignIn;
    use talia_native_client::connection::State as Connection;

    use super::*;
    use crate::app::Server;

    /// On a server that `finds` T3 Code, where nobody is signed in to Talia Connect.
    fn app(home: &Path, finds: bool) -> App {
        let mut app = App::new(Store::in_home(home), || 0);
        crate::settings_scenes::limits(&mut app, true, 46);
        app.machines.current = Some("here".into());
        app.connect.shows(SignIn::Out { why: None });
        let main = app.main_mut().expect("a server is shown");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["appImport"] = json!(finds);
        main.set_config(&config);
        main.view.connection = Connection::Connected { failures: 0 };
        Arc::make_mut(&mut main.view.shell).loaded = true;
        app
    }

    /// The same at the end of the agents and projects of its first start.
    fn past_the_agents(home: &Path) -> App {
        let mut app = app(home, true);
        let main = app.main_mut().expect("a server is shown");
        main.first_run.welcome = Some(Welcome::default());
        assert!(app.welcome_goes_on(None));
        assert_eq!(shown(&app), Some((Place::OtherApp, false)));
        app
    }

    /// The page, and whether the import was chosen.
    fn shown(app: &App) -> Option<(Place, bool)> {
        let welcome = app.main()?.first_run.welcome.as_ref()?;
        Some((welcome.place, welcome.imports))
    }

    /// Whether the thread of the import is there, or the folder that it needs is asked for.
    fn imports(app: &App) -> bool {
        let main = app.main().expect("a server is shown");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scene has no server");
        };
        let folder = |one: &Action| matches!(one, Action::Call { call, .. } if call.method == "projects.ensureScratch");
        main.new_draft().is_some() || actions.iter().any(folder)
    }

    #[test]
    fn a_setup_opened_again_is_one_page_and_does_not_come_back_by_itself() {
        let home = tempfile::tempdir().unwrap();
        let mut again = app(home.path(), true);
        again.open_welcome();
        assert_eq!(shown(&again), Some((Place::Agents, false)));
        again.start_welcome();
        assert_eq!(shown(&again), None);
        assert!(again.kept_page().is_none());
    }

    #[test]
    fn an_app_that_is_closed_goes_on_at_its_page_and_only_once() {
        let home = tempfile::tempdir().unwrap();
        past_the_agents(home.path()).answer_other_app(true);

        let mut again = app(home.path(), true);
        again.tend_welcome();
        assert_eq!(shown(&again), Some((Place::Connect, true)));
        assert!(!imports(&again));
        again.leave_welcome_question();
        assert_eq!(shown(&again), None);
        assert!(imports(&again));

        // Nor does the import begin a second time.
        let mut last = app(home.path(), true);
        last.tend_welcome();
        assert_eq!(shown(&last), None);
        assert!(last.kept_page().is_none() && !imports(&last));
    }

    /// It would be offered, or begin, once more at the next start.
    #[test]
    fn an_import_from_the_settings_leaves_no_page_behind() {
        let home = tempfile::tempdir().unwrap();
        past_the_agents(home.path()).answer_other_app(true);
        // The settings were opened before the page came back.
        let mut again = app(home.path(), true);
        again.import_projects();
        again.import_other_app();
        assert!(imports(&again));
        assert!(again.kept_page().is_none());

        // Back at the agents, and from there to the settings.
        let home = tempfile::tempdir().unwrap();
        let mut back = past_the_agents(home.path());
        back.leave_other_app_page();
        assert_eq!(shown(&back), Some((Place::Agents, false)));
        assert!(back.kept_page().is_some());
        back.import_other_app();
        assert!(back.kept_page().is_none());
    }

    /// Somebody went back to the agents, and closed the app while their projects were imported.
    #[test]
    fn projects_that_did_not_all_come_are_offered_before_the_page() {
        let home = tempfile::tempdir().unwrap();
        let mut one = past_the_agents(home.path());
        one.keep_welcomed();
        one.leave_other_app_page();
        let welcome = one.welcome_mut().expect("the agents");
        welcome.started = true;
        one.keep_import();
        let mut again = app(home.path(), true);
        again.tend_welcome();
        assert_eq!(shown(&again), Some((Place::Agents, false)));
    }

    #[test]
    fn a_page_is_kept_for_its_server_alone() {
        let home = tempfile::tempdir().unwrap();
        drop(past_the_agents(home.path()));
        let mut other = app(home.path(), true);
        other.machines.current = Some("another".into());
        assert!(other.kept_page().is_none());
        other.tend_welcome();
        assert_eq!(shown(&other), None);
    }

    #[test]
    fn a_t3_code_that_is_gone_is_passed_over() {
        let home = tempfile::tempdir().unwrap();
        drop(past_the_agents(home.path()));
        let mut again = app(home.path(), false);
        again.tend_welcome();
        assert_eq!(shown(&again), Some((Place::Connect, false)));
    }

    #[test]
    fn nobody_has_to_sign_in() {
        let home = tempfile::tempdir().unwrap();
        let mut app = past_the_agents(home.path());
        app.answer_other_app(false);
        assert_eq!(shown(&app), Some((Place::Connect, false)));
        let why = Some("This account cannot use Talia Connect.".to_owned());
        app.connect.shows(SignIn::Out { why });
        app.leave_welcome_question();
        assert_eq!(shown(&app), None);

        // Nor is anybody asked where the policy forbids it.
        let home = tempfile::tempdir().unwrap();
        let mut app = past_the_agents(home.path());
        let main = app.main_mut().expect("a server is shown");
        let mut config = main.server_config().value().clone();
        config["managedPolicy"] = json!({"limits": {"connect": false}});
        main.set_config(&config);
        app.answer_other_app(false);
        assert_eq!(shown(&app), None);

        // Whoever is signed in is not asked.
        let home = tempfile::tempdir().unwrap();
        let mut app = past_the_agents(home.path());
        app.connect.shows(SignIn::In {
            id: "1".into(),
            user: None,
            identity: None,
        });
        app.answer_other_app(false);
        assert_eq!(shown(&app), None);
    }
}
