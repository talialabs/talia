//! The settings of every connected server at once ("All environments" of the web app's settings,
//! `scopedSettings.ts`). The page is drawn from the shown server and a change is made there as
//! ever; the same change is then made on the others, each from its own settings
//! (`talia_native_client::everywhere`). A server that is not connected does not get it, and while
//! the shown one is not, another stands for all (`app/settings_scope.rs`). Which
//! settings are not the same everywhere stands at their rows, with the button that makes them so.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use talia_native_client::Call;
use talia_native_client::catalog::Catalog;
use talia_native_client::connection::State as Connection;
use talia_native_client::everywhere::{self, Change, Other, Varied};
use talia_native_client::preferences;
use talia_native_client::project_accounts;
use talia_native_client::project_setup::ACCESS;
use talia_native_client::settings::UPDATE;
use talia_native_client::text_generators::Generator;
use talia_native_client::wire::ModelSelection;
use talia_native_client::writers;

use super::access_copies::is_access;
use super::device_settings::Tool;
use super::model_picker::Job;
use super::notices::Notice;
use super::settings::Page;
use super::settings_scope::Remembered;
use super::shortcuts::settings::SharedBinding;
use super::upkeep::{changes_a_run, maybe_done};
use super::{App, Main, Screen};

/// The pages whose settings are those of all servers, unless one is picked. The other pages of a
/// server are about one: its accounts, its secrets, its tools.
pub(crate) const SHARED: &[Page] = &[
    Page::Home,
    Page::Threads,
    Page::Browser,
    Page::SourceControl,
    Page::Voice,
    Page::Labs,
    Page::Keybindings,
    Page::Devices,
    Page::Worktrees,
    Page::Maintenance,
];

const NOT_SAVED: &str = "Setting not saved";
const NO_MODEL: &str = "This model is unavailable there. Select that environment to choose its \
                        model separately.";
const NO_RULES: &str = "The project has no cleanup rules of its own there. Choose Custom first.";
const NOT_KNOWN: &str = "This environment does not support this setting. Update it.";

/// What another server that gets what is changed on the page can take.
pub(crate) struct Elsewhere {
    pub(crate) name: String,
    catalog: Arc<Catalog>,
    generators: Vec<Generator>,
    /// The accounts that cannot do a job.
    cannot: Vec<(Job, String)>,
    /// The single models that write no text, each with its account.
    mute: Vec<(String, String)>,
    /// The accounts that are off there for the page's project, or for all.
    off: Vec<String>,
    /// It can clone a folder, as only a Mac can.
    clones: bool,
}

impl Elsewhere {
    /// `project`: the page's project, by its id there.
    fn of(main: &Main, project: Option<&str>) -> Self {
        let providers = main.server_config().value()["providers"].as_array();
        let (mut cannot, mut mute, mut off) = (Vec::new(), Vec::new(), Vec::new());
        let held = main.held_settings();
        for one in providers.into_iter().flatten() {
            let gone = one["availability"] == "unavailable";
            for job in [Job::Agent, Job::Writes, Job::Investigates] {
                let id = one["instanceId"].as_str();
                if let Some(id) = id.filter(|_| gone || !job.is_for(one)) {
                    cannot.push((job, id.to_owned()));
                }
            }
            mute.extend(writers::mute(one));
            if project_accounts::is_off(&held, project.unwrap_or_default(), one) {
                off.extend(one["instanceId"].as_str().map(str::to_owned));
            }
        }
        Self {
            name: main.environment.clone(),
            catalog: Arc::clone(&main.view.catalog),
            generators: main.generators(),
            cannot,
            mute,
            off,
            clones: main.clones_folders(),
        }
    }

    /// Whether an account there has this model.
    fn has(&self, instance: &str, slug: &str) -> bool {
        let provider = self.catalog.provider(instance);
        provider.is_some_and(|one| {
            let mut models = one.models.iter().chain(&one.legacy);
            models.any(|model| model.slug == slug)
        })
    }

