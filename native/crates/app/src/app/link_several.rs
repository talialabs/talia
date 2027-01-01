//! Linking several machines at once (`LinkSeveralEnvironments.tsx`, `runLinkBatch`): one dialog
//! lists every machine, the direction and the access, and only its "Link" starts anything.
//!
//! The codes are made by this app, so:
//! - what the dialog showed when "Link" was pressed is a [`Plan`] and stays as it is. A machine
//!   that has another name or address since, or can no longer be linked, gets no link and says so;
//! - a code is made for one machine at the access of the plan, goes into one `peerLinks.link` that
//!   names the machine it must reach, and is kept nowhere. What is kept is its id, which ends it
//!   when its link fails or the dialog goes;
//! - every machine has an outcome of its own. After a run the lists of links are asked for again,
//!   and until they are here nothing can be picked: a link that was made without an answer is not
//!   made twice.
//!
//! Every machine is asked through its own server's screen, which answers to its [`Errands`]; the
//! window collects them in [`App::tend_link_several`].

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use talia_native_client::access::{Ask, Reply, Secret};
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff;
use talia_native_client::handoff_link::{self, Machine, urls};
use talia_native_client::link_batch::{self, Blocked, Known, Links, blocked};
use talia_native_client::linking::DEFAULT_ACCESS;
use talia_native_client::{Action, Call, Refusal};

use super::connect::is_of_account;
use super::link_ask::Wanted;
use super::link_one::One;
use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

/// The machines that are linked at the same moment (`LINK_BATCH_CONCURRENCY`).
const AT_ONCE: usize = 4;

pub(super) const CHANGED: &str = "Its name or address is another one since you pressed Link, so it was not \
                       linked. Look at it and link it again.";

/// What was read and agreed to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The machine whose agents get the access.
    pub from: Machine,
    pub access: &'static str,
    /// The machines it is linked to, and whether each is linked back.
    pub to: Vec<(Machine, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// With how the link back went, where one was asked for.
    Linked(Option<Result<(), Failure>>),
    Failed(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub what: &'static str,
    pub why: Option<String>,
}

impl Failure {
    pub(super) fn not_linked(why: impl Into<String>) -> Self {
        Self {
            what: "Not linked",
            why: Some(why.into()),
        }
    }
}

struct Run {
    plan: Plan,
    /// Indices of `plan.to`.
    left: VecDeque<usize>,
    under_way: HashSet<usize>,
}

/// The dialog. It never holds a code.
pub struct Dialog {
    number: u64,
    /// The page it was opened on: it goes with it.
    page: Page,
    pub from: String,
    /// Opened for "several" in general: another machine can be picked to link from.
    pub any_source: bool,
    /// The machines picked before: only they are listed.
    pub only: Option<BTreeSet<String>>,
    picked: HashSet<String>,
    /// Machines picked before that this app knows only from links.
    pub need_codes: usize,
    pub access: &'static str,
    /// The list of what agents may do there is open.
    pub leveling: bool,
    pub back: bool,
    pub outcomes: HashMap<String, Outcome>,
    run: Option<Run>,
    /// The links of the machine that links, and of those that could link back.
    lists: HashMap<String, Links>,
}

impl Dialog {
    #[must_use]
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    fn links_of(&self, server: &str) -> &Links {
        self.lists.get(server).unwrap_or(&Links::Loading)
    }
}

/// One line of the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub machine: Machine,
    pub blocked: Option<Blocked>,
    /// It would be linked by "Link".
    pub picked: bool,
    /// It would be linked back too, if that is asked for.
    pub back: bool,
    pub under_way: bool,
}

/// What an errand on another machine is for.
pub(super) enum Step {
    /// The code of a link to one machine, see `app/link_one.rs`. No dialog of this file is its.
    CodeOfOne(One),
    LinkOfOne {
        one: One,
        /// The id of its code.
        code: String,
    },
    /// The same for a card of an agent, see `app/link_ask.rs`.
    CodeOfAsked(Wanted),
    AnswerOfAsked {
        wanted: Wanted,
        code: String,
    },
    List,
    Code {
        row: usize,
        back: bool,
    },
    Link {
        row: usize,
        back: bool,
        /// Where the code was made, and its id.
        maker: String,
        code: String,
        /// Who is linked to whom, for when the dialog is gone.
        said: String,
    },
}

