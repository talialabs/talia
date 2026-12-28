//! New threads spread by load (`useDraftEnvironmentRouting.ts`): the machines that have the
//! project of the new thread, which one it is on, and moving what was written there. A machine is
//! a paired server, each with a screen of its own, so a new thread that moves takes its words and
//! attachments to that server's screen.

use std::collections::HashMap;

use rune::{Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::connection::State as Connection;
use talia_native_client::many;
use talia_native_client::places::files::Upload;
use talia_native_client::review::Record;
use talia_native_client::shell::groups::groups;
use talia_native_client::spread::{self, Balancing, Candidate, Resources};
use talia_native_client::threads::is_access_above;
use talia_native_client::time::Millis;
use talia_native_client::wire::ModelSelection;

use super::notices::Notice;
use super::threads::{Menu, Placed, Stage};
use super::ways::Then;
use super::{App, Main, PaneId, Screen, Server};
use crate::composer;
use crate::pane_view::act_in;

pub(crate) const WAKE: WakeKey = WakeKey::new(158);

/// What this app chose, read from the store when first looked at.
#[derive(Default)]
pub struct State {
    chosen: Option<Balancing>,
    /// The section of the settings is unfolded.
    pub(crate) unfolded: bool,
    /// The machine whose list of preferences is open there.
    pub(crate) choosing: Option<String>,
}

/// What one server's screen knows for this.
#[derive(Default)]
pub struct Machine {
    /// The pins as they were when the list of machines was opened.
    held_pins: Vec<String>,
    /// The setting is on, so a send waits to be looked at.
    pub(super) on: bool,
    load: Load,
}

impl Machine {
    /// Gives what has come since it was last looked at the time it is now.
    fn stamp(&mut self, now: Millis) {
        if std::mem::take(&mut self.load.came) {
            self.load.received = Some(now);
        }
    }
}

#[derive(Default)]
struct Load {
    resources: Option<Resources>,
    received: Option<Millis>,
    failed: bool,
    /// An answer came and has not been given its time.
    came: bool,
    /// The question under way: its number, so that an older answer changes nothing, and when.
    asked: Option<(u64, Millis)>,
    last: u64,
}

impl Load {
    fn pending(&self, now: Millis) -> bool {
        self.came
            || self
                .asked
                .is_some_and(|(_, at)| now - at < spread::PATIENCE)
            || (self.received.is_none() && !self.failed)
    }
}

/// Of one new thread.
#[derive(Default)]
pub(super) struct Route {
    /// The machine was chosen by hand.
    pub(super) manual: bool,
    /// The machine chosen by load.
    balanced: Option<String>,
    /// The base branch that came along from another machine.
    carried_base: Option<String>,
    /// The choice was made for the send that goes out now.
    cleared: bool,
    /// The machine that was chosen is still being asked for a folder; it goes there after that.
    pub(super) preparing: bool,
    /// A send that waits for the machine to be chosen.
    pub(super) wanted: Option<Wanted>,
}

pub(super) struct Wanted {
    /// When the wait began, once the machines have been looked at.
    at: Option<Millis>,
    queue: bool,
    then: Option<Then>,
    /// What the field held when it was pressed.
    words: String,
    /// The access it showed then, or that was picked since: the thread gets no more than that,
    /// whichever machine it starts on.
    pub(super) access: Option<&'static str>,
    /// Pressed while the words were still being said, which held the choice of a machine: it
    /// waits for the choice and is not refused for want of one.
    spoken: bool,
}

/// A machine that has the project of the new thread.
#[derive(Clone, Debug)]
pub struct Choice {
    pub environment: String,
    /// Empty where a thread without a project can run and none has yet.
    pub project: String,
    pub label: String,
    pub connected: bool,
    pub current: bool,
}

/// Why a new thread goes to another machine.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Goes {
    /// That one is chosen by load.
    ByLoad,
    /// It was chosen by hand, for the same project.
    ByHand,
    /// For another project.
    Elsewhere,
}

/// What is shown and decided about the machine of the open new thread.
pub struct Facts {
    /// The machines that have its project, by name.
    pub machines: Vec<Choice>,
    /// "Auto balance" can be chosen.
    pub offered: bool,
    /// It is on: the words on the button are the automatic ones.
    pub auto: bool,
    /// No machine has been chosen yet.
    pub needs: bool,
    /// Loads are still asked.
    pub pending: bool,
    /// No machine can be chosen, and asking one failed.
    pub failed: bool,
    /// The machine it goes to is being asked for a folder.
    pub preparing: bool,
    /// Attached files or other things that only this machine has keep the thread here.
    pub held: bool,
}

impl Facts {
    /// The words of the button that opens the list (`autoEnvironmentLabel`).
    #[must_use]
    pub fn label(&self) -> String {
        if self.preparing {
            return "Preparing machine\u{2026}".to_owned();
        }
        if !self.auto {
            let current = self.machines.iter().find(|one| one.current);
            return current.map(|one| one.label.clone()).unwrap_or_default();
        }
        match () {
            () if !self.needs => "Auto balance",
            () if self.pending => "Checking machines…",
            () if self.failed => "Auto balance unavailable",
            () => "Auto balance",
        }
        .to_owned()
    }
}