    /// Whether the model of the page's machine is there and can do the job: of the same program,
    /// or for a text generator, which `api` is there, behind the same address
    /// (`useScopedModelDisabledReason`). Unlike there, a model that is hidden on that server counts.
    pub(crate) fn can(
        &self,
        job: Job,
        (instance, driver, slug): (&str, &str, &str),
        api: Option<&Generator>,
    ) -> bool {
        let same = self.generators.iter().find(|one| one.id == instance);
        let is_it = |(id, model): &(String, String)| id == instance && model == slug;
        let writes = || job == Job::Agent || !self.mute.iter().any(is_it);
        match (api, same) {
            // Its models are not known from here.
            (Some(api), Some(one)) => {
                one.enabled() && one.kind() == api.kind() && one.base_url() == api.base_url()
            }
            (None, None) => {
                let list = &self.catalog.list;
                let on = list.providers().find(|one| one.instance == instance);
                // One that is not ready lists what it had, as in the web app.
                on.is_some_and(|one| one.driver == driver)
                    && self.has(instance, slug)
                    && writes()
                    && !self.off.iter().any(|id| id == instance)
                    && !{ self.cannot.iter() }.any(|(of, id)| *of == job && id == instance)
            }
            _ => false,
        }
    }
}

impl PartialEq for Elsewhere {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.generators == other.generators
            && self.cannot == other.cannot
            && self.mute == other.mute
            && self.off == other.off
            && self.clones == other.clones
            && Arc::ptr_eq(&self.catalog, &other.catalog)
    }
}

/// A model that is given to other servers, as the one it comes from has it.
struct Asked {
    model: ModelSelection,
    job: Job,
    driver: String,
    api: Option<Generator>,
}

/// What the model under a key of the settings is for.
fn job_of(key: &str) -> Job {
    match key {
        "textGenerationModelSelection"
        | "sourceControlWriterModelSelection"
        | "speechPostProcessingModelSelection" => Job::Writes,
        "reviewGuideModelSelection" => Job::Investigates,
        _ => Job::Agent,
    }
}

/// What a server's screen knows of this.
#[derive(Default)]
pub struct State {
    /// One server was picked: what is changed on the shared pages stays there.
    pub(crate) alone: bool,
    /// Which one, and which project, while the settings are open.
    pub(super) remembered: Remembered,
    /// Changes the others are still to be told of, each with the project it is for.
    outbox: Vec<(Change, Option<String>)>,
    /// The same for the keyboard's bindings.
    bindings: Vec<SharedBinding>,
    /// The same for the switches of the devices, whose tools the server prepares.
    switches: Vec<(Tool, bool)>,
    /// What was not done here of what came from another server's page, and why.
    refused: Vec<(String, String)>,
    /// Changes of the settings that are not answered.
    pub(super) saving: usize,
    /// The names of the servers that also get what is changed on the page.
    others: Vec<String>,
    /// What those have to pick from.
    elsewhere: Vec<Elsewhere>,
    /// Those that have the project and are not there to get it.
    away: Vec<String>,
    varied: BTreeMap<&'static str, Varied>,
    /// The project that was compared, none for all. While a change is not answered nothing is
    /// compared, and the page may be about another by then.
    compared: Option<String>,
    /// The rows whose button was pressed, until the servers have answered and are compared again:
    /// they say that they are saving, not that they differ.
    handed: BTreeSet<String>,
}

impl State {
    /// No server is picked, and no project.
    pub(super) fn forget(&mut self) {
        self.alone = false;
        self.remembered = Remembered::default();
    }
}

impl App {
    /// "All environments" of the picker: the page is about all of them, with the project it was
    /// about.
    pub(crate) fn open_settings_everywhere(&mut self, page: Page) {
        self.commit_settings_page();
        if let Some(main) = self.main_mut() {
            main.everywhere.alone = false;
            main.everywhere.remembered.server = None;
            main.everywhere.remembered.forget_checkout();
            main.open_settings(page);
        }
        self.tend_page_machine();
        self.tend_everywhere();
    }

    /// What is typed on the open page is for whom the page is about now: it is saved before that
    /// changes.
    pub(super) fn commit_settings_page(&mut self) {
        let about = self.main().and_then(Main::settings_about);
        let about = about.unwrap_or(self.fronted()).to_owned();
        if let Some(server) = self.server_mut(&about) {
            server.commit_typed();
        }
    }

    /// Tells the other servers what was changed, says what one of them did not take, and looks at
    /// what is not the same on all. For every `poll`.
    pub(super) fn tend_everywhere(&mut self) -> bool {
        let mut changed = self.hand_out_settings();
        changed |= self.tend_device_hosts();
        changed |= self.tend_cleanup();
        changed |= self.say_refused_settings();
        changed | self.compare_settings()
    }