struct Errand {
    server: String,
    dialog: u64,
    step: Step,
}

#[derive(Default)]
pub struct State {
    pub dialog: Option<Dialog>,
    /// Errands outlive the dialog: a code that comes too late is ended.
    under_way: HashMap<u64, Errand>,
    last: u64,
}

/// What a server's screen was asked to do, and what came of it.
#[derive(Default)]
pub struct Errands {
    asked: HashSet<u64>,
    /// The errands of requests for a code.
    codes: HashMap<u64, u64>,
    done: Vec<(u64, Done)>,
}

impl Errands {
    /// What another screen of the same server heard before this one took its place.
    pub(super) fn take_over(&mut self, old: &mut Self) {
        self.done.append(&mut old.done);
    }
}

enum Done {
    List(Links),
    Code(Result<(String, Secret), Failure>),
    Link(Result<(), Failure>),
}

fn no_code(why: Option<&str>) -> Failure {
    Failure {
        what: "Could not get a pairing code there",
        why: why.map(str::to_owned),
    }
}

impl Main {
    fn errand_done(&mut self, errand: u64, done: Done) {
        self.link_errands.asked.remove(&errand);
        self.link_errands.done.push((errand, done));
    }

    fn errand_list(&mut self, errand: u64) {
        self.link_errands.asked.insert(errand);
        self.call(handoff::list(), move |main, answer| {
            let links = answer
                .map_err(|refusal| refusal_words(&refusal))
                .and_then(|answer| handoff::links(&answer));
            let links = links.map_or_else(Links::Failed, Links::Loaded);
            main.errand_done(errand, Done::List(links));
        });
    }

    pub(super) fn errand_code(&mut self, errand: u64, access: &str) {
        let number = self.next_access();
        self.link_errands.asked.insert(errand);
        self.link_errands.codes.insert(number, errand);
        let access = access.to_owned();
        let ask = Ask::PeerCode { access };
        self.act(Action::Access { number, ask });
    }

    /// An answer to [`Main::errand_code`]. One that was not asked for here is given back.
    pub(super) fn errand_code_answered(
        &mut self,
        number: u64,
        answer: Result<Reply, Refusal>,
    ) -> Option<Result<Reply, Refusal>> {
        let Some(errand) = self.link_errands.codes.remove(&number) else {
            return Some(answer);
        };
        let code = match answer {
            Ok(Reply::PeerCode { id, code }) => Ok((id, code)),
            Ok(_) => Err(no_code(None)),
            Err(refusal) if refusal.text == talia_native_client::access::NOT_ALLOWED => {
                Err(no_code(Some(Blocked::NoAccess.words())))
            }
            Err(_) => Err(no_code(None)),
        };
        self.errand_done(errand, Done::Code(code));
        None
    }

    pub(super) fn errand_link(&mut self, errand: u64, to: &Machine, code: &Secret, access: &str) {
        self.link_errands.asked.insert(errand);
        let Some(call) = handoff_link::link(to, code.reveal(), access) else {
            let why = Blocked::NoAddress.words();
            return self.errand_done(errand, Done::Link(Err(Failure::not_linked(why))));
        };
        self.errand_answer(errand, call, |refusal| Failure {
            what: "Could not link",
            why: link_batch::failure(&refusal),
        });
    }

    /// Sends what links with a code of an errand.
    pub(super) fn errand_answer(
        &mut self,
        errand: u64,
        call: Call,
        failed: fn(Refusal) -> Failure,
    ) {
        self.link_errands.asked.insert(errand);
        self.call(call, move |main, answer| {
            main.errand_done(errand, Done::Link(answer.map(|_| ()).map_err(failed)));
        });
    }

    /// What the map and the page show of the links. Once for a run: a server that is asked tries
    /// every machine it is linked with.
    fn links_were_made(&mut self) {
        if self.handoff.links.is_some() {
            self.ask_links();
        }
    }

    /// Ends a code that was not used. One that was is not there any more.
    fn end_peer_code(&mut self, id: String) {
        let number = self.next_access();
        let ask = Ask::RevokeLink { id };
        self.act(Action::Access { number, ask });
    }
}

