//! The text generators of the providers page: the form that adds or edits one, the question
//! before one goes, its list of models, and the model each text task uses. A switch, a removal and
//! a chosen model are shown at once, laid over what the server has until it answers.

use std::collections::BTreeMap;
use std::time::Duration;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::provider_models::rows;
use talia_native_client::providers::{self, Reference};
use talia_native_client::settings::{self, UPDATE};
use talia_native_client::text_generators::{self as rules, Generator, Model, Preset};
use talia_native_client::{Call, Refusal};

use super::Main;
use super::notices::Notice;
use super::providers::{SourceAt, SourceDraft};

/// How long a model may take to answer the test, a little over what the server gives it.
const TRYING: Duration = Duration::from_secs(150);
/// As the question before a provider goes.
const DOUBLE_CLICK: f64 = 0.4;

#[derive(Default)]
pub struct State {
    /// The row whose menu is open.
    pub menu: Option<String>,
    pub removing: Option<Removing>,
    pub wizard: Option<Wizard>,
    pub viewing: Option<Viewing>,
    /// The task whose model picker is open.
    pub open_select: Option<&'static str>,
    pub(crate) lists: BTreeMap<String, List>,
    tests: BTreeMap<&'static str, Test>,
    sent: u64,
    out: Vec<(u64, Wish)>,
    wizards: u64,
}

/// A change that is on its way.
enum Wish {
    /// A generator switched, or removed.
    Entry(String, Option<Value>),
    /// A task's model.
    Choice(String, Value),
}

pub struct Removing {
    pub id: String,
    pub name: String,
    shown: Option<f64>,
}

/// The form that adds or edits a generator. It holds what was typed over a key, so it has no
/// `Debug`.
pub struct Wizard {
    number: u64,
    pub step: usize,
    pub preset: &'static Preset,
    /// The generator it was opened for.
    pub opened: Option<Generator>,
    /// The id, once saved.
    pub saved: Option<String>,
    pub base_url: TextEdit,
    /// Emptied once the server said that it saved it; until then a press sends it again.
    pub key: TextEdit,
    /// Where the key is read from instead, and what stands beside the field for it.
    pub source: SourceDraft,
    pub from: Option<Reference>,
    pub label: TextEdit,
    pub checking: bool,
    pub error: Option<String>,
    /// How many models the last check listed.
    pub count: usize,
}

/// The list of a generator's models.
pub struct Viewing {
    pub id: String,
    pub filter: TextEdit,
    pub refreshing: bool,
}

pub enum List {
    Loading,
    Ready(Vec<Model>),
    Failed(String),
}

/// The last test of a task's model.
pub struct Test {
    pub instance: String,
    pub model: String,
    pub running: bool,
    pub error: Option<String>,
}

/// One model a task can use.
pub struct Offer {
    pub instance: String,
    pub group: String,
    pub slug: String,
    pub name: String,
}

/// What a task's row shows.
pub struct Task {
    pub instance: String,
    pub model: String,
    /// It has no model of its own.
    pub follows: bool,
    /// Its model is a text generator's, which can be tried.
    pub testable: bool,
}

impl Main {
    /// Whether the server takes text generators: under a list of allowed providers it drops them.
    #[must_use]
    pub fn takes_generators(&self) -> bool {
        let config = self.server_config().value();
        config["managedPolicy"]["limits"]["providers"]["allowedDrivers"].is_null()
    }

    fn updates_generators(&self) -> bool {
        let config = self.server_config().value();
        config["environment"]["capabilities"]["textGeneratorUpdates"] == true
    }

    #[must_use]
    pub fn generators_server(&self) -> String {
        let label = &self.server_config().value()["environment"]["label"];
        label.as_str().unwrap_or("this server").to_owned()
    }

