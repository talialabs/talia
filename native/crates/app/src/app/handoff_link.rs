//! "Link and move" of a hand-off card: a machine this app is connected to, which the thread's
//! server has no link to, is linked with a code made there, and then the thread is moved
//! (`linkAndMove` of `HandoffRequestCard.tsx`).
//!
//! This gives another machine to the thread's server, so: nothing starts but by the button; the
//! code is made at the level the card shows, goes into one `peerLinks.link` that names the machine
//! it must reach, and is kept nowhere; no step is taken again, and a link that was not confirmed
//! is not followed by a move.
//!
//! The code comes from another server's screen, which only the window knows: it is left there for
//! [`App::relay_handoff_links`], which carries it to the card's server.

use std::collections::{HashMap, HashSet};

use talia_native_client::access::{Ask, Reply, Secret};
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff::{self, Link, Project};
use talia_native_client::handoff_link::{self, Machine};
use talia_native_client::handoff_request;
use talia_native_client::{Action, Refusal};

use crate::app::{App, Main};

/// A server this app is connected to, as the card of another sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub machine: Machine,
    /// Its projects, each with its repository.
    pub projects: Vec<(Project, Option<String>)>,
    /// It makes codes for a link.
    pub mints: bool,
}

/// What a card shows of machines the thread's server has to be linked to first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    /// The machines the list offers besides the server's: id and name.
    pub linkable: Vec<(String, String)>,
    /// Set while the card is on one of them.
    pub chosen: Option<Chosen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub environment_id: String,
    pub label: String,
    /// The projects there.
    pub projects: Vec<Project>,
    /// The only one of them that is of the thread's repository.
    pub matching: Option<String>,
    pub needs_project: bool,
}

/// What a card knows, for [`offer`].
pub(super) struct Card<'a> {
    pub targets: &'a [handoff::Target],
    /// The user's pick, else the agent's suggestion.
    pub wanted: Option<&'a str>,
    /// The machine and project the agent suggests.
    pub suggested: (Option<&'a str>, Option<&'a str>),
    /// The thread has no repository.
    pub scratch: bool,
}

struct Flow {
    thread: String,
    machine: Machine,
    project: Option<String>,
    access: String,
    /// The link was sent: no code is waited for any more.
    linking: bool,
}

struct Made {
    /// The server of the card, and the card.
    server: String,
    item: String,
    code: Result<Secret, &'static str>,
}

#[derive(Default)]
pub struct State {
    others: Vec<Other>,
    /// The machines this server is linked with, as last listed.
    links: Vec<Link>,
    /// The moves that link first, by card. They outlive the card on the screen.
    flows: HashMap<String, Flow>,
    /// The codes being made here for a card of another server, by request.
    minting: HashMap<u64, (String, String)>,
    made: Vec<Made>,
    /// The cards whose thread has no repository.
    scratch: HashSet<String>,
}

impl State {
    /// The card waits for its machine to be linked and the thread to be moved.
    #[must_use]
    pub fn busy(&self, item: &str) -> bool {
        self.flows.contains_key(item)
    }

    pub(super) fn is_scratch(&self, item: &str) -> bool {
        self.scratch.contains(item)
    }
}

/// What the card offers to link. Only to a session that may link this server.
pub(super) fn offer(state: &State, repository: Option<&str>, card: &Card<'_>) -> Offer {
    let machines: Vec<Machine> = state.others.iter().map(|one| one.machine.clone()).collect();
    // The other servers never hold the thread's own.
    let linkable = handoff_link::linkable(&machines, "", &state.links, card.targets);
    let chosen = card.wanted.and_then(|wanted| {
        let machine = linkable.iter().find(|one| one.environment_id == wanted)?;
        let other = (state.others.iter()).find(|one| one.machine.environment_id == wanted)?;
        let projects: Vec<Project> = other.projects.iter().map(|one| one.0.clone()).collect();
        let mut same = (other.projects.iter())
            .filter(|one| repository.is_some() && one.1.as_deref() == repository);
        let first = same.next();
        let matching = first
            .filter(|_| same.next().is_none())
            .map(|one| one.0.id.clone());
        let (machine_there, project_there) = card.suggested;
        let suggested = project_there.filter(|_| machine_there == Some(wanted));
        Some(Chosen {
            environment_id: machine.environment_id.clone(),
            label: machine.label.clone(),
            projects,
            matching,
            needs_project: suggested.is_none() && !card.scratch,
        })
    });
    Offer {
        linkable: (linkable.iter())
            .map(|one| (one.environment_id.clone(), one.label.clone()))
            .collect(),
        chosen,
    }
}