impl App {
    /// What this device chose.
    #[must_use]
    pub fn balancing(&self) -> Balancing {
        let kept = self.spread.chosen.clone();
        kept.unwrap_or_else(|| self.store.balancing())
    }

    fn change_balancing(&mut self, change: impl FnOnce(&mut Balancing)) {
        let mut chosen = self.balancing();
        change(&mut chosen);
        self.spread.chosen = Some(chosen.clone());
        // A scene's choices are its own: nothing of it is written.
        let scene = self
            .main()
            .is_some_and(|main| matches!(main.server, Server::Scripted(_)));
        if scene {
            return;
        }
        let written = self.store.keep_balancing(&chosen);
        if let (Err(error), Some(main)) = (written, self.main_mut()) {
            main.notify(Notice::error("Not saved").text(error.to_string()));
        }
    }

    pub fn set_balancing(&mut self, on: bool) {
        self.change_balancing(|chosen| chosen.enabled = on);
        self.tell_balancing(on);
    }

    pub fn set_load_preference(&mut self, environment: &str, weight: u8) {
        self.change_balancing(|chosen| {
            chosen.weights.insert(environment.to_owned(), weight);
        });
    }

    /// What a scene's device chose, without a file.
    pub(crate) fn assume_balancing(&mut self, chosen: Balancing) {
        self.spread.chosen = Some(chosen);
        self.tell_balancing(true);
    }

    fn tell_balancing(&mut self, on: bool) {
        if let Some(main) = self.main_mut() {
            main.spread.on = on;
        }
        for (_, main) in self.machines.parked_mut() {
            main.spread.on = on;
        }
    }

    /// Every server's screen, with its environment, the one with the keyboard first, also while
    /// another one is drawn.
    pub(crate) fn all_screens(&self) -> impl Iterator<Item = (&str, &Main)> {
        let shown = self.machines.current.as_deref().zip(self.front_main());
        shown.into_iter().chain(self.machines.every_parked_by_id())
    }

    pub(crate) fn machine_name(&self, environment: &str, main: &Main) -> String {
        let mut known = self.machines.known.iter();
        let known = known.find(|one| one.environment_id == environment);
        let screen = self.screen_of(environment);
        screen
            .map(|one| one.environment.clone())
            .unwrap_or_else(|| {
                known.map_or_else(|| main.environment.clone(), |one| one.label.clone())
            })
    }

    /// The machine of this screen and whether it is connected, where another one is known: with one
    /// machine there is nothing to tell apart.
    pub(crate) fn only_machine(&self, main: &Main) -> Option<(String, bool)> {
        self.several_servers().then(|| {
            let connected = matches!(main.view.connection, Connection::Connected { .. });
            (self.machine_name(self.shown_server(), main), connected)
        })
    }

    /// The machines that have this project of this server, by name; only itself where there is no
    /// other, and none for the folder of threads without a project.
    pub(super) fn machines_with_that_of(&self, shown: &str, project: &str) -> Vec<Choice> {
        let screen = self.server_screen(shown);
        if screen.and_then(|main| main.project(project).map(|one| main.is_scratch(&one)))
            != Some(false)
        {
            return Vec::new();
        }
        let lists: Vec<(&str, &Main)> = self.all_screens().collect();
        let projects = (lists.iter()).map(|(id, main)| (*id, main.view.shell.projects.as_slice()));
        let rules = screen.map(Main::grouping_rules).unwrap_or_default();
        let all = groups(projects, shown, &rules);
        let group = all.iter().find(|group| {
            let mut members = group.members.iter();
            members.any(|one| one.server == shown && one.project.id == project)
        });
        let Some(group) = group else {
            return Vec::new();
        };
        let mut machines: Vec<Choice> = Vec::new();
        // The open project stands for its own machine.
        let own =
            (group.members.iter()).filter(|one| one.server == shown && one.project.id == project);
        for member in own.chain(group.members.iter()) {
            if machines.iter().any(|one| one.environment == member.server) {
                continue;
            }
            let Some((_, main)) = lists.iter().find(|(id, _)| *id == member.server) else {
                continue;
            };
            machines.push(Choice {
                environment: member.server.to_owned(),
                project: member.project.id.clone(),
                label: self.machine_name(member.server, main),
                connected: matches!(main.view.connection, Connection::Connected { .. }),
                current: member.server == shown,
            });
        }
        machines.sort_by(|a, b| {
            (a.label.to_lowercase().cmp(&b.label.to_lowercase()))
                .then_with(|| a.environment.cmp(&b.environment))
        });
        machines
    }

    pub(crate) fn screen_of(&self, environment: &str) -> Option<&Main> {
        let mut screens = self.all_screens();
        screens
            .find(|(id, _)| *id == environment)
            .map(|(_, main)| main)
    }