impl App {
    /// Opens the dialog with these machines picked. `only`: no others are listed.
    pub(crate) fn link_several(&mut self, from: &str, picked: BTreeSet<String>, only: bool) {
        let page = self.main().and_then(Main::settings_page);
        let Some(page) = page.filter(|_| self.may_link_from(from)) else {
            return;
        };
        self.drop_link_several();
        self.link_several.last += 1;
        self.link_several.dialog = Some(Dialog {
            number: self.link_several.last,
            page,
            from: from.to_owned(),
            any_source: !only && page == Page::Environments,
            need_codes: { picked.iter() }.filter(|id| !self.saved(id)).count(),
            picked: picked.iter().cloned().collect(),
            only: only.then_some(picked),
            access: DEFAULT_ACCESS,
            leveling: false,
            back: false,
            outcomes: HashMap::new(),
            run: None,
            lists: HashMap::new(),
        });
        self.tend_link_several();
    }

    fn saved(&self, server: &str) -> bool {
        let mut known = self.machines.known.iter();
        known.any(|one| one.environment_id == server)
    }

    /// Whether this session may make links on this machine.
    pub(crate) fn may_link_from(&self, server: &str) -> bool {
        self.known_for_link(server)
            .is_some_and(|one| one.connected && one.links && one.may == Some(true))
    }

    /// The machines that several can be linked from, in the order of the list.
    pub(crate) fn link_sources(&self) -> Vec<Machine> {
        let known = self.machines.known.iter();
        known
            .filter(|one| self.may_link_from(&one.environment_id))
            .filter_map(|one| Some(self.known_for_link(&one.environment_id)?.machine))
            .collect()
    }

    /// Where another machine may reach a saved one, best first (`linkableMachines`): what it says
    /// itself, where this app reaches it now, the address it is saved under, and where the account has
    /// it. One over SSH or the account is saved under a name that nothing resolves.
    pub(super) fn link_urls(&self, saved: &talia_native_client::Machine) -> Vec<String> {
        let screen = self.screen_of(&saved.environment_id);
        let named = talia_native_client::ssh::over_ssh(&saved.origin) || is_of_account(saved);
        // Where it was last, while the account's list is not there.
        let last = || {
            let main = screen.filter(|main| main.over_connect() && !main.origin.is_empty())?;
            Some(main.origin.as_str())
        };
        let account = { self.connect.origin_of(&saved.environment_id) }.or_else(last);
        let own = (!named).then_some(saved.origin.as_str());
        let in_use = screen.and_then(|main| main.view.way.as_ref());
        let in_use = { in_use.map(|way| way.origin.as_str()) }.filter(|one| !one.is_empty());
        let origins: Vec<&str> = in_use.into_iter().chain(own).chain(account).collect();
        match screen {
            Some(main) => urls(main.server_config().value(), &origins),
            None => urls(&serde_json::Value::Null, &origins),
        }
    }

    pub(super) fn known_for_link(&self, server: &str) -> Option<Known> {
        let saved = { self.machines.known.iter() }.find(|one| one.environment_id == server)?;
        let Some(main) = self.screen_of(server) else {
            return Some(Known {
                machine: Machine {
                    environment_id: server.to_owned(),
                    label: saved.label.clone(),
                    urls: self.link_urls(saved),
                },
                ..Known::default()
            });
        };
        let config = main.server_config().value();
        Some(Known {
            machine: Machine {
                environment_id: server.to_owned(),
                label: main.environment.clone(),
                urls: self.link_urls(saved),
            },
            connected: matches!(main.view.connection, Connection::Connected { .. }),
            may: main.handoff.may_link,
            codes: config["environment"]["capabilities"]["peerLinkPairingCodes"] == true,
            links: main.links_offered(),
        })
    }

    fn back_offered(&self, dialog: &Dialog, to: &Known) -> bool {
        let links = dialog.links_of(&to.machine.environment_id);
        self.known_for_link(&dialog.from)
            .is_some_and(|from| link_batch::back_offered(to, links, &from))
    }

