//! The browser's profiles on the settings page: made, named, chosen, cleared and removed.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::browser_import::Reason;
use talia_native_client::browser_settings::profiles::{self, DEFAULT, PROFILES};
use talia_native_client::client::NOT_REACHED;
use talia_native_client::connection::State as Connection;
use talia_native_client::preferences::Device;

use super::settings::Page;
use super::{App, Main};
use crate::app::notices::Notice;

/// A second press sooner than this is the first one's double click.
const DOUBLE_CLICK: f64 = 0.4;

/// A server by its environment, which tells two of one name apart, and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub name: String,
}

/// The servers besides the one that is shown: those that are asked, and those that cannot be.
#[derive(Default)]
struct Others {
    also: Vec<Named>,
    unreached: Vec<Named>,
}

/// What one server said of deleting a profile's data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Deleted,
    Refused,
    /// No answer: it may have been done.
    Unknown,
}

type Said = Rc<RefCell<Vec<(String, Outcome)>>>;

/// A server's answer that is waited for. One that is dropped unheard, with the screen of a server
/// that was paired again or removed, counts as no answer.
struct Reply {
    said: Said,
    server: Option<String>,
}

impl Reply {
    fn say(mut self, outcome: Outcome) {
        if let Some(server) = self.server.take() {
            self.said.borrow_mut().push((server, outcome));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            self.said.borrow_mut().push((server, Outcome::Unknown));
        }
    }
}

/// A profile's data being deleted on every server that is reached.
pub struct Deletion {
    id: String,
    name: String,
    remove: bool,
    asked: usize,
    unreached: Vec<String>,
    said: Said,
}

#[derive(Default)]
pub struct State {
    /// What the name fields hold, by profile, with whether it was typed and not yet kept.
    names: HashMap<String, (TextEdit, bool)>,
    asking: Option<Asking>,
    /// The profiles whose data the servers have not all answered for.
    removing: Vec<String>,
    /// The list of profiles stands open under "Browser" in the new tab.
    pub listed: bool,
}