    #[must_use]
    pub fn generators(&self) -> Vec<Generator> {
        let mut all = rules::all(self.server_config().settings());
        for (_, wish) in &self.generators.out {
            match wish {
                Wish::Entry(id, Some(entry)) => {
                    if let (Some(one), Some(entry)) =
                        (all.iter_mut().find(|one| one.id == *id), entry.as_object())
                    {
                        one.entry = entry.clone();
                    }
                }
                Wish::Entry(id, None) => all.retain(|one| one.id != *id),
                Wish::Choice(..) => {}
            }
        }
        all
    }

    fn generator(&self, id: &str) -> Option<Generator> {
        self.generators().into_iter().find(|one| one.id == id)
    }

    /// Lets go of what is open when the providers page is left.
    pub(super) fn leave_generators(&mut self) {
        self.close_generator_source();
        let state = &mut self.generators;
        state.menu = None;
        state.removing = None;
        state.wizard = None;
        state.viewing = None;
        state.open_select = None;
        state.tests.clear();
        state.lists.clear();
    }

    pub fn toggle_generator_menu(&mut self, id: &str) {
        if self.providers_read_only() {
            return;
        }
        let menu = &mut self.generators.menu;
        *menu = (menu.as_deref() != Some(id)).then(|| id.to_owned());
    }

    pub fn close_generator_menu(&mut self) {
        self.generators.menu = None;
    }

    /// The settings with what is on its way laid over them.
    fn settings_wished(&self) -> Value {
        let mut settings = self.server_config().settings().clone();
        for (_, wish) in &self.generators.out {
            if let Wish::Choice(key, value) = wish {
                settings[key.as_str()] = value.clone();
            }
        }
        settings
    }

    /// Sends a change and shows it until the server answers.
    fn wish(&mut self, wish: Wish, payload: Value) {
        self.generators.sent += 1;
        let number = self.generators.sent;
        self.generators.out.push((number, wish));
        self.settings_trying();
        // A kept key is only its marker; nothing here was typed.
        self.call(Call::change(UPDATE, payload), move |main, answer| {
            main.generators.out.retain(|one| one.0 != number);
            match answer {
                Ok(saved) => main.settings_saved(saved),
                Err(refusal) => {
                    let why = main.not_saved(&refusal);
                    main.notify(Notice::error("Setting not saved").text(why));
                }
            }
        });
    }

    fn not_saved(&self, refusal: &Refusal) -> String {
        let label = self.generators_server();
        format!("Could not save on {label}: {}", refusal_words(refusal))
    }

    pub fn switch_generator(&mut self, id: &str, on: bool) {
        if self.providers_read_only() {
            return;
        }
        let Some(one) = self.generator(id) else {
            return;
        };
        let payload = rules::switch(&one, on, self.updates_generators());
        let mut entry = one.entry;
        entry.insert("enabled".to_owned(), on.into());
        self.wish(Wish::Entry(id.to_owned(), Some(entry.into())), payload);
    }

    pub fn ask_remove_generator(&mut self, id: &str) {
        if self.providers_read_only() {
            return;
        }
        self.generators.menu = None;
        if let Some(one) = self.generator(id) {
            self.generators.removing = Some(Removing {
                id: one.id.clone(),
                name: one.name(),
                shown: None,
            });
        }
    }