impl Main {
    /// Asks which machines the thread's server is linked with: one of them is not linked again.
    pub(super) fn ask_card_links(&mut self) {
        if !self.may_link() {
            return;
        }
        self.call(handoff::list(), |main, answer| {
            if let Some(links) = answer.ok().and_then(|answer| handoff::links(&answer).ok()) {
                main.handoff_link.links = links;
                main.each_pane(Self::relink_handoffs);
            }
        });
    }

    /// Whether the server says that the thread has no repository.
    pub(super) fn note_scratch(&mut self, item: &str, answer: &serde_json::Value) {
        if answer["scratch"] == true {
            self.handoff_link.scratch.insert(item.to_owned());
        } else {
            self.handoff_link.scratch.remove(item);
        }
    }

    /// Makes a code here with which `server` links this one, for its card `item`.
    fn make_peer_code(&mut self, server: String, item: String, access: String) {
        let number = self.next_access();
        self.handoff_link.minting.insert(number, (server, item));
        let ask = Ask::PeerCode { access };
        self.act(Action::Access { number, ask });
    }

    /// An answer to [`Main::make_peer_code`].
    pub(super) fn peer_code_answered(&mut self, number: u64, answer: Result<Reply, Refusal>) {
        let Some((server, item)) = self.handoff_link.minting.remove(&number) else {
            return;
        };
        let code = match answer {
            Ok(Reply::Code(code)) => Ok(code),
            Ok(_) => Err(handoff_link::UNAVAILABLE),
            Err(refusal) => Err(handoff_link::code_failure(&refusal)),
        };
        let made = Made { server, item, code };
        self.handoff_link.made.push(made);
    }

    /// The card stops waiting.
    fn end_link_move(&mut self, item: &str, error: Option<String>) {
        self.handoff_link.flows.remove(item);
        self.each_pane(|main| {
            let error = error.clone();
            main.change_handoff(item, |form| {
                form.busy = false;
                form.error = error;
            });
        });
    }

    /// The code is here: links, and moves once the link is confirmed.
    fn link_with_code(&mut self, item: &str, code: Result<Secret, &'static str>) {
        let Some(flow) = self.handoff_link.flows.get_mut(item) else {
            return;
        };
        if flow.linking {
            return;
        }
        let call = code.map(|code| handoff_link::link(&flow.machine, code.reveal(), &flow.access));
        let call = match call {
            Ok(Some(call)) => call,
            Ok(None) => return self.end_link_move(item, Some(handoff_link::FAILED.to_owned())),
            Err(why) => return self.end_link_move(item, Some(why.to_owned())),
        };
        flow.linking = true;
        let item = item.to_owned();
        self.call(call, move |main, answer| {
            // The list of linked machines may have changed, also when no answer said so.
            main.ask_card_links();
            main.each_pane(|main| main.ask_handoff_machines(&item));
            match answer {
                Ok(_) => main.move_after_link(&item),
                Err(refusal) => {
                    main.end_link_move(&item, Some(handoff_link::link_failure(&refusal)));
                }
            }
        });
    }

    fn move_after_link(&mut self, item: &str) {
        let Some(flow) = self.handoff_link.flows.get(item) else {
            return;
        };
        let call = handoff_request::start(
            &flow.thread,
            item,
            &flow.machine.environment_id,
            flow.project.as_deref(),
        );
        let item = item.to_owned();
        self.call(call, move |main, answer| {
            let error = answer.err().map(super::handoff_request::told);
            main.end_link_move(&item, error);
        });
    }
}

