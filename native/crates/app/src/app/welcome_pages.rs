//! The pages of the first start after its agents and projects: "Import from T3 Code", where the
//! server found that app on its computer, and Talia Connect, where nobody is signed in. Which one
//! is shown is written down, so that an app that is closed on it goes on there. An import begins
//! when the last page is through: its thread would be covered otherwise.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::first_run::Welcome;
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

    /// Shows the next page there is. False after the last one, and for the welcome that was
    /// opened from the settings. What came before it is through; `land` is opened at the end.
    pub(super) fn welcome_goes_on(&mut self, land: Option<String>) -> bool {
        let welcome = { self.main() }.and_then(|main| main.first_run.welcome.as_ref());
        let Some(from) = welcome.filter(|one| !one.review).map(|one| one.place) else {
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
        // T3 Code may be gone since that was pressed.
        if welcome.imports && self.has_page(Place::OtherApp) {
            self.import_other_app();
        } else if let Some(main) = self.main_mut() {
            main.first_run.land = welcome.land;
        }
    }

    /// Takes a page after the agents away. It does not come again, and what was chosen on it does
    /// not begin a second time.
    pub(super) fn close_later_page(&mut self) -> Option<Welcome> {
        let main = self.main_mut()?;
        let welcome = main.first_run.welcome.take_if(|one| one.place != Place::Agents)?;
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