    /// Makes each change of the settings on the other connected servers.
    pub(super) fn hand_out_settings(&mut self) -> bool {
        let servers = self.all_servers();
        let mut changed = self.hand_out_access();
        for from in &servers {
            let Some(main) = self.server_mut(from) else {
                continue;
            };
            let bindings = std::mem::take(&mut main.everywhere.bindings);
            let switches = std::mem::take(&mut main.everywhere.switches);
            let shared = std::mem::take(&mut main.everywhere.outbox);
            let shared = shared.into_iter().map(|(change, project)| {
                let asked = main.asked_model(&change);
                (change, asked, project)
            });
            for (change, asked, project) in shared.collect::<Vec<_>>() {
                for (to, project) in self.others_with(from, project.as_deref()) {
                    if let Some(main) = self.server_mut(&to) {
                        main.take_shared(&change, asked.as_ref(), project.as_deref());
                        changed = true;
                    }
                }
            }
            for binding in bindings {
                for (to, _) in self.others_with(from, None) {
                    if let Some(main) = self.server_mut(&to) {
                        main.take_shared_binding(binding.clone());
                        changed = true;
                    }
                }
            }
            for (tool, on) in switches {
                for (to, _) in self.others_with(from, None) {
                    if let Some(main) = self.server_mut(&to) {
                        main.take_device_switch(tool, on);
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    /// The other servers that can be told, for a project those that have it, with its id there.
    pub(super) fn others_with(
        &self,
        from: &str,
        project: Option<&str>,
    ) -> Vec<(String, Option<String>)> {
        let there = |id: &str| self.server_screen(id).is_some_and(Main::takes_settings);
        match project {
            Some(project) => (self.copies_of(from, project).into_iter())
                .filter(|one| one.server != from && there(&one.server))
                .map(|one| (one.server, Some(one.project)))
                .collect(),
            None => (self.all_servers().into_iter())
                .filter(|id| id != from && there(id))
                .map(|id| (id, None))
                .collect(),
        }
    }

    fn say_refused_settings(&mut self) -> bool {
        let mut said = Vec::new();
        for id in self.all_servers() {
            let Some(main) = self.server_mut(&id) else {
                continue;
            };
            let mut why = std::mem::take(&mut main.everywhere.refused);
            why.dedup();
            let name = main.environment.clone();
            said.extend(
                why.into_iter()
                    .map(|(what, why)| (format!("{what} on {name}"), why)),
            );
        }
        let any = !said.is_empty();
        if let Some(main) = self.main_mut() {
            for (title, why) in said {
                main.notify(Notice::error(title).text(why));
            }
        }
        any
    }

    fn compare_settings(&mut self) -> bool {
        let Screen::Main(main) = &self.screen else {
            return false;
        };
        // The page may be drawn from another server, which then is the one that is compared.
        let about = main.settings_about().unwrap_or(self.fronted()).to_owned();
        let looked = self.look_at_access(&about);
        self.compare_with(&about) || looked
    }

    fn compare_with(&mut self, about: &str) -> bool {
        let Some(subject) = self.server_screen(about) else {
            return false;
        };
        let compared = subject.shared_project().map(str::to_owned);
        let (others, away, varied, elsewhere) = if subject.shares_settings() {
            let project = subject.shared_project();
            let others = self.others_with(about, project);
            let others: Vec<(&Main, Option<String>)> = others
                .into_iter()
                .filter_map(|(id, project)| Some((self.server_screen(&id)?, project)))
                .collect();
            // Between the answers of two servers they differ for a moment.
            let saving = |main: &Main| main.everywhere.saving > 0;
            if saving(subject) || others.iter().any(|(main, _)| saving(main)) {
                return false;
            }
            let held: Vec<_> = { others.iter() }
                .map(|(main, _)| main.machine_settings())
                .collect();
            let seen: Vec<Other<'_>> = { others.iter().zip(&held) }
                .map(|((main, project), settings)| Other {
                    name: &main.environment,
                    settings: settings.as_ref(),
                    project: project.as_deref(),
                })
                .collect();
            let varied = everywhere::varied(&subject.machine_settings(), project, &seen);
            let names = seen.iter().map(|one| one.name.to_owned()).collect();
            let copies = project.map(|project| self.copies_of(about, project));
            let away = { copies.unwrap_or_default().into_iter() }
                .filter(|one| one.server != about)
                .filter(|one| {
                    !self
                        .server_screen(&one.server)
                        .is_some_and(Main::takes_settings)
                })
                .map(|one| one.machine)
                .collect();
            let elsewhere = others.iter();
            let elsewhere =
                elsewhere.map(|(main, project)| Elsewhere::of(main, project.as_deref()));
            (names, away, varied, elsewhere.collect())
        } else {
            (Vec::new(), Vec::new(), BTreeMap::new(), Vec::new())
        };
        let Some(subject) = self.server_mut(about) else {
            return false;
        };
        let state = &mut subject.everywhere;
        // The answers are in: what is still not the same says so again.
        let was_saving = !std::mem::take(&mut state.handed).is_empty();
        if !was_saving
            && state.others == others
            && state.away == away
            && state.varied == varied
            && state.elsewhere == elsewhere
            && state.compared == compared
        {
            return false;
        }
        state.others = others;
        state.away = away;
        state.varied = varied;
        state.elsewhere = elsewhere;
        state.compared = compared;
        true
    }
}

impl Main {
    fn clones_folders(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["fastWorktreeCheckout"] == true
    }

    /// Whether "Fast worktree checkout" is offered: every server that the switch is for can
    /// clone a folder (`FastWorktreeCheckoutRow`).
    pub(crate) fn offers_fast_checkout(&self) -> bool {
        // The others are those of the page that was last compared, none for a page of one server.
        let others =
            !self.shares_settings() || self.everywhere.elsewhere.iter().all(|one| one.clones);
        // A project has no such switch.
        self.settings_scope().is_none() && self.clones_folders() && others
    }

    /// Whether what is changed on the open page is for every server. Of the page of providers
    /// these are the settings under "Advanced", which are of no account.
    pub(super) fn shares_settings(&self) -> bool {
        match self.settings_page() {
            Some(Page::Providers) => true,
            // What a project has instead of the settings; the rest of its page is its checkout's.
            Some(Page::Projects) => self.project_page().is_some(),
            Some(page) => SHARED.contains(&page) && !self.everywhere.alone,
            None => false,
        }
    }

    /// The project whose own settings the page is about.
    pub(super) fn shared_project(&self) -> Option<&str> {
        if self.settings_page() == Some(Page::Projects) {
            return self.project_page().map(|(_, project)| project.id.as_str());
        }
        self.settings_scope()
    }

    /// Has the other servers told of a change of `project` that is made here now.
    pub(super) fn share(&mut self, change: Change, project: &str) {
        if is_access(&change) {
            self.share_access(change, Some(project.to_owned()));
            return;
        }
        if self.shares_settings() {
            let project = Some(project.to_owned());
            self.everywhere.outbox.push((change, project));
        }
    }

    /// The same for a setting that only all projects share, whichever the page is about.
    pub(super) fn share_for_all(&mut self, change: Change) {
        if is_access(&change) {
            self.share_access(change, None);
            return;
        }
        if self.shares_settings() {
            self.everywhere.outbox.push((change, None));
        }
    }

    /// Has the other servers told of a change of the bindings.
    pub(super) fn share_binding(&mut self, change: SharedBinding) {
        if self.shares_settings() {
            self.everywhere.bindings.push(change);
        }
    }

    /// Has the other servers told of a switch of the devices.
    pub(super) fn share_device_switch(&mut self, tool: Tool, on: bool) {
        if self.shares_settings() {
            self.everywhere.switches.push((tool, on));
        }
    }

    /// Something that came from another server's page was not done here: it is said where that
    /// page is, with this server's name after `what`.
    pub(super) fn refuse_shared(&mut self, what: impl Into<String>, why: impl Into<String>) {
        self.everywhere.refused.push((what.into(), why.into()));
    }

    /// Whether the server is there and has said what its settings are.
    pub(super) fn takes_settings(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
            && self.server_config().settings().is_object()
    }

    /// The model that a change names, if it names one.
    fn asked_model(&self, change: &Change) -> Option<Asked> {
        let (Change::Value { key, .. }, Some(model)) = (change, change.model()) else {
            return None;
        };
        let provider = self.catalog().list.provider(&model.instance_id);
        let mut generators = self.generators().into_iter();
        Some(Asked {
            job: job_of(key),
            driver: provider.map(|one| one.driver.clone()).unwrap_or_default(),
            api: generators.find(|one| one.id == model.instance_id),
            model,
        })
    }

    /// Makes a change here that was made on the page of another server. `asked`: the model it
    /// names, which has to pass here what the lists of that page ask of it.
    fn take_shared(&mut self, change: &Change, asked: Option<&Asked>, project: Option<&str>) {
        let lacks = |asked: &Asked| {
            let Asked { model, job, .. } = asked;
            let wanted = (&*model.instance_id, &*asked.driver, &*model.model);
            !Elsewhere::of(self, project).can(*job, wanted, asked.api.as_ref())
        };
        if asked.is_some_and(lacks) {
            self.refuse_shared(NOT_SAVED, NO_MODEL);
            return;
        }
        if let (Change::Rule { .. }, Some(project)) = (change, project)
            && !everywhere::has_own_rules(&self.machine_settings(), project)
        {
            self.refuse_shared(NOT_SAVED, NO_RULES);
            return;
        }
        self.make_shared(change, project);
    }

    /// The same, whatever this server has: for what a setting starts as.
    pub(super) fn make_shared(&mut self, change: &Change, project: Option<&str>) {
        self.send_shared("Setting", change, project);
    }

    /// The same, with what is named as not saved where the server does not take it.
    pub(super) fn send_shared(
        &mut self,
        subject: &'static str,
        change: &Change,
        project: Option<&str>,
    ) {
        let before = self.machine_settings().into_owned();
        let payload = change.payload(&before, project);
        let held = project.map(|project| {
            let number = self.hold_project_entry(project, &payload);
            (project.to_owned(), number)
        });
        // The next rule is made from this one, also before the answer, and until then nothing is
        // deleted by the rules before it.
        let rule = project.is_none() && changes_a_run(&payload);
        let rule = rule.then(|| self.hold_upkeep(&payload));
        let sent = payload.clone();
        self.everywhere.saving += 1;
        self.call(Call::change(UPDATE, payload), move |main, answer| {
            main.everywhere.saving -= 1;
            if let Some((project, number)) = held {
                main.release_project_entry(&project, number);
            }
            if let Some(number) = rule {
                main.release_upkeep(number);
            }
            match answer {
                Ok(settings) => {
                    if everywhere::dropped(&sent, &before, &settings) {
                        main.refuse_shared(format!("{subject} not saved"), NOT_KNOWN);
                    }
                    main.settings_saved(settings);
                }
                Err(refusal) => {
                    let title = if maybe_done(&refusal) {
                        format!("{subject} may not be saved")
                    } else {
                        format!("{subject} not saved")
                    };
                    main.refuse_shared(title, refusal.text);
                }
            }
            main.sync_fields();
            main.fill_upkeep();
        });
    }

    /// The models of the servers in [`Self::settings_go_to`].
    pub(crate) fn settings_elsewhere(&self) -> &[Elsewhere] {
        &self.everywhere.elsewhere
    }

    /// The servers besides this one that get what is changed on the page.
    #[must_use]
    pub(crate) fn settings_go_to(&self) -> &[String] {
        &self.everywhere.others
    }

    /// The machines that have the project of the page and do not get what is changed: they are not
    /// connected.
    #[must_use]
    pub(crate) fn settings_miss(&self) -> &[String] {
        &self.everywhere.away
    }

    /// Where the setting of a row is not what it is here. None where it is the same everywhere.
    #[must_use]
    pub(crate) fn differs_on(&self, key: &str) -> Option<&Varied> {
        let of_page = self.everywhere.compared.as_deref() == self.shared_project();
        self.everywhere.varied.get(key).filter(|_| of_page)
    }

    /// Whether another value holds under the key of a row on some of the servers that the page is
    /// about.
    #[must_use]
    pub(crate) fn is_mixed(&self, key: &str) -> bool {
        self.differs_on(key).is_some_and(|one| one.mixed)
    }

    /// Whether the button of a row was pressed and the servers have not answered yet.
    #[must_use]
    pub(crate) fn handed_out(&self, key: &str) -> bool {
        self.everywhere.handed.contains(key)
    }

    /// Gives the other servers what this one has under the key of a row.
    pub(crate) fn use_everywhere(&mut self, key: &str) {
        let closed = key == ACCESS && self.access_closed();
        if closed || self.differs_on(key).is_none() || self.handed_out(key) {
            return;
        }
        self.everywhere.handed.insert(key.to_owned());
        // The server prepares the tools with these, so they have a call of their own.
        for tool in [Tool::Hub, Tool::Agent] {
            if self.settings_page() == Some(Page::Devices) && tool.setting() == key {
                self.switch_devices(tool, self.device_switch(tool));
                return;
            }
        }
        let project = self.shared_project().filter(|_| preferences::scoped(key));
        let project = project.map(str::to_owned);
        let settings = self.machine_settings();
        let change = match project.as_deref() {
            // The rules have no rows while the projects' modes differ, so they are not given along:
            // each server starts from those that hold there, as when "Custom" is chosen.
            Some(project)
                if key == "worktreeCleanup"
                    && self.is_mixed(key)
                    && everywhere::has_own_rules(&settings, project) =>
            {
                Change::OwnRules
            }
            project if key == ACCESS => self.access_as_shown(project),
            project => everywhere::align(&settings, project, key),
        };
        drop(settings);
        match project {
            Some(project) => self.share(change, &project),
            None => self.share_for_all(change),
        }
    }
}