    pub fn generator_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.generators.removing {
            asking.shown = Some(clock);
        }
    }

    pub fn keep_generator(&mut self) {
        self.generators.removing = None;
    }

    pub fn remove_generator(&mut self, clock: f64, double_click: f64) {
        if self.providers_read_only() {
            return;
        }
        let shown = self.generators.removing.as_ref().and_then(|one| one.shown);
        if !shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK)) {
            return;
        }
        if let Some(asking) = self.generators.removing.take() {
            let payload = rules::remove(&asking.id);
            self.wish(Wish::Entry(asking.id, None), payload);
        }
    }

    // The form.

    /// Opens the form, for a new generator or for one that stands.
    pub fn open_generator_form(&mut self, id: Option<&str>) {
        if self.providers_read_only() {
            return;
        }
        self.generators.menu = None;
        let opened = match id {
            Some(id) => match self.generator(id) {
                Some(one) => Some(one),
                None => return,
            },
            None => None,
        };
        self.generators.wizards += 1;
        let preset = &rules::PRESETS[0];
        let held = |words: &str| TextEdit::new(words);
        self.generators.open_select = None;
        let from = opened.as_ref().and_then(Generator::key_reference);
        self.generators.wizard = Some(Wizard {
            number: self.generators.wizards,
            step: 0,
            preset,
            saved: opened.as_ref().map(|one| one.id.clone()),
            base_url: held(opened.as_ref().map_or(preset.base_url, Generator::base_url)),
            key: TextEdit::new("").secure(),
            source: SourceDraft::new(from.as_ref()),
            from,
            label: held(opened.as_ref().map_or("", Generator::label)),
            opened,
            checking: false,
            error: None,
            count: 0,
        });
    }

    pub fn close_generator_form(&mut self) {
        self.close_generator_source();
        self.generators.wizard = None;
        self.generators.open_select = None;
        self.generators.tests.clear();
    }

    pub fn choose_service(&mut self, id: &str) {
        if let Some(wizard) = &mut self.generators.wizard
            && !wizard.checking
        {
            wizard.preset = rules::preset(id);
            wizard.base_url = TextEdit::new(wizard.preset.base_url);
            wizard.error = None;
        }
    }

    /// The address or the key was typed in.
    pub fn typed_generator(&mut self) {
        if let Some(wizard) = &mut self.generators.wizard {
            wizard.error = None;
        }
    }

    pub(super) fn generator_source(&mut self) -> Option<(&mut SourceDraft, Option<Reference>)> {
        let wizard = self.generators.wizard.as_mut()?;
        Some((&mut wizard.source, wizard.from.clone()))
    }

    pub(super) fn set_generator_source(&mut self, from: Option<Reference>) {
        if let Some(wizard) = &mut self.generators.wizard
            && !wizard.checking
        {
            wizard.from = from;
            wizard.error = None;
        }
    }

    pub(super) fn clear_generator_key(&mut self) {
        if let Some(wizard) = &mut self.generators.wizard {
            wizard.key = TextEdit::new("").secure();
            wizard.error = None;
        }
    }

    fn close_generator_source(&mut self) {
        if self.open_source() == Some(SourceAt::Generator) {
            self.toggle_source(SourceAt::Generator);
        }
    }

    /// The saved key the form stands on while nothing is typed: the server's marker for it.
    fn kept_key(&self, wizard: &Wizard) -> Value {
        let Some(saved) = wizard.saved.as_deref().and_then(|id| self.generator(id)) else {
            return "".into();
        };
        // A form that was not opened for it keeps the key only for the service it was typed for.
        if wizard.opened.is_none() && saved.base_url() != wizard.base_url.text.trim() {
            return "".into();
        }
        match saved.key_reference() {
            Some(_) => "".into(),
            None => saved.key(),
        }
    }

    /// The key the form would save; `None` while a provider is picked and no path reads.
    fn generator_key(&self, wizard: &Wizard) -> Option<Value> {
        if let Some(provider) = wizard.source.provider(wizard.from.as_ref()) {
            let sources = providers::sources(self.server_config().value());
            let known = sources.iter().any(|one| one.id == provider);
            let path = &wizard.source.reference.text;
            let read = providers::parse(known, provider, path)?;
            return Some(read.value());
        }
        let typed = wizard.key.text.trim();
        Some(if typed.is_empty() {
            self.kept_key(wizard)
        } else {
            typed.into()
        })
    }

    /// Whether a key is saved that the form keeps when nothing is typed.
    #[must_use]
    pub fn generator_keeps_key(&self) -> bool {
        let wizard = self.generators.wizard.as_ref();
        wizard.is_some_and(|one| self.kept_key(one) != "")
    }

    /// A new generator of a known service needs a key.
    #[must_use]
    pub fn generator_needs_key(&self) -> bool {
        let wizard = self.generators.wizard.as_ref();
        wizard.is_some_and(|one| one.opened.is_none() && one.preset.id != "custom")
    }

    /// The generator of the form was removed meanwhile: saving would add it back.
    #[must_use]
    pub fn generator_gone(&self) -> bool {
        let saved = self.generators.wizard.as_ref();
        let saved = saved.and_then(|one| one.saved.as_deref());
        saved.is_some_and(|id| self.generator(id).is_none())
    }

    /// What the form would save, or `None` while it cannot.
    fn generator_entry(&self) -> Option<Value> {
        let wizard = self.generators.wizard.as_ref()?;
        let key = self.generator_key(wizard)?;
        if self.generator_needs_key() && key == "" {
            return None;
        }
        let opened = wizard.opened.as_ref();
        rules::entry(
            opened.map_or(wizard.preset.kind, Generator::kind),
            &wizard.label.text,
            &wizard.base_url.text,
            key,
            opened.is_none_or(Generator::enabled),
        )
    }

    #[must_use]
    pub fn can_connect_generator(&self) -> bool {
        let wizard = self.generators.wizard.as_ref();
        wizard.is_some_and(|one| !one.checking)
            && !self.generator_gone()
            && self.generator_entry().is_some()
    }

    /// The name the form's generator would have.
    #[must_use]
    pub fn generator_form_name(&self) -> String {
        let Some(wizard) = &self.generators.wizard else {
            return String::new();
        };
        let kind = wizard.opened.as_ref();
        let kind = kind.map_or(wizard.preset.kind, Generator::kind);
        let label = wizard.label.text.trim();
        let address = wizard.base_url.text.trim();
        if label.is_empty() && address.is_empty() {
            return wizard.preset.label.to_owned();
        }
        rules::display_name(label, kind, address)
    }

    /// Checks the form by listing the service's models, and saves the generator when it answers.
    pub fn connect_generator(&mut self) {
        if self.providers_read_only() {
            return;
        }
        // A path that is still being typed is taken as it stands.
        self.commit_reference(SourceAt::Generator);
        if !self.can_connect_generator() {
            return;
        }
        let Some(entry) = self.generator_entry() else {
            return;
        };
        let settings = self.server_config().settings();
        let providers = &self.server_config().value()["providers"];
        let Some(wizard) = &self.generators.wizard else {
            return;
        };
        let id = wizard.saved.clone();
        let id = id.unwrap_or_else(|| rules::next_id(wizard.preset.id, settings, providers));
        let number = wizard.number;
        if let Some(wizard) = &mut self.generators.wizard {
            wizard.checking = true;
            wizard.error = None;
        }
        let check = rules::check(&id, entry.clone());
        // Sent once: a check is a press, and it carries the key.
        self.call(
            Call::change(rules::LIST_MODELS, check).private(),
            move |main, answer| main.generator_checked(number, id, entry, answer),
        );
    }

    fn generator_wizard(&mut self, number: u64) -> Option<&mut Wizard> {
        let wizard = self.generators.wizard.as_mut();
        wizard.filter(|one| one.number == number)
    }

    fn generator_checked(
        &mut self,
        number: u64,
        id: String,
        entry: Value,
        answer: Result<Value, Refusal>,
    ) {
        let gone = self.generator_gone();
        let Some(wizard) = self.generator_wizard(number) else {
            return;
        };
        let models = match answer {
            Ok(answer) => rules::models(&answer),
            Err(refusal) => {
                wizard.checking = false;
                wizard.error = Some(refusal_words(&refusal));
                return;
            }
        };
        // A removal can land during the check.
        if gone {
            wizard.checking = false;
            return;
        }
        let exists = wizard.saved.is_some();
        let payload = rules::save(&id, entry, exists, self.updates_generators());
        self.settings_trying();
        self.call(
            Call::change(UPDATE, payload).private(),
            move |main, answer| match answer {
                Ok(saved) => {
                    main.settings_saved(saved);
                    main.generator_saved(number, id, models);
                }
                Err(refusal) => {
                    let why = main.not_saved(&refusal);
                    if let Some(wizard) = main.generator_wizard(number) {
                        wizard.checking = false;
                        wizard.error = Some(why);
                    } else {
                        main.notify(Notice::error("Setting not saved").text(why));
                    }
                }
            },
        );
    }

    fn generator_saved(&mut self, number: u64, id: String, models: Vec<Model>) {
        let count = models.len();
        self.generators
            .lists
            .insert(id.clone(), List::Ready(models));
        if let Some(wizard) = self.generator_wizard(number) {
            wizard.checking = false;
            wizard.key = TextEdit::new("").secure();
            wizard.saved = Some(id);
            wizard.count = count;
            wizard.step = 1;
            self.load_task_lists();
        }
    }

    pub fn generator_back(&mut self) {
        if let Some(wizard) = &mut self.generators.wizard {
            wizard.step = 0;
        }
        self.generators.open_select = None;
    }

    // The lists of models.

    #[must_use]
    pub fn generator_models(&self, id: &str) -> Option<&List> {
        self.generators.lists.get(id)
    }

    /// Asks for a generator's models. A list that stands stays until the answer.
    fn load_generator_models(&mut self, id: &str) {
        match self.generators.lists.get(id) {
            Some(List::Loading) => return,
            Some(List::Ready(_)) => {}
            _ => {
                self.generators.lists.insert(id.to_owned(), List::Loading);
            }
        }
        let owned = id.to_owned();
        let call = Call::read(rules::LIST_MODELS, rules::list(id));
        self.call(call, move |main, answer| {
            let list = match answer {
                Ok(answer) => List::Ready(rules::models(&answer)),
                Err(refusal) => List::Failed(refusal_words(&refusal)),
            };
            main.generators.lists.insert(owned, list);
        });
    }

    /// The lists the pickers offer from that are not there yet.
    fn load_task_lists(&mut self) {
        for one in self.generators() {
            let ready = matches!(self.generators.lists.get(&one.id), Some(List::Ready(_)));
            if one.enabled() && !ready {
                self.load_generator_models(&one.id);
            }
        }
    }

    pub fn show_generator_models(&mut self, id: &str) {
        if self.providers_read_only() {
            return;
        }
        self.generators.menu = None;
        if !self.generator(id).is_some_and(|one| one.enabled()) {
            return;
        }
        self.generators.viewing = Some(Viewing {
            id: id.to_owned(),
            filter: TextEdit::default(),
            refreshing: false,
        });
        self.load_generator_models(id);
    }

    pub fn close_generator_models(&mut self) {
        self.generators.viewing = None;
    }

    pub fn refresh_generator_models(&mut self) {
        let Some(viewing) = &mut self.generators.viewing else {
            return;
        };
        if viewing.refreshing {
            return;
        }
        viewing.refreshing = true;
        let id = viewing.id.clone();
        let name = self
            .generator(&id)
            .map(|one| one.name())
            .unwrap_or_default();
        let call = Call::change(rules::LIST_MODELS, rules::refresh(&id)).within(TRYING);
        self.call(call, move |main, answer| {
            if let Some(viewing) = &mut main.generators.viewing
                && viewing.id == id
            {
                viewing.refreshing = false;
            }
            match answer {
                Ok(answer) => {
                    let list = List::Ready(rules::models(&answer));
                    main.generators.lists.insert(id, list);
                }
                Err(refusal) => {
                    let title = format!("Couldn't load {name} models");
                    main.notify(Notice::error(title).text(refusal_words(&refusal)));
                }
            }
        });
    }

    // The tasks' models.

    #[must_use]
    pub fn generator_task(&self, key: &'static str) -> Task {
        let settings = self.settings_wished();
        let (chosen, own) = rules::selection(&settings, key);
        let word = |name: &str| chosen[name].as_str().unwrap_or("").to_owned();
        let instance = word("instanceId");
        Task {
            testable: self.generators().iter().any(|one| one.id == instance),
            model: word("model"),
            instance,
            follows: !own,
        }
    }

    /// Every model a task can use: those of the providers that write text, then those of the
    /// generators that are on, which stand in for a provider of the same id.
    #[must_use]
    pub fn task_offers(&self, task: &Task) -> Vec<Offer> {
        let generators = self.generators();
        let mut offers = Vec::new();
        let config = self.server_config().value();
        let writers = config["providers"].as_array();
        for one in settings::providers(self.server_config()) {
            let writes = writers.into_iter().flatten().any(|provider| {
                provider["instanceId"] == one.instance.as_str()
                    && provider["supportsTextGeneration"] != false
            });
            if !one.enabled || !writes || generators.iter().any(|g| g.id == one.instance) {
                continue;
            }
            let models = self.instance_models(&one.instance, &one.driver);
            let chosen = self.model_preferences(&one.instance);
            for row in rows(&models, &chosen, &BTreeMap::new()) {
                let held = task.instance == one.instance && task.model == row.model.slug;
                if row.hidden && !held {
                    continue;
                }
                offers.push(Offer {
                    instance: one.instance.clone(),
                    group: one.name.clone(),
                    slug: row.model.slug,
                    name: row.model.name,
                });
            }
        }
        for one in generators.iter().filter(|one| one.enabled()) {
            let offer = |slug: &str, name: &str| Offer {
                instance: one.id.clone(),
                group: one.name(),
                slug: slug.to_owned(),
                name: name.to_owned(),
            };
            let models = match self.generators.lists.get(&one.id) {
                Some(List::Ready(models)) => models.as_slice(),
                _ => &[],
            };
            offers.extend(models.iter().map(|model| offer(&model.id, &model.name)));
            // The model in use stays while the list loads, or when the list lost it.
            if task.instance == one.id && models.iter().all(|model| model.id != task.model) {
                offers.push(offer(&task.model, &task.model));
            }
        }
        offers
    }

    pub fn toggle_task_picker(&mut self, key: &'static str) {
        let open = &mut self.generators.open_select;
        *open = (*open != Some(key)).then_some(key);
    }

    pub fn choose_writer_model(&mut self, key: &'static str, instance: &str, model: &str) {
        self.generators.open_select = None;
        let payload = rules::pick(&self.settings_wished(), key, instance, model);
        let value = payload["patch"][key].clone();
        self.wish(Wish::Choice(key.to_owned(), value), payload);
    }

    /// The test of a task, when it is of the model the task uses now.
    #[must_use]
    pub fn task_test(&self, key: &'static str, task: &Task) -> Option<&Test> {
        let test = self.generators.tests.get(key)?;
        (test.instance == task.instance && test.model == task.model).then_some(test)
    }

    pub fn test_task_model(&mut self, key: &'static str) {
        let task = self.generator_task(key);
        let running = self
            .generators
            .tests
            .get(key)
            .is_some_and(|one| one.running);
        if !task.testable || running {
            return;
        }
        let payload = rules::test(&task.instance, &task.model);
        self.generators.tests.insert(
            key,
            Test {
                instance: task.instance.clone(),
                model: task.model.clone(),
                running: true,
                error: None,
            },
        );
        let call = Call::change(rules::LIST_MODELS, payload).within(TRYING);
        self.call(call, move |main, answer| {
            let Some(test) = main.generators.tests.get_mut(key) else {
                return;
            };
            if test.instance == task.instance && test.model == task.model {
                test.running = false;
                test.error = answer.err().map(|refusal| refusal_words(&refusal));
            }
        });
    }
}