    /// The screen of a paired server, shown or not.
    pub fn screen_of_mut(&mut self, environment: &str) -> Option<&mut Main> {
        if self.machines.current.as_deref() == Some(environment) {
            return self.main_mut();
        }
        self.machines.parked_main(environment)
    }

    /// The machines a new thread of this project may be given to (`eligibleEnvironmentIds`). The
    /// web app also takes one that has the account and not the model, and starts there with
    /// another model: here only one that has what is shown.
    fn eligible<'a>(&self, machines: &'a [Choice], chosen: &Balancing) -> Vec<&'a Choice> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let Some(selection) = main.selection() else {
            return Vec::new();
        };
        let catalog = main.catalog();
        let Some(provider) = catalog.provider(&selection.instance_id) else {
            return Vec::new();
        };
        let mut eligible: Vec<&Choice> = (machines.iter())
            .filter(|one| one.connected && chosen.weight(&one.environment) > 0)
            .filter(|one| {
                self.screen_of(&one.environment).is_some_and(|there| {
                    let config = there.settings.config().value();
                    let instance = Some(selection.instance_id.as_str());
                    spread::usable(config, &one.project, instance, &provider.driver)
                        && (one.current || there.catalog().has(&selection))
                })
            })
            .collect();
        // By name, as they already are.
        eligible.dedup_by(|a, b| a.environment == b.environment);
        eligible
    }

    fn choose_among(&self, eligible: &[&Choice], chosen: &Balancing) -> Option<String> {
        let candidates: Vec<Candidate> = eligible
            .iter()
            .filter_map(|one| {
                let main = self.screen_of(&one.environment)?;
                let load = &main.spread.load;
                Some(Candidate {
                    environment: &one.environment,
                    resources: load.resources,
                    received_at: load.received,
                    weight: f64::from(chosen.weight(&one.environment)),
                    always_on: main.settings.config().value()["environment"]["alwaysOn"] != false,
                })
            })
            .collect();
        spread::choose(&candidates, self.time()).map(str::to_owned)
    }

    /// What holds for the open new thread. None where there is none.
    #[must_use]
    pub fn spread_facts(&self) -> Option<Facts> {
        let main = self.main()?;
        let draft = main.new_draft()?;
        let scratch = main.draft_is_scratch();
        let machines = if scratch {
            self.machines_without_project()
        } else {
            self.machines_with_that_of(self.shown_server(), &draft.row.project_id)
        };
        let chosen = self.balancing();
        let offered = chosen.enabled && machines.len() > 1 && !scratch;
        let route = &draft.route;
        let held = main.holds_the_draft_here();
        let own_base = { draft.base.as_ref() }
            .is_some_and(|base| route.carried_base.as_deref() != Some(base.name.as_str()));
        let auto = offered
            && !route.manual
            && !chosen.manual.contains(&draft.row.id)
            && (!held || route.balanced.is_some())
            && !own_base
            && draft.worktree.is_none();
        let connected = |environment: &String| {
            let mut machines = machines.iter();
            machines.any(|one| one.environment == *environment && one.connected)
        };
        let needs = auto
            && route
                .balanced
                .as_ref()
                .is_none_or(|balanced| !held && !connected(balanced));
        let (mut pending, mut failed) = (false, false);
        if needs {
            let now = self.time();
            let eligible = self.eligible(&machines, &chosen);
            let loads = eligible
                .iter()
                .filter_map(|one| self.screen_of(&one.environment));
            let loads: Vec<&Load> = loads.map(|main| &main.spread.load).collect();
            pending = loads.iter().any(|load| load.pending(now));
            failed = !pending
                && self.choose_among(&eligible, &chosen).is_none()
                && loads.iter().any(|load| load.failed);
        }
        Some(Facts {
            machines,
            offered,
            auto,
            needs,
            pending,
            failed,
            preparing: route.preparing,
            held,
        })
    }

    /// Drops what is known of these machines' load, and the question under way, so that they
    /// are asked again: a send and a fresh choice are not decided on answers from before them.
    /// The clock cannot tell those apart when both fall on the same millisecond.
    fn forget_loads(&mut self, environments: &[String]) {
        for environment in environments {
            if let Some(main) = self.screen_of_mut(environment) {
                let last = main.spread.load.last;
                // The numbers go on, so that an older answer changes nothing.
                main.spread.load = Load {
                    last,
                    ..Load::default()
                };
            }
        }
    }

    /// Asks these machines for their load where what is known is older than `since`.
    fn ask_loads(&mut self, environments: &[String], since: Millis) {
        let now = self.time();
        for environment in environments {
            let Some(main) = self.screen_of_mut(environment) else {
                continue;
            };
            let load = &mut main.spread.load;
            if let Some((_, at)) = load.asked {
                if now - at < spread::PATIENCE {
                    continue;
                }
                // Not answered in time.
                load.asked = None;
                load.failed = true;
                load.resources = None;
                load.received = Some(now);
                continue;
            }
            if load.received.is_some_and(|received| received >= since) {
                continue;
            }
            load.last += 1;
            let number = load.last;
            load.asked = Some((number, now));
            let call = Call::read(spread::RESOURCES, json!({}));
            main.call(call, move |main, answer| {
                let load = &mut main.spread.load;
                if load.asked.is_none_or(|(asked, _)| asked != number) {
                    return;
                }
                load.asked = None;
                load.resources = answer.ok().as_ref().and_then(Resources::read);
                load.failed = load.resources.is_none();
                load.came = true;
            });
        }
    }

    /// Looks at the open new thread: asks for loads, gives it a machine, and lets a send that
    /// waited for that go out. Runs after anything that may have changed one of them.
    pub(crate) fn spread_tick(&mut self, tx: &mut Tx) -> bool {
        let chosen = self.balancing();
        // Read once.
        self.spread.chosen = Some(chosen.clone());
        let on = chosen.enabled;
        self.tell_balancing(on);
        let now = self.time();
        if let Some(main) = self.main_mut() {
            main.spread.stamp(now);
        }
        for (_, main) in self.machines.parked_mut() {
            main.spread.stamp(now);
        }
        // A send that waits in a new thread that is no longer shown does not go out unseen.
        for (_, main) in self.machines.parked_mut() {
            main.drop_unseen_sends();
        }
        if let Some(main) = self.main_mut() {
            main.drop_unseen_sends();
        }
        let mut changed = self.look_at_draft(&chosen, tx);
        // Those that wait in another pane, also of another server: a press beside loses no send.
        for pane in self.panes_with_waiting_sends() {
            changed |= act_in(self, pane, |app| app.look_at_draft(&chosen, tx));
        }
        changed
    }

    fn panes_with_waiting_sends(&self) -> Vec<PaneId> {
        let parked = self.machines.parked_screens().filter(|main| !main.aside);
        let waits = |main: &Main| {
            let waits = |main: &Main| {
                let draft = main.new_draft()?;
                draft.route.wanted.as_ref().map(|_| main.pane())
            };
            main.of_all_panes(waits)
        };
        let all = self.main().into_iter().chain(parked).flat_map(waits);
        all.flatten().collect()
    }

    /// [`App::spread_tick`] of one pane.
    fn look_at_draft(&mut self, chosen: &Balancing, tx: &mut Tx) -> bool {
        let now = self.time();
        let Some(main) = self.main_mut() else {
            return false;
        };
        let away = main.beside.behind || !main.is_front();
        // The first look at a send that waits.
        let mut pressed = false;
        if let Some(wanted) = main
            .open_draft_mut()
            .and_then(|one| one.route.wanted.as_mut())
        {
            pressed = wanted.at.is_none();
            wanted.at.get_or_insert(now);
        }
        let Some(draft) = main.new_draft().filter(|one| one.stage == Stage::Writing) else {
            return false;
        };
        // It goes to the machine that was chosen by hand.
        if draft.route.preparing {
            return false;
        }
        let id = draft.row.id.clone();
        let has_refs = draft.refs.is_some();
        let since = draft.route.wanted.as_ref().and_then(|wanted| wanted.at);
        let spoken = draft.route.wanted.as_ref().is_some_and(|one| one.spoken);
        // Nothing is moved from under somebody who works in another pane.
        if away && since.is_none() {
            return false;
        }
        let Some(facts) = self.spread_facts() else {
            return false;
        };
        let eligible: Vec<String> = (self.eligible(&facts.machines, chosen).iter())
            .map(|one| one.environment.clone())
            .collect();
        let mut changed = false;
        // A send before any machine was chosen is not held back: it is said why it did not go.
        if facts.needs
            && since.is_some()
            && !spoken
            && let Some(main) = self.main_mut()
            && main.take_wanted().is_some()
        {
            let (title, says) = spread::warning(facts.pending);
            main.notify(Notice::warning(title).text(says));
            return true;
        }
        if facts.needs || (facts.auto && since.is_some() && !facts.held) {
            // A send is decided on answers asked for it; else on any that is still fresh.
            let sending = since.is_some();
            let since = since.unwrap_or(now - spread::FRESH);
            if pressed {
                self.forget_loads(&eligible);
            }
            self.ask_loads(&eligible, since);
            tx.wake_at_unix_key(WAKE, now + spread::PATIENCE);
            let waiting = eligible.iter().any(|one| {
                let load = self.screen_of(one).map(|main| &main.spread.load);
                load.is_some_and(|load| load.asked.is_some() || load.received < Some(since))
            });
            if waiting {
                return false;
            }
            let eligible: Vec<&Choice> = (facts.machines.iter())
                .filter(|one| eligible.contains(&one.environment))
                .collect();
            let pick = self.choose_among(&eligible, chosen);
            let target = pick.and_then(|pick| {
                let mut all = facts.machines.iter();
                all.find(|one| one.environment == pick).cloned()
            });
            // To move it would take the keyboard from the pane that has it by now, so what waits
            // beside that starts where it was written, if that machine may be taken at all.
            let own = { eligible.iter() }.find(|one| one.current);
            let target = match target {
                Some(there) if away && !there.current => own.map(|one| Choice::clone(one)),
                target => target,
            };
            let Some(target) = target else {
                if sending
                    && let Some(main) = self.main_mut()
                    && main.take_wanted().is_some()
                {
                    let (title, says) = spread::warning(false);
                    main.notify(Notice::warning(title).text(says));
                    return true;
                }
                tx.wake_at_unix_key(WAKE, now + spread::FRESH);
                return false;
            };
            if let Some(draft) = self.main_mut().and_then(Main::open_draft_mut) {
                draft.route.balanced = Some(target.environment.clone());
                changed = true;
            }
            if !target.current {
                self.move_draft(&id, &target, Goes::ByLoad, tx);
                // What it does next waits for the branches of the other machine.
                return true;
            }
        }
        let Some(main) = self.main_mut() else {
            return changed;
        };
        let Some(draft) = main.open_draft_mut() else {
            return changed;
        };
        if let Some(wanted) = &draft.route.wanted {
            // The branch to start from is the other machine's: it is waited for a while.
            let at = wanted.at.unwrap_or(now);
            if !has_refs && now - at < spread::PATIENCE {
                tx.wake_at_unix_key(WAKE, at + spread::PATIENCE);
                return changed;
            }
            let Some(wanted) = draft.route.wanted.take() else {
                return changed;
            };
            if wanted.words != main.draft_words() {
                main.notify(Notice::warning("Your message changed, so it wasn't sent."));
                return true;
            }
            if !main.keep_access_within(wanted.access) {
                main.notify(Notice::warning("Not sent").text(
                    "This machine would give the agent more access than was shown. \
                     Choose an access, then send again.",
                ));
                return true;
            }
            if let Some(draft) = main.open_draft_mut() {
                draft.route.cleared = true;
            }
            main.send_then(tx, wanted.queue, wanted.then);
            if let Some(draft) = main.open_draft_mut() {
                draft.route.cleared = false;
            }
            changed = true;
        }
        changed
    }

    /// "Auto balance" was chosen in the list.
    pub fn choose_auto_machine(&mut self, tx: &mut Tx) {
        let Some(facts) = self.spread_facts() else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.threads.menu = None;
            composer::focus(main, tx);
            if facts.held {
                main.notify(Notice::warning("Keep attachments on this machine").text(
                    "Remove attachments before choosing automatic routing, then attach them \
                         on the selected machine.",
                ));
                return;
            }
        }
        let Some(id) = self.main().and_then(|main| main.new_draft()) else {
            return;
        };
        let id = id.row.id.clone();
        self.stop_moving_draft();
        self.change_balancing(|chosen| {
            chosen.manual.remove(&id);
        });
        if let Some(draft) = self.main_mut().and_then(Main::open_draft_mut) {
            draft.worktree = None;
            draft.route = Route {
                carried_base: draft.base.as_ref().map(|base| base.name.clone()),
                ..Route::default()
            };
        }
        // Fresh answers for a fresh choice.
        let all = facts.machines.iter().map(|one| one.environment.clone());
        let all: Vec<String> = all.collect();
        let now = self.time();
        self.forget_loads(&all);
        self.ask_loads(&all, now);
        self.spread_tick(tx);
    }

    /// A machine was chosen in the list.
    pub fn choose_machine(&mut self, environment: &str, tx: &mut Tx) {
        let Some(facts) = self.spread_facts() else {
            return;
        };
        let mut all = facts.machines.into_iter();
        let Some(target) = all.find(|one| one.environment == environment) else {
            return;
        };
        let Some(main) = self.main_mut() else {
            return;
        };
        main.threads.menu = None;
        composer::focus(main, tx);
        let Some(id) = main.open_draft_mut().map(|draft| draft.row.id.clone()) else {
            return;
        };
        // Refused before anything says that it was moved.
        if !target.current && !main.may_lift(&id) {
            return;
        }
        self.stop_moving_draft();
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(draft) = main.open_draft_mut() else {
            return;
        };
        draft.route = Route {
            manual: true,
            ..Route::default()
        };
        self.change_balancing(|chosen| chosen.hold(&id));
        if target.project.is_empty() {
            self.go_without_project_on(target.environment, tx);
        } else if !target.current {
            self.move_draft(&id, &target, Goes::ByHand, tx);
        }
    }

    /// Another project for the open new thread, of whichever server (`selectProject`). What is
    /// written goes along; without that the project's own empty new thread is opened.
    pub(crate) fn choose_project_on(&mut self, server: &str, project: &str, tx: &mut Tx) {
        let here = server == self.shown_server();
        self.stop_moving_draft();
        let Some(main) = self.main_mut() else {
            return;
        };
        main.threads.menu = None;
        // The list had the keyboard, and the thread may have to stay.
        composer::focus(main, tx);
        if here {
            main.choose_project(project);
            composer::focus(main, tx);
            return;
        }
        self.take_draft_to(server, project, Goes::Elsewhere, tx);
    }

    /// The open new thread goes on in a project of another server.
    pub(super) fn take_draft_to(&mut self, server: &str, project: &str, goes: Goes, tx: &mut Tx) {
        let Some(main) = self.main() else {
            return;
        };
        let Some(draft) = main.new_draft().filter(|one| one.stage == Stage::Writing) else {
            return;
        };
        let (id, holds) = (draft.row.id.clone(), main.holds_content(draft));
        let taken = || {
            let there = self.server_screen(server);
            there.is_some_and(|there| there.empty_draft(project, None).is_some())
        };
        if !holds && taken() {
            self.open_there(server, tx, |main| main.new_thread_in(project));
            composer::focus_shown(self, tx);
            return;
        }
        let target = Choice {
            environment: server.to_owned(),
            project: project.to_owned(),
            label: String::new(),
            connected: true,
            current: false,
        };
        self.move_draft(&id, &target, goes, tx);
    }

    /// Takes the open new thread to a project of another machine.
    fn move_draft(&mut self, id: &str, target: &Choice, goes: Goes, tx: &mut Tx) {
        // Without the project there it stays here, with its words.
        let there = self.machines.parked(&target.environment);
        if there.is_none_or(|there| there.project(&target.project).is_none()) {
            return;
        }
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(mut carried) = main.lift_draft(id, goes == Goes::ByLoad) else {
            return;
        };
        if goes == Goes::Elsewhere {
            // Where it was to work was said of the project it leaves.
            let placed = &mut carried.placed;
            (placed.mode, placed.base, placed.from_origin) = (None, None, None);
            placed.route.balanced = None;
        }
        self.there(&target.environment, |main| {
            main.land_draft(&target.project, carried);
        });
        let Some(main) = self.main() else {
            return;
        };
        composer::focus(main, tx);
        tx.wake_at_unix_key(WAKE, self.time());
    }
}

