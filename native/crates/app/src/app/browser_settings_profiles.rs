//! The browser's profiles on the settings page: made, named, chosen, cleared and removed.

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::browser_settings::profiles::{self, DEFAULT, PROFILES};
use talia_native_client::client::NOT_REACHED;
use talia_native_client::connection::State as Connection;

use super::Main;
use super::settings::Page;
use crate::app::notices::Notice;

/// A second press sooner than this is the first one's double click.
const DOUBLE_CLICK: f64 = 0.4;

#[derive(Default)]
pub struct State {
    /// What the name fields hold, by profile, with whether it was typed and not yet kept.
    names: HashMap<String, (TextEdit, bool)>,
    asking: Option<Asking>,
    /// The removals that are not answered yet.
    removing: Vec<String>,
    /// The list of profiles stands open under "Browser" in the new tab.
    pub listed: bool,
}

/// What is asked before a profile's data is deleted.
#[derive(Clone, Debug)]
pub struct Asking {
    pub id: String,
    pub name: String,
    /// The profile goes too.
    pub remove: bool,
    /// Why the last try did not do it.
    pub error: Option<String>,
    /// When the question came up.
    shown: Option<f64>,
}

impl Main {
    /// Whether the server can delete a profile's data now.
    #[must_use]
    pub fn clears_profiles(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. }) && self.browser_supported()
    }

    #[must_use]
    pub fn profile_name_field(&self, id: &str) -> Option<&TextEdit> {
        let names = &self.browser_settings.profiles.names;
        names.get(id).map(|(edit, _)| edit)
    }

    pub(crate) fn profile_name_field_mut(&mut self, id: &str) -> &mut TextEdit {
        let names = &mut self.browser_settings.profiles.names;
        &mut names.entry(id.to_owned()).or_default().0
    }

    pub fn profile_name_typed(&mut self, id: &str) {
        if let Some(draft) = self.browser_settings.profiles.names.get_mut(id) {
            draft.1 = true;
        }
    }

    pub fn commit_profile_name(&mut self, id: &str) {
        let names = &mut self.browser_settings.profiles.names;
        let Some((edit, dirty)) = names.get_mut(id) else {
            return;
        };
        if !std::mem::take(dirty) {
            return;
        }
        let typed = edit.text.to_string();
        if let Some(list) = profiles::renamed(self.device(), id, &typed) {
            self.keep_preference(PROFILES, list);
        }
        self.sync_profile_names();
    }

    pub(super) fn commit_profile_names(&mut self) {
        let ids: Vec<String> = self
            .browser_settings
            .profiles
            .names
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.commit_profile_name(&id);
        }
    }

    /// Drops what was typed. False when nothing was.
    pub fn revert_profile_name(&mut self, id: &str) -> bool {
        let names = &mut self.browser_settings.profiles.names;
        let dirty = names
            .get_mut(id)
            .is_some_and(|one| std::mem::take(&mut one.1));
        self.sync_profile_names();
        dirty
    }

    pub(super) fn sync_profile_names(&mut self) {
        let all = profiles::all(self.device());
        let names = &mut self.browser_settings.profiles.names;
        names.retain(|id, _| all.iter().any(|one| one.id == *id));
        for one in all.into_iter().filter(|one| !one.built_in()) {
            let (edit, dirty) = names.entry(one.id).or_default();
            if !*dirty && *edit.text != *one.name {
                edit.replace_text(one.name);
            }
        }
    }

    pub fn new_profile(&mut self) {
        let id = self.new_id("profile");
        if let Some(list) = profiles::created(self.device(), &id, "New profile") {
            self.keep_preference(PROFILES, list);
        }
    }

    pub fn make_default_profile(&mut self, id: &str) {
        self.keep_preference(DEFAULT, id.into());
    }

    #[must_use]
    pub fn profile_question(&self) -> Option<&Asking> {
        self.browser_settings.profiles.asking.as_ref()
    }

    #[must_use]
    pub fn removing_profile(&self, id: &str) -> bool {
        { self.browser_settings.profiles.removing.iter() }.any(|one| one == id)
    }

    /// Asks before a profile's data goes, and with `remove` the profile.
    pub fn ask_about_profile(&mut self, id: &str, remove: bool) {
        self.commit_profile_names();
        let all = profiles::all(self.device());
        let Some(profile) = all.into_iter().find(|one| one.id == id) else {
            return;
        };
        if remove && profile.built_in() {
            return;
        }
        self.browser_settings.profiles.asking = Some(Asking {
            id: profile.id,
            name: profile.name,
            remove,
            error: None,
            shown: None,
        });
    }

    pub fn profile_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.browser_settings.profiles.asking {
            asking.shown.get_or_insert(clock);
        }
    }

    /// Whether a button of the question answers: not until a double click would be over.
    #[must_use]
    pub fn takes_profile_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.profile_question().and_then(|asking| asking.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    pub fn leave_profile_question(&mut self) {
        self.browser_settings.profiles.asking = None;
    }

    /// The question was answered with yes.
    pub fn clear_profile_confirmed(&mut self) {
        let Some(asking) = self.browser_settings.profiles.asking.clone() else {
            return;
        };
        if !self.clears_profiles() || self.removing_profile(&asking.id) {
            return;
        }
        let call = profiles::clear(&asking.id);
        if asking.remove {
            // The question stays until the data is gone: a profile is not taken off the list
            // while the server may still hold its sign-ins.
            self.browser_settings
                .profiles
                .removing
                .push(asking.id.clone());
            if let Some(open) = &mut self.browser_settings.profiles.asking {
                open.error = None;
            }
        } else {
            self.browser_settings.profiles.asking = None;
        }
        self.call(call, move |main, answer| {
            main.browser_settings
                .profiles
                .removing
                .retain(|one| *one != asking.id);
            match answer {
                Ok(_) if asking.remove => main.drop_profile(&asking.id),
                Ok(_) => {
                    let title = format!("Cleared {}'s cookies and cache", asking.name);
                    main.notify(Notice::success(title));
                }
                Err(refusal) => {
                    let unknown = refusal.tag == NOT_REACHED && !refusal.never_sent();
                    let title = if unknown {
                        "No answer came; it may have been done".to_owned()
                    } else if asking.remove {
                        "Profile data could not be deleted. Try again.".to_owned()
                    } else {
                        format!("Could not clear {}'s data", asking.name)
                    };
                    // Said in the question where it is still to be seen, else as a notice.
                    let shown = main.settings_page() == Some(Page::Browser);
                    let open = main.browser_settings.profiles.asking.as_mut();
                    match open.filter(|open| asking.remove && open.id == asking.id && shown) {
                        Some(open) => open.error = Some(title),
                        None => {
                            main.notify(Notice::error(title));
                        }
                    }
                }
            }
        });
    }

    /// The data is gone: the profile leaves the list.
    fn drop_profile(&mut self, id: &str) {
        let list = profiles::without(self.device(), id);
        if self.device().value(DEFAULT) == id {
            self.keep_preference(DEFAULT, serde_json::Value::Null);
        }
        self.keep_preference(PROFILES, list);
        let asked = self.profile_question();
        if asked.is_some_and(|asking| asking.remove && asking.id == id) {
            self.leave_profile_question();
        }
    }
}