    /// The lines of the dialog: every other machine this app has saved.
    pub(crate) fn link_rows(&self) -> Vec<Row> {
        let Some(dialog) = &self.link_several.dialog else {
            return Vec::new();
        };
        let ids = self.machines.known.iter().map(|one| &one.environment_id);
        let listed = |id: &&String| {
            **id != dialog.from && (dialog.only.as_ref()).is_none_or(|only| only.contains(*id))
        };
        ids.filter(listed)
            .filter_map(|id| {
                let known = self.known_for_link(id)?;
                let blocked = blocked(dialog.links_of(&dialog.from), &known);
                let linked = matches!(dialog.outcomes.get(id), Some(Outcome::Linked(_)));
                let under_way = dialog.run.as_ref().is_some_and(|run| {
                    let at = { run.plan.to.iter() }.position(|one| one.0.environment_id == *id);
                    at.is_some_and(|at| run.left.contains(&at) || run.under_way.contains(&at))
                });
                Some(Row {
                    blocked,
                    picked: blocked.is_none() && !linked && dialog.picked.contains(id),
                    back: blocked.is_none() && self.back_offered(dialog, &known),
                    under_way,
                    machine: known.machine,
                })
            })
            .collect()
    }

    /// The links of the machine that links, for the dialog.
    pub(crate) fn link_several_links(&self) -> Option<&Links> {
        let dialog = self.link_several.dialog.as_ref()?;
        Some(dialog.links_of(&dialog.from))
    }

    /// What "Link" would do now. None: nothing is picked, or a run goes on.
    pub(crate) fn link_plan(&self) -> Option<Plan> {
        let dialog = { self.link_several.dialog.as_ref() }.filter(|one| !one.busy())?;
        let from = self.known_for_link(&dialog.from)?.machine;
        let rows = self.link_rows().into_iter().filter(|one| one.picked);
        let to: Vec<_> = rows
            .map(|one| (one.machine, one.back && dialog.back))
            .collect();
        (!to.is_empty() && self.may_link_from(&dialog.from)).then_some(Plan {
            from,
            access: dialog.access,
            to,
        })
    }

    /// Changes the dialog while nothing goes on.
    pub(crate) fn edit_link_several(&mut self, change: impl FnOnce(&mut Dialog)) {
        if let Some(dialog) = { self.link_several.dialog.as_mut() }.filter(|one| !one.busy()) {
            change(dialog);
        }
    }

    pub(crate) fn pick_for_link(&mut self, id: &str) {
        self.edit_link_several(|dialog| {
            if !dialog.picked.remove(id) {
                dialog.picked.insert(id.to_owned());
            }
        });
    }

    /// "Select all", or none where all are picked.
    pub(crate) fn pick_all_for_link(&mut self) {
        let rows = self.link_rows();
        let Some(dialog) = &self.link_several.dialog else {
            return;
        };
        let can = |one: &&Row| {
            let id = &one.machine.environment_id;
            one.blocked.is_none() && !matches!(dialog.outcomes.get(id), Some(Outcome::Linked(_)))
        };
        let all = rows.iter().filter(can).all(|one| one.picked);
        let ids = rows.iter().filter(can);
        let ids = ids.map(|one| one.machine.environment_id.clone()).collect();
        self.edit_link_several(|dialog| {
            dialog.picked = if all { HashSet::new() } else { ids };
        });
    }

    /// Another machine to link from. What was picked and came of it was about the other one.
    pub(crate) fn link_several_from(&mut self, from: &str) {
        if !self.may_link_from(from) {
            return;
        }
        self.edit_link_several(|dialog| {
            if dialog.any_source && dialog.from != from {
                from.clone_into(&mut dialog.from);
                dialog.picked.clear();
                dialog.outcomes.clear();
                dialog.back = false;
            }
        });
        self.tend_link_several();
    }

    /// Lists that could not be had are asked for again.
    pub(crate) fn retry_link_lists(&mut self) {
        self.edit_link_several(|dialog| {
            { &mut dialog.lists }.retain(|_, one| !matches!(one, Links::Failed(_)));
        });
        self.tend_link_several();
    }