impl Main {
    /// An access picked while a send waits is what that send goes out with.
    pub(crate) fn waiting_send_has_access(&mut self, thread: &str, access: &'static str) {
        let draft = self.threads.draft_mut(thread);
        if let Some(wanted) = draft.and_then(|draft| draft.route.wanted.as_mut()) {
            wanted.access = Some(access);
        }
    }
}

impl Main {
    /// The pins the open list of machines is ordered by.
    pub(crate) fn run_on_pins(&self) -> &[String] {
        &self.spread.held_pins
    }

    /// Something only this machine has goes with the new thread.
    fn holds_the_draft_here(&self) -> bool {
        let Some(draft) = self.new_draft() else {
            return false;
        };
        let id = &draft.row.id;
        !self.pictures().is_empty()
            || !self.files().is_empty()
            // A move would cut the person off.
            || self.is_dictating_for(id)
            || self.stays_behind(id).is_some()
            || self.awaits_checkout(id)
            || draft.checkout.is_some()
            || draft.several.is_some()
            || self.message_context(id, &self.draft_words()).is_some()
            // Its record names this machine's thread.
            || self.with_thread_context(None, &self.draft_words()).is_some()
    }

    /// The machine that was chosen for the new thread is not ready: it is not sent, and says why
    /// (`readPendingEnvironmentChange`).
    pub(super) fn machine_is_preparing(&mut self) -> bool {
        let preparing = self.new_draft().is_some_and(|draft| draft.route.preparing);
        if preparing {
            let notice = Notice::info("Preparing machine");
            self.notify(notice.text("Send the message once the new thread is there."));
        }
        preparing
    }

