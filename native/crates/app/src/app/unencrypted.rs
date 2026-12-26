//! The addresses that a server told itself and that nothing encrypts, as those at home. The client
//! uses none of them before the person said yes for that server
//! ([`talia_native_client::client::Unencrypted`]). They are asked in the list of its routes, and one
//! message leads there: once for each server, whatever they do then. Upstream uses them unasked.

use talia_native_client::Action;
use talia_native_client::machines_map::{Focus, node_id};

use super::App;
use super::notices::Notice;
use super::settings::Page;

impl App {
    /// After the servers were heard. True when there is something new to draw.
    pub(super) fn tend_unencrypted(&mut self) -> bool {
        if self.main().is_none() {
            return false;
        }
        let (mut wanted, mut answers) = (None, Vec::new());
        for id in self.all_servers() {
            let Some(main) = self.server_mut(&id) else {
                continue;
            };
            wanted = main.shows_routes.take().or(wanted);
            let said = &main.view.unencrypted;
            if said.answers.is_some() && !said.allowed {
                answers.push(id);
            }
        }
        for id in answers {
            if self.machines.routes.tell_once(&id) {
                self.tell_of_unencrypted(id);
            }
        }
        if let Some(id) = &wanted {
            self.show_routes(id);
        }
        wanted.is_some()
    }

    fn tell_of_unencrypted(&mut self, id: String) {
        let of = id.clone();
        self.keep(
            None,
            move |store| store.tells_of_unencrypted(&of),
            move |app, tells, _| {
                let allowed = { app.screen_of(&id) }.is_none_or(|main| main.view.unencrypted.allowed);
                if !tells || allowed {
                    return;
                }
                let Some((label, main)) = app.name_of(&id).zip(app.main_mut()) else {
                    return;
                };
                let title = format!("{label} can be reached directly");
                let words = "Its address in this network is not encrypted, so it is not used unless \
                             you say so.";
                // It is said once ever, so it waits until it is seen.
                let notice = Notice::info(title).text(words).naming_servers().stays();
                let (of, shown) = (id.clone(), id);
                main.notify(notice.action("Show", move |main| main.shows_routes = Some(shown)));
                // Where that cannot be kept it is said again at the next start.
                app.keep(None, move |store| store.told_of_unencrypted(&of), |_, _, _| {});
            },
        );
    }

    /// The list of the routes to a server, in the settings.
    fn show_routes(&mut self, environment_id: &str) {
        if let Some(main) = self.main_mut() {
            main.open_settings(Page::Environments);
        }
        self.machines.routes.list(environment_id);
        if !self.machines.map.as_list {
            self.show_in_details(Some(Focus::Node(node_id(environment_id))));
        }
    }

    /// "Use it" and "Stop using it": for this server, and for every such address that it tells.
    pub fn use_unencrypted(&mut self, environment_id: &str, yes: bool) {
        // What is taken back ends with the press, whatever comes of keeping that.
        if !yes && let Some(main) = self.screen_of_mut(environment_id) {
            main.act(Action::AllowUnencrypted(false));
        }
        let (id, of) = (environment_id.to_owned(), environment_id.to_owned());
        self.keep(
            None,
            move |store| store.allow_unencrypted(&of, yes),
            move |app, kept, _| match kept {
                // Said once more also where it was taken back: a yes of just before may have come
                // in between.
                Ok(true) => {
                    if let Some(main) = app.screen_of_mut(&id) {
                        main.act(Action::AllowUnencrypted(yes));
                    }
                }
                // Another running app removed the server.
                Ok(false) => app.read_machines(),
                Err(error) if yes => app.say(format!("Could not keep your answer: {error}")),
                Err(error) => app.say(format!(
                    "Could not keep your answer. The address is used again after the next start: \
                     {error}"
                )),
            },
        );
    }
}