    /// Links what the dialog showed when "Link" was pressed.
    pub(crate) fn link_planned(&mut self, plan: &Plan) {
        self.edit_link_several(|dialog| {
            if dialog.from == plan.from.environment_id && !plan.to.is_empty() {
                dialog.leveling = false;
                dialog.run = Some(Run {
                    plan: plan.clone(),
                    left: (0..plan.to.len()).collect(),
                    under_way: HashSet::new(),
                });
            }
        });
        self.tend_link_several();
    }

    /// "Cancel" or "Done". Not while machines are being linked, as in the web app.
    pub(crate) fn close_link_several(&mut self) {
        let open = self.link_several.dialog.as_ref();
        if open.is_some_and(|one| !one.busy()) {
            self.drop_link_several();
        }
    }

    /// The dialog goes, also in the middle of a run: nothing more is begun, and the codes that are
    /// on their way are ended.
    pub(super) fn drop_link_several(&mut self) {
        if self.link_several.dialog.take().is_none() {
            return;
        }
        let codes: Vec<_> = { self.link_several.under_way.values() }
            .filter_map(|one| match &one.step {
                Step::Link { maker, code, .. } => Some((maker.clone(), code.clone())),
                _ => None,
            })
            .collect();
        for (maker, code) in codes {
            self.end_code(&maker, code);
        }
    }

    pub(super) fn end_code(&mut self, maker: &str, id: String) {
        if let Some(main) = self.server_mut(maker) {
            main.end_peer_code(id);
        }
    }

    /// Hands an errand to the server's screen.
    pub(super) fn send_errand(
        &mut self,
        server: &str,
        dialog: u64,
        step: Step,
        begin: impl FnOnce(&mut Main, u64),
    ) {
        self.link_several.last += 1;
        let errand = self.link_several.last;
        let Some(main) = self.server_mut(server) else {
            return;
        };
        begin(main, errand);
        self.link_several.under_way.insert(
            errand,
            Errand {
                server: server.to_owned(),
                dialog,
                step,
            },
        );
    }

    /// Whether a link of the plan may still be made as it was agreed to.
    fn as_planned(
        &self,
        dialog: &Dialog,
        plan: &Plan,
        row: usize,
        back: bool,
    ) -> Result<(), Failure> {
        let (machine, _) = &plan.to[row];
        let name = &plan.from.label;
        let Some(from) = self.known_for_link(&plan.from.environment_id) else {
            return Err(Failure::not_linked(format!("{name} is no longer there.")));
        };
        // Its addresses matter only where it is linked to.
        if from.machine.label != plan.from.label || back && from.machine != plan.from {
            return Err(Failure::not_linked(format!(
                "The name or address of {name} is another one since you pressed Link."
            )));
        }
        let to = { self.known_for_link(&machine.environment_id) }
            .filter(|now| now.machine == *machine)
            .ok_or_else(|| Failure::not_linked(CHANGED))?;
        if back {
            return match self.back_offered(dialog, &to) {
                true => Ok(()),
                false => Err(Failure::not_linked("It can no longer be linked back.")),
            };
        }
        if !self.may_link_from(&plan.from.environment_id) {
            return Err(Failure::not_linked(format!(
                "{name} is not connected, or your session there may not link machines."
            )));
        }
        match blocked(dialog.links_of(&dialog.from), &to) {
            Some(why) => Err(Failure::not_linked(format!("{}.", why.words()))),
            None => Ok(()),
        }
    }

    /// Asks the machine that is linked to for a code.
    fn begin_link(&mut self, row: usize, back: bool) {
        let Some(dialog) = &self.link_several.dialog else {
            return;
        };
        let (Some(run), number) = (&dialog.run, dialog.number) else {
            return;
        };
        let (access, plan) = (run.plan.access, &run.plan);
        let maker = if back { &plan.from } else { &plan.to[row].0 };
        let maker = maker.environment_id.clone();
        match self.as_planned(dialog, plan, row, back) {
            Err(why) => self.link_came_to(row, back, Err(why)),
            Ok(()) => self.send_errand(&maker, number, Step::Code { row, back }, |main, errand| {
                main.errand_code(errand, access);
            }),
        }
    }