    /// Whether a send of the new thread goes now: else it waits until the machine is looked at.
    pub(super) fn machine_settled(&mut self, queue: bool, then: Option<Then>) -> bool {
        if !self.spread.on {
            return true;
        }
        let words = self.draft_words();
        let access = self.access();
        let Some(draft) = self.open_draft_mut() else {
            return true;
        };
        if draft.route.manual || draft.route.cleared {
            return true;
        }
        if draft.route.wanted.is_some() {
            self.notify(Notice::info("Still sending your previous message."));
            return false;
        }
        draft.route.wanted = Some(Wanted {
            at: None,
            queue,
            then,
            words,
            access,
            spoken: false,
        });
        false
    }

    /// The new thread gets at most the access that was shown when it was sent: the machine it came
    /// to may have a wider one, or have been given one meanwhile. A narrower one counts. False
    /// where the provider has none that is narrow enough.
    fn keep_access_within(&mut self, shown: Option<&'static str>) -> bool {
        let Some(id) = self.new_draft().map(|draft| draft.row.id.clone()) else {
            return true;
        };
        // Until this machine has told its settings nothing starts here.
        let Some(shown) = shown.filter(|_| self.knows_access(&id)) else {
            return true;
        };
        let above = |main: &Self| main.access().is_some_and(|now| is_access_above(now, shown));
        if above(self) {
            self.field.chosen.entry(id).or_default().access = Some(shown);
        }
        !above(self)
    }