impl State {
    pub(super) fn typed(&self) -> bool {
        self.names.values().any(|(_, dirty)| *dirty)
    }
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
    /// The servers that are not reached now: their data stays.
    pub unreached: Vec<Named>,
    /// The other servers whose data goes too.
    pub also: Vec<Named>,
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
        self.change_profiles(|device| profiles::renamed(device, id, &typed));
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
        self.change_profiles(|device| profiles::created(device, &id, "New profile"));
    }

    /// Lists a profile that cookies were imported into, and gives its name.
    ///
    /// # Errors
    /// When there are too many by now, or the list cannot be kept. Then it is as it was.
    pub(super) fn adds_imported(&mut self, id: &str, name: &str) -> Result<String, Reason> {
        let before = self.device().value(PROFILES);
        let mut is_full = false;
        let kept = self.change_profiles(|device| {
            let list = profiles::created(device, id, name);
            is_full = list.is_none();
            list
        });
        if is_full {
            return Err(Reason::ProfileLimitReached);
        }
        if !kept {
            self.set_unkept(PROFILES, before);
            return Err(Reason::ProfileNotSaved);
        }
        self.sync_profile_names();
        let all = profiles::all(self.device());
        let made = all.into_iter().find(|one| one.id == id);
        made.map(|one| one.name).ok_or(Reason::ProfileNotSaved)
    }

    /// Changes the list of profiles as the file has it now. False when that could not be kept.
    fn change_profiles(&mut self, change: impl FnOnce(&Device) -> Option<Value>) -> bool {
        self.change_preference(PROFILES, |kept| {
            let mut device = Device::default();
            device.set(PROFILES, kept.clone());
            change(&device).unwrap_or(kept)
        })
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
    fn ask_about_profile(&mut self, id: &str, remove: bool, others: Others) {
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
            unreached: others.unreached,
            also: others.also,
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

    /// The profile's data is gone: it leaves the list, as the file has it now.
    fn drop_profile(&mut self, id: &str) {
        self.change_preference(DEFAULT, |kept| if kept == id { Value::Null } else { kept });
        self.change_profiles(|device| Some(profiles::without(device, id)));
    }
}

/// Whether a server's screen can be asked to delete a profile's data: none when the server has no
/// browser, so has no such data; false when it cannot be known or reached now.
fn takes_clearing(main: &Main) -> Option<bool> {
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    let known = main.server_config().value()["environment"].is_object();
    if connected && known {
        main.browser_supported().then_some(true)
    } else {
        Some(false)
    }
}

impl App {
    fn other_servers(&mut self) -> Others {
        self.read_machines();
        let current = self.machines.current.clone().unwrap_or_default();
        let mut others = Others::default();
        for (id, main) in self.machines.every_parked_by_id() {
            let named = Named {
                id: id.to_owned(),
                name: self.machine_name(id, main),
            };
            match takes_clearing(main) {
                Some(true) => others.also.push(named),
                Some(false) => others.unreached.push(named),
                None => {}
            }
        }
        // Those that have no screen were never reached.
        let has_screen = |id: &str| id == current || self.machines.parked(id).is_some();
        let never = self.machines.known.iter();
        let never = never.filter(|one| !has_screen(&one.environment_id));
        others.unreached.extend(never.map(|one| Named {
            id: one.environment_id.clone(),
            name: one.label.clone(),
        }));
        others
    }

    pub fn ask_about_profile(&mut self, id: &str, remove: bool) {
        // Cookies may be on their way into it.
        if self.browser_import.is_importing() {
            return;
        }
        let others = self.other_servers();
        if let Some(main) = self.main_mut() {
            main.ask_about_profile(id, remove, others);
        }
    }

    /// The question was answered with yes: every server that is reached deletes the data.
    pub fn clear_profile_confirmed(&mut self, clock: f64) {
        if self.browser_import.is_importing() {
            return;
        }
        let others = self.other_servers();
        let known: Vec<String> = { self.machines.known.iter() }
            .map(|one| one.environment_id.clone())
            .collect();
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(asking) = main.browser_settings.profiles.asking.as_mut() else {
            return;
        };
        // A server that was lost or found since the question came up is named first.
        let new = |now: &[Named], said: &[Named]| {
            now.iter()
                .any(|one| !said.iter().any(|was| was.id == one.id))
        };
        if new(&others.unreached, &asking.unreached) || new(&others.also, &asking.also) {
            asking.unreached = others.unreached;
            asking.also = others.also;
            asking.shown = Some(clock);
            return;
        }
        let asking = asking.clone();
        let unreached: Vec<String> = others.unreached.into_iter().map(|one| one.name).collect();
        if !main.clears_profiles() || main.removing_profile(&asking.id) {
            return;
        }
        if asking.remove {
            // The question stays until the data is gone: a profile is not taken off the list
            // while a server may still hold its sign-ins.
            if let Some(open) = &mut main.browser_settings.profiles.asking {
                open.error = None;
            }
        } else {
            main.leave_profile_question();
        }
        // This computer keeps some of it too, for every server's browser of its own.
        main.clear_profile_here(&known, &asking.id);
        let said = Said::default();
        let mut asked = 0;
        let current = self.machines.current.clone().unwrap_or_default();
        let shown = self.main().map(|main| self.machine_name(&current, main));
        let others: Vec<String> = (self.machines.every_parked_by_id())
            .map(|(id, main)| self.machine_name(id, main))
            .collect();
        let shown = shown.zip(match &mut self.screen {
            super::Screen::Main(main) => Some(&mut **main),
            super::Screen::Pairing(_) => None,
        });
        let others = others.into_iter().zip(self.machines.every_parked());
        for (name, main) in shown.into_iter().chain(others) {
            main.browser_settings
                .profiles
                .removing
                .push(asking.id.clone());
            if takes_clearing(main) != Some(true) {
                continue;
            }
            asked += 1;
            let reply = Reply {
                said: said.clone(),
                server: Some(name),
            };
            main.call(profiles::clear(&asking.id), move |_, answer| {
                reply.say(match answer {
                    Ok(_) => Outcome::Deleted,
                    Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                        Outcome::Unknown
                    }
                    Err(_) => Outcome::Refused,
                });
            });
        }
        self.profile_deletions.push(Deletion {
            id: asking.id,
            name: asking.name,
            remove: asking.remove,
            asked,
            unreached,
            said,
        });
    }

    /// Acts on the deletions that every server has answered. True when there was one.
    pub(super) fn settle_profile_deletions(&mut self) -> bool {
        // On the pairing screen there is nowhere to say it: it waits.
        if self.main().is_none() {
            return false;
        }
        let answered = |one: &Deletion| one.said.borrow().len() >= one.asked;
        let (done, waiting) = std::mem::take(&mut self.profile_deletions)
            .into_iter()
            .partition::<Vec<_>, _>(answered);
        self.profile_deletions = waiting;
        let changed = !done.is_empty();
        for one in done {
            self.settle_deletion(&one);
        }
        changed
    }

    fn settle_deletion(&mut self, one: &Deletion) {
        let said = one.said.borrow().clone();
        for main in self.machines.every_parked() {
            main.browser_settings
                .profiles
                .removing
                .retain(|id| *id != one.id);
        }
        if let Some(main) = self.main_mut() {
            main.browser_settings
                .profiles
                .removing
                .retain(|id| *id != one.id);
        }
        let of = |outcome: Outcome| {
            let named = said.iter().filter(|(_, was)| *was == outcome);
            named.map(|(name, _)| name.as_str()).collect::<Vec<_>>()
        };
        let (refused, unknown) = (of(Outcome::Refused), of(Outcome::Unknown));
        let name = &one.name;
        let Some(main) = self.main_mut() else {
            return;
        };
        if refused.is_empty() && unknown.is_empty() {
            if one.remove {
                main.drop_profile(&one.id);
                let asked = main.profile_question();
                if asked.is_some_and(|asking| asking.remove && asking.id == one.id) {
                    main.leave_profile_question();
                }
                // Their own copies of the choices are read again, and told anew.
                for other in self.machines.every_parked() {
                    other.take_up_choices();
                    other.report_browser_settings();
                }
            } else {
                let title = format!("Cleared {name}'s cookies and cache");
                let mut notice = Notice::success(title);
                if !one.unreached.is_empty() {
                    notice = notice.text(format!("Not reached: {}", one.unreached.join(", ")));
                }
                main.notify(notice);
            }
            return;
        }
        // Which server, where there is more than one to tell apart.
        let several = one.asked > 1 || !one.unreached.is_empty();
        let on = |preposition: &str, servers: &[&str]| {
            if several {
                format!(" {preposition} {}", servers.join(", "))
            } else {
                String::new()
            }
        };
        let mut words = Vec::new();
        if !refused.is_empty() {
            words.push(if one.remove {
                let on = on("on", &refused);
                format!("{name}'s data could not be deleted{on}. Try again.")
            } else {
                format!("Could not clear {name}'s data{}", on("on", &refused))
            });
        }
        if !unknown.is_empty() {
            let from = on("from", &unknown);
            words.push(format!(
                "No answer came{from} about {name}; it may have been done"
            ));
        }
        let title = words.join(" ");
        // Said in the question where it is still to be seen, else as a notice.
        let shown = main.own_settings_page() == Some(Page::Browser);
        let open = main.browser_settings.profiles.asking.as_mut();
        match open.filter(|open| one.remove && open.id == one.id && shown) {
            Some(open) => open.error = Some(title),
            None => {
                main.notify(Notice::error(title));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::{Action, Event, Store};

    use super::super::Server;
    use super::*;

    /// A server that is paired again, or removed, while it has not answered.
    #[test]
    fn a_screen_that_goes_with_a_call_on_its_way_counts_as_no_answer() {
        let folder = std::env::temp_dir().join("talia-native-profiles-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        let (_, fill) = { crate::scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-browser")
            .expect("the scene");
        fill(&mut app);
        app.put_aside_scripted("env-far");
        fill(&mut app);
        app.scripted_aside("env-far").expect("Far").environment = "Far".into();
        app.ask_about_profile("default", false);
        app.clear_profile_confirmed(1.0);
        let main = app.main_mut().expect("the screen");
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        let number = { actions.iter().rev() }.find_map(|action| match action {
            Action::Call { number, call } if call.method == "preview.clearProfile" => Some(*number),
            _ => None,
        });
        let answer = Ok(Value::Null);
        let number = number.expect("asked");
        main.heard(Event::Answered { number, answer });
        assert!(!app.settle_profile_deletions());
        drop(app.machines.take("env-far"));
        assert!(app.settle_profile_deletions());
        let said = app.main().expect("the screen").notices_said();
        assert_eq!(
            said[0].1,
            "No answer came from Far about Default; it may have been done"
        );
    }

    fn settings(app: &mut App) {
        let (_, fill) = { crate::scenes::ALL.iter() }
            .find(|(name, _)| *name == "settings-browser")
            .expect("the scene");
        fill(app);
    }

    fn asked(main: &Main) -> u64 {
        let Server::Scripted(actions) = &main.server else {
            unreachable!("a script")
        };
        let number = { actions.iter().rev() }.find_map(|action| match action {
            Action::Call { number, call } if call.method == "preview.clearProfile" => Some(*number),
            _ => None,
        });
        number.expect("asked")
    }

    #[test]
    fn an_answer_that_comes_on_the_pairing_screen_waits_for_a_screen() {
        let folder = std::env::temp_dir().join("talia-native-profiles-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        settings(&mut app);
        app.machines.current = Some("one".into());
        app.ask_about_profile("default", false);
        app.clear_profile_confirmed(1.0);
        app.add_machine();
        assert!(app.main().is_none());
        let one = app.scripted_aside("one").expect("put aside");
        let number = asked(one);
        let answer = Ok(Value::Null);
        one.heard(Event::Answered { number, answer });
        assert!(!app.settle_profile_deletions());
        let one = app.machines.take("one").expect("put aside");
        app.screen = super::super::Screen::Main(one);
        assert!(app.settle_profile_deletions());
        let said = app.main().expect("the screen").notices_said();
        assert_eq!(said[0].1, "Cleared Default's cookies and cache");
    }

    /// A second server of the same name that is lost after the question came up is not the first.
    #[test]
    fn servers_of_one_name_are_told_apart() {
        let folder = std::env::temp_dir().join("talia-native-profiles-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        for id in ["first", "second"] {
            settings(&mut app);
            app.put_aside_scripted(id);
            app.scripted_aside(id).expect("parked").environment = "Twin".into();
        }
        settings(&mut app);
        let lose = |app: &mut App, id: &str| {
            let main = app.scripted_aside(id).expect("parked");
            main.set_config(&serde_json::json!({}));
        };
        lose(&mut app, "first");
        app.ask_about_profile("default", false);
        lose(&mut app, "second");
        app.clear_profile_confirmed(1.0);
        let asked = app.main().expect("the screen").profile_question();
        let unreached = &asked.expect("still asked").unreached;
        assert_eq!(unreached.len(), 2);
    }
}