    /// The code is here: it is used now, or ended.
    fn use_code(&mut self, row: usize, back: bool, id: String, secret: &Secret) {
        let Some(dialog) = &self.link_several.dialog else {
            return;
        };
        let (Some(run), number) = (&dialog.run, dialog.number) else {
            return;
        };
        let plan = &run.plan;
        let (from, to) = match back {
            true => (&plan.to[row].0, &plan.from),
            false => (&plan.from, &plan.to[row].0),
        };
        let maker = to.environment_id.clone();
        if let Err(why) = self.as_planned(dialog, plan, row, back) {
            self.end_code(&maker, id);
            return self.link_came_to(row, back, Err(why));
        }
        let (access, server, to) = (plan.access, from.environment_id.clone(), to.clone());
        let step = Step::Link {
            row,
            back,
            maker,
            code: id,
            said: format!("{} to {}", from.label, to.label),
        };
        self.send_errand(&server, number, step, |main, errand| {
            main.errand_link(errand, &to, secret, access);
        });
    }

    /// One link of the run was made or not.
    fn link_came_to(&mut self, row: usize, back: bool, result: Result<(), Failure>) {
        let Some(dialog) = &mut self.link_several.dialog else {
            return;
        };
        let Some(run) = &mut dialog.run else { return };
        let (machine, wants_back) = &run.plan.to[row];
        let goes_on = !back && *wants_back && result.is_ok();
        let outcome = match (back, result) {
            (true, result) => Outcome::Linked(Some(result)),
            (false, Ok(())) => Outcome::Linked(None),
            (false, Err(why)) => Outcome::Failed(why),
        };
        { &mut dialog.outcomes }.insert(machine.environment_id.clone(), outcome);
        if goes_on {
            self.begin_link(row, true);
        } else {
            run.under_way.remove(&row);
        }
    }

    fn errand_came(&mut self, errand: Errand, done: Done) {
        let open = self.link_several.dialog.as_ref();
        let open = open.is_some_and(|one| one.number == errand.dialog);
        match (errand.step, done) {
            (Step::CodeOfOne(one), Done::Code(code)) => self.code_of_one_came(one, code),
            (Step::LinkOfOne { one, code }, Done::Link(came)) => {
                self.link_of_one_came(&one, code, came);
            }
            (Step::CodeOfAsked(wanted), Done::Code(code)) => self.code_of_asked_came(wanted, code),
            (Step::AnswerOfAsked { wanted, code }, Done::Link(came)) => {
                self.answer_of_asked_came(&wanted, code, came);
            }
            (Step::List, Done::List(links)) => {
                if let Some(dialog) = self.link_several.dialog.as_mut().filter(|_| open) {
                    dialog.lists.insert(errand.server, links);
                }
            }
            (Step::Code { row, back }, Done::Code(Ok((id, secret)))) => {
                if open {
                    self.use_code(row, back, id, &secret);
                } else {
                    self.end_code(&errand.server, id);
                }
            }
            (Step::Code { row, back }, Done::Code(Err(why))) if open => {
                self.link_came_to(row, back, Err(why));
            }
            (
                Step::Link {
                    row,
                    back,
                    maker,
                    code,
                    said,
                },
                Done::Link(result),
            ) => {
                if result.is_err() {
                    self.end_code(&maker, code);
                }
                if open {
                    return self.link_came_to(row, back, result);
                }
                if let Some(main) = self.server_mut(&errand.server) {
                    main.links_were_made();
                }
                if let Some(main) = self.main_mut() {
                    main.notify(match result {
                        Ok(()) => Notice::success(format!("Linked {said}")),
                        Err(why) => Notice::error(format!("Could not link {said}"))
                            .text(why.why.unwrap_or_default()),
                    });
                }
            }
            _ => {}
        }
    }