    /// The send that waits now was pressed while the words were being said.
    pub(super) fn waits_for_spoken_words(&mut self) {
        let draft = self.open_draft_mut();
        if let Some(wanted) = draft.and_then(|draft| draft.route.wanted.as_mut()) {
            wanted.spoken = true;
        }
    }

    fn take_wanted(&mut self) -> Option<Wanted> {
        self.open_draft_mut()?.route.wanted.take()
    }

    fn drop_unseen_sends(&mut self) {
        let seen = if self.aside {
            Vec::new()
        } else {
            self.of_all_panes(|main| {
                let draft = main.new_draft()?;
                (draft.stage == Stage::Writing).then(|| draft.row.id.clone())
            })
        };
        let seen: Vec<String> = seen.into_iter().flatten().collect();
        if self.drop_wanted_drafts(&seen) {
            self.notify(Notice::warning("Not sent").text(
                "The message was waiting for a machine to be chosen. Its words are still there.",
            ));
        }
    }

    pub fn open_machine_menu(&mut self) {
        // Its rows are held in the order they have now: a pin does not move one while it is open.
        self.spread.held_pins = self.pinned_machines();
        self.open_draft_menu(Menu::Machine);
    }
}

/// A new thread on its way to another machine.
pub(super) struct Carried {
    pub(super) id: String,
    /// The tab it had.
    pub(super) tab: Option<String>,
    pub(super) words: rune::TextEdit,
    pub(super) placed: Placed,
    pub(super) model: Option<ModelSelection>,
    pub(super) access: Option<&'static str>,
    pub(super) pictures: Vec<talia_native_client::send::Picture>,
    pub(super) files: Vec<talia_native_client::places::files::File>,
    /// The terminal lines, threads and other things that the words link to.
    pub(super) records: Vec<Value>,
    pub(super) comments: Vec<Record>,
}