impl App {
    /// The other connected servers this session may link, in the order of the list of servers.
    fn others_for_cards(&self) -> Vec<Other> {
        let mut others: Vec<Other> = (self.machines.every_parked_by_id())
            .filter(|(_, main)| {
                matches!(main.view.connection, Connection::Connected { .. }) && main.may_link()
            })
            .map(|(id, main)| {
                let config = main.server_config().value();
                let projects = (main.view.shell.projects.iter()).map(|one| {
                    let project = Project {
                        id: one.id.clone(),
                        title: one.title.clone(),
                        workspace_root: one.workspace_root.clone(),
                    };
                    let repository = one.repository_identity.as_ref();
                    (project, repository.map(|one| one.canonical_key.clone()))
                });
                Other {
                    machine: Machine {
                        environment_id: id.to_owned(),
                        label: main.environment.clone(),
                        urls: handoff_link::urls(config, &[&main.origin]),
                    },
                    projects: projects.collect(),
                    mints: config["environment"]["capabilities"]["peerLinkPairingCodes"] == true,
                }
            })
            .collect();
        others.sort_by_key(|one| {
            let mut known = self.machines.known.iter();
            let at = known.position(|it| it.environment_id == one.machine.environment_id);
            (at.unwrap_or(usize::MAX), one.machine.label.clone())
        });
        others
    }

    /// Carries codes to the cards that wait for them, ends those whose code will never come, and
    /// tells the shown cards which servers there are. True when something changed.
    pub(super) fn relay_handoff_links(&mut self) -> bool {
        let mut made = Vec::new();
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                made.append(&mut main.handoff_link.made);
            }
        }
        let mut changed = !made.is_empty();
        for one in made {
            if let Some(main) = self.server_mut(&one.server) {
                main.link_with_code(&one.item, one.code);
            }
        }
        // A server that was removed or paired again takes its requests with it.
        let mut lost = Vec::new();
        for server in self.all_servers() {
            let Some(main) = self.server_screen(&server) else {
                continue;
            };
            for (item, flow) in &main.handoff_link.flows {
                let there = self.server_screen(&flow.machine.environment_id);
                let coming = there.is_some_and(|there| {
                    let mut asked = there.handoff_link.minting.values();
                    asked.any(|(from, card)| *from == server && card == item)
                });
                if !flow.linking && !coming {
                    lost.push((server.clone(), item.clone()));
                }
            }
        }
        for (server, item) in lost {
            if let Some(main) = self.server_mut(&server) {
                main.end_link_move(&item, Some(handoff_link::UNAVAILABLE.to_owned()));
                changed = true;
            }
        }
        if self.main_mut().is_some_and(Main::shows_handoff_card) {
            let others = self.others_for_cards();
            if let Some(main) = self.main_mut()
                && main.handoff_link.others != others
            {
                main.handoff_link.others = others;
                main.each_pane(Main::relink_handoffs);
                changed = true;
            }
        }
        changed
    }

    /// The environments that have a screen.
    pub(super) fn all_servers(&self) -> Vec<String> {
        let parked = self
            .machines
            .every_parked_by_id()
            .map(|(id, _)| id.to_owned());
        let shown = self.main().map(|_| self.shown_server().to_owned());
        shown.into_iter().chain(parked).collect()
    }

    /// "Link and move" of the card of `item`.
    pub fn link_and_move(&mut self, item: &str) {
        let here = self.shown_server().to_owned();
        let Some(main) = self.main_mut() else { return };
        if !main.may_link() || !main.handoff_cards.allowed() {
            return;
        }
        let Some(form) = main.handoff_cards.form(item) else {
            return;
        };
        if form.busy || main.handoff_link.busy(item) {
            return;
        }
        let Some((thread, machine, project)) = form.link_destination() else {
            return;
        };
        let (thread, machine) = (thread.to_owned(), machine.to_owned());
        let project = project.map(str::to_owned);
        let access = form.access().to_owned();
        let others = &main.handoff_link.others;
        let Some(other) = others
            .iter()
            .find(|one| one.machine.environment_id == machine)
        else {
            return;
        };
        let (mints, machine) = (other.mints, other.machine.clone());
        let there = self.machines.parked_main(&machine.environment_id);
        let there = there.filter(|_| mints);
        let coming = there.is_some();
        if let Some(there) = there {
            there.make_peer_code(here, item.to_owned(), access.clone());
        }
        let Some(main) = self.main_mut() else { return };
        main.change_handoff(item, |form| {
            form.busy = coming;
            form.error = (!coming).then(|| handoff_link::UNAVAILABLE.to_owned());
        });
        if coming {
            let flow = Flow {
                thread,
                machine,
                project,
                access,
                linking: false,
            };
            main.handoff_link.flows.insert(item.to_owned(), flow);
        }
    }
}