    /// What the servers answered, what never will be, and what comes next. True when something
    /// changed.
    pub(crate) fn tend_link_several(&mut self) -> bool {
        let page = self.main().and_then(Main::settings_page);
        let mut changed = false;
        if { self.link_several.dialog.as_ref() }.is_some_and(|one| Some(one.page) != page) {
            self.drop_link_several();
            changed = true;
        }
        if self.link_several.dialog.is_none() && self.link_several.under_way.is_empty() {
            return changed;
        }
        let mut done = Vec::new();
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                done.append(&mut main.link_errands.done);
            }
        }
        for (errand, came) in done {
            if let Some(errand) = self.link_several.under_way.remove(&errand) {
                self.errand_came(errand, came);
                changed = true;
            }
        }
        // A server that was removed or paired again takes its errands with it.
        let lost: Vec<u64> = { self.link_several.under_way.iter() }
            .filter(|(number, one)| {
                let there = self.server_screen(&one.server);
                there.is_none_or(|main| !main.link_errands.asked.contains(number))
            })
            .map(|(number, _)| *number)
            .collect();
        for number in lost {
            if let Some(errand) = self.link_several.under_way.remove(&number) {
                let came = match errand.step {
                    Step::List => Done::List(Links::Failed("It is no longer there.".to_owned())),
                    Step::Code { .. } | Step::CodeOfOne(_) | Step::CodeOfAsked(_) => {
                        Done::Code(Err(no_code(None)))
                    }
                    Step::Link { .. } | Step::LinkOfOne { .. } | Step::AnswerOfAsked { .. } => {
                        Done::Link(Err(Failure {
                            what: "Could not link",
                            why: Some("No answer came. It may have been done.".to_owned()),
                        }))
                    }
                };
                self.errand_came(errand, came);
                changed = true;
            }
        }
        changed |= self.go_on_linking();
        changed | self.ask_link_lists()
    }

    /// Begins the next links of a run, and ends it after the last one.
    fn go_on_linking(&mut self) -> bool {
        let mut changed = false;
        loop {
            let Some(dialog) = &mut self.link_several.dialog else {
                return changed;
            };
            let Some(run) = &mut dialog.run else {
                return changed;
            };
            if run.under_way.len() < AT_ONCE
                && let Some(next) = run.left.pop_front()
            {
                run.under_way.insert(next);
                self.begin_link(next, false);
                changed = true;
                continue;
            }
            if !run.under_way.is_empty() {
                return changed;
            }
            // Which links there are now is another matter than before, also where no answer came.
            for (machine, _) in &run.plan.to {
                dialog.lists.remove(&machine.environment_id);
            }
            dialog.lists.remove(&dialog.from);
            let back = run.plan.to.iter().filter(|one| one.1);
            let back = back.map(|one| one.0.environment_id.clone());
            let asked_for: Vec<String> = back.chain([dialog.from.clone()]).collect();
            dialog.run = None;
            // What failed stays picked, so that "Link" tries only that again.
            let failed = dialog
                .outcomes
                .iter()
                .filter(|(_, one)| matches!(one, Outcome::Failed(_)))
                .map(|(id, _)| id.clone());
            dialog.picked = failed.collect();
            changed = true;
            for server in asked_for {
                if let Some(main) = self.server_mut(&server) {
                    main.links_were_made();
                }
            }
        }
    }

    /// The links of the machines that matter here are asked for once.
    fn ask_link_lists(&mut self) -> bool {
        let Some(dialog) = { &self.link_several.dialog }
            .as_ref()
            .filter(|one| !one.busy())
        else {
            return false;
        };
        let number = dialog.number;
        let mut wanted: Vec<String> = Vec::new();
        if self.may_link_from(&dialog.from) {
            wanted.push(dialog.from.clone());
        }
        let rows = self.link_rows().into_iter();
        let rows = rows.map(|one| one.machine.environment_id);
        wanted.extend(rows.filter(|id| self.may_link_from(id)));
        wanted.retain(|id| {
            let asked = { self.link_several.under_way.values() }.any(|one| {
                // While a link of an earlier dialog is under way, a list would be older than it.
                one.server == *id
                    && match one.step {
                        Step::List => one.dialog == number,
                        Step::Link { .. } | Step::LinkOfOne { .. } | Step::AnswerOfAsked { .. } => {
                            true
                        }
                        Step::Code { .. } | Step::CodeOfOne(_) | Step::CodeOfAsked(_) => false,
                    }
            });
            !asked && !dialog.lists.contains_key(id)
        });
        for server in &wanted {
            self.send_errand(server, number, Step::List, Main::errand_list);
        }
        !wanted.is_empty()
    }
}