impl Main {
    /// Why the new thread cannot leave now: something of it would not come along.
    fn stays_behind(&self, id: &str) -> Option<&'static str> {
        if self.pictures_coming(id) > 0 {
            Some("Wait for the picture or file to be ready.")
        } else if self.files_coming(id) > 0 {
            Some("Wait for the dropped thread to be read.")
        } else if self.awaits_spoken_words(id) {
            Some("Wait for the words of your recording.")
        } else if self.writes_line_comment(id) {
            Some("Finish or cancel your comment first.")
        } else {
            None
        }
    }

    /// Says why where it cannot.
    fn may_lift(&mut self, id: &str) -> bool {
        let why = self.stays_behind(id);
        if let Some(why) = why {
            self.notify(Notice::info(why));
        }
        why.is_none()
    }

    /// Takes the new thread off this server's screen, with what was written and attached.
    fn lift_draft(&mut self, id: &str, by_load: bool) -> Option<Carried> {
        if self.thread_id() != Some(id) {
            return None;
        }
        if !self.may_lift(id) {
            return None;
        }
        self.leave_checkout(id);
        self.finish_recording_of(id);
        // Its tab goes on with it, as the web app's does.
        let tab = self.tab_of(id).map(|tab| tab.id.clone());
        let shown = self.selection().map(std::borrow::Cow::into_owned);
        // First of all that goes: without it nothing is taken from here.
        let mut placed = self.remove_draft(id)?;
        // What the words link to goes with them, and is read before anything here is forgotten.
        let text = self.draft_words();
        let mut records = self.context_records(&text);
        // A thread of this server is known by its id here alone: its record names the server.
        if let Some(threads) = self.with_thread_context(None, &text) {
            records.extend(threads["records"].as_array().into_iter().flatten().cloned());
        }
        let comments = self.take_line_comments(id, &text);
        let words = std::mem::take(&mut self.draft);
        let pictures = self.field.take(id);
        let files = self.take_files(id);
        // The other machine is sent each file anew: this one's copy goes.
        self.release_sent_anew(&files);
        let chosen = self.field.chosen.remove(id);
        self.leave_thread();
        self.drafts.remove(id);
        self.forget_unsent(id);
        // Only an access that was picked goes along; else it is the other machine's own.
        let (mut model, access) = chosen.map_or((None, None), |one| (one.model, one.access));
        placed.brought = None;
        // Nobody chose that machine, and a send that waits starts there at once: it runs with what
        // was shown here, also with the options that went without saying.
        if by_load && let Some(mut shown) = shown.filter(|one| !one.model.is_empty()) {
            let options = many::complete(self.server_config().value(), &shown);
            shown.options = options.unwrap_or(shown.options);
            if model.is_some() {
                model = Some(shown);
            } else {
                placed.brought = Some(shown);
            }
        }
        Some(Carried {
            id: id.to_owned(),
            tab,
            words,
            placed,
            model,
            access,
            pictures,
            files,
            records,
            comments,
        })
    }

    /// Puts it on this server's screen, as a new thread of this project.
    fn land_draft(&mut self, project: &str, carried: Carried) {
        let Carried {
            id,
            tab,
            words,
            mut placed,
            model,
            access,
            pictures,
            mut files,
            records,
            comments,
        } = carried;
        placed.route.carried_base = placed.base.as_ref().map(|base| base.name.clone());
        let chosen_several = placed.several.take();
        if !self.adopt_draft(project, &id, placed, tab.as_deref()) {
            return;
        }
        self.draft = words;
        self.keep_records(records);
        self.restore_line_comments(&id, comments);
        self.field.give_back(&id, pictures);
        for picture in self.field.pictures.get(&id).cloned().unwrap_or_default() {
            self.make_thumbnail(&picture);
        }
        if model.is_some() || chosen_several.is_some() || access.is_some() {
            let model = self.keep_models(project, &id, model, chosen_several);
            let chosen = crate::field::Chosen {
                model,
                access,
                save: crate::field::Save::Not,
            };
            self.field.chosen.insert(id.clone(), chosen);
        }
        // The other server does not have them.
        for file in &mut files {
            file.upload = Upload::UnderWay;
        }
        let tags = self.restore_files(&id, files);
        for tag in tags {
            self.upload_file(id.clone(), tag);
        }
    }
}

impl Main {
    /// The chosen model, or the several, of a new thread that came from another machine: those
    /// this one has. One it does not have, or whose account the project has off here, is named, so
    /// that the message does not go out with another in its place unseen. One that is chosen alone
    /// stays the choice where only its account is off: [`Main::moved`] then looks for another, first
    /// of its program. Returns the model that is chosen alone.
    fn keep_models(
        &mut self,
        project: &str,
        id: &str,
        model: Option<ModelSelection>,
        several: Option<Vec<ModelSelection>>,
    ) -> Option<ModelSelection> {
        // Nothing is known of the models of a server that has not told them yet.
        let known = !self.catalog().providers.is_empty();
        let config = self.server_config().value();
        let told = config["providers"].as_array().filter(|all| !all.is_empty());
        let is_there = |one: &ModelSelection| {
            told.is_none_or(|all| all.iter().any(|it| it["instanceId"] == *one.instance_id))
        };
        // Asked before the catalog, which has no models of an account that is off for everybody.
        let is_off = |one: &ModelSelection| {
            is_there(one) && !spread::offers(config, project, &one.instance_id)
        };
        let has = |one: &ModelSelection| {
            is_there(one) && !is_off(one) && (!known || self.catalog().has(one))
        };
        let wanted = several.as_deref().unwrap_or(model.as_slice());
        let names = |which: &dyn Fn(&ModelSelection) -> bool| {
            let which = wanted.iter().filter(|one| which(one));
            let names: Vec<&str> = which.map(|one| self.model_name(one)).collect();
            names.join(", ")
        };
        let strange = names(&|one| !is_there(one));
        let gone = names(&|one| is_there(one) && !is_off(one) && !has(one));
        let off = names(&is_off);
        let mut model = model.filter(|one| has(one) || is_off(one));
        let several = several.map(|several| {
            let left = several.into_iter().filter(|one| has(one));
            left.collect::<Vec<_>>()
        });
        let several = match several {
            Some(mut left) if left.len() < 2 => {
                model = left.pop().or(model);
                None
            }
            several => several,
        };
        if let Some(draft) = self.threads.draft_mut(id) {
            draft.several = several;
        }
        let mut said = Vec::new();
        if !strange.is_empty() {
            said.push(format!(
                "This machine does not have the account of {strange}."
            ));
        }
        if !gone.is_empty() {
            said.push(format!("This machine does not have {gone}."));
        }
        if !off.is_empty() {
            said.push(format!(
                "The account of {off} is off for this project here."
            ));
        }
        if !said.is_empty() {
            let text = said.join(" ");
            self.notify(Notice::warning("Check the model before sending").text(text));
        }
        model
    }
}

impl App {
    /// The machines of the settings' list: every paired server.
    #[must_use]
    pub(crate) fn balanced_machines(&self) -> Vec<(String, String)> {
        if !matches!(self.screen, Screen::Main(_)) {
            return Vec::new();
        }
        let mut machines: HashMap<&str, String> = HashMap::new();
        for (id, main) in self.all_screens() {
            machines.insert(id, self.machine_name(id, main));
        }
        for one in &self.machines.known {
            machines.insert(&one.environment_id, one.label.clone());
        }
        let mut machines: Vec<(String, String)> = machines
            .into_iter()
            .map(|(id, label)| (id.to_owned(), label))
            .collect();
        machines.sort_by(|a, b| (&a.1, &a.0).cmp(&(&b.1, &b.0)));
        machines
    }
}
