//! The open list of models: its tab, what was typed to search it and the line the keys are at.
//!
//! The list stands in two kinds of places. The message field's chooses for the next message; that
//! of a setting is a [`Place`], which says what may be picked and what a pick does, and has a state
//! of its own. Every function here is told whose list it is about, so that neither can change what
//! the other is for.

use std::borrow::Cow;
use std::collections::HashSet;
use std::rc::Rc;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::model_list::{self, Entry, Line};
use talia_native_client::wire::ModelSelection;

use crate::app::Main;
use crate::app::everywhere::Elsewhere;

pub struct State {
    /// What was typed to find a model.
    pub(crate) search: TextEdit,
    /// The provider whose models are listed; none for the favourites.
    tab: Option<String>,
    /// The groups that show their models.
    open: HashSet<String>,
    /// The line Enter takes, among those it can: none until a key, a search or the pointer goes to
    /// one, so that Enter in a list that was only opened changes nothing.
    at: Option<usize>,
    /// The pointer went to that line, and takes the mark away with it.
    pointed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            search: TextEdit::new(""),
            tab: None,
            open: HashSet::new(),
            at: None,
            pointed: false,
        }
    }
}

/// Whose model a list chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The next message's, or a side chat's: the list of its field.
    Message,
    /// The setting's whose list is open.
    Place,
}

/// What may be picked in a place, and what is chosen there now.
pub(crate) struct Offer {
    /// The accounts that can do the job, with their models.
    pub(crate) catalog: Catalog,
    pub(crate) chosen: Option<ModelSelection>,
}

/// What a pick in a place does.
pub(crate) type Take = Box<dyn Fn(&mut Main, ModelSelection)>;

/// A place outside the message field where a model and its options are picked.
pub(crate) struct Place {
    /// What the keys of the model's button and list begin with.
    pub(crate) model: &'static str,
    /// The same of its options.
    pub(crate) options: &'static str,
    /// What the model is for.
    pub(crate) name: &'static str,
    /// The list can lead to the providers' page, where one has to be set up.
    pub(crate) sets_up: bool,
    /// Asked again whenever the list is drawn or a key is pressed in it: a favourite marked there
    /// and a provider that comes meanwhile are in it.
    pub(crate) read: Box<dyn Fn(&Main) -> Offer>,
    pub(crate) take: Take,
}

/// One of the two lists of a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Model,
    Options,
}

impl Place {
    /// The key of the button that opens a list, without the `-trigger` every select's ends in.
    pub(crate) fn key(&self, part: Part) -> &'static str {
        match part {
            Part::Model => self.model,
            Part::Options => self.options,
        }
    }
}

/// The list that a place has open.
pub(crate) struct Picking {
    pub(crate) place: Rc<Place>,
    pub(crate) part: Part,
    pub(crate) models: State,
}

/// An open list with what it offers.
pub(crate) struct Open<'a> {
    pub(crate) whose: Whose,
    pub(crate) state: &'a State,
    pub(crate) catalog: Cow<'a, Catalog>,
    pub(crate) chosen: Option<Cow<'a, ModelSelection>>,
    /// None for the message field.
    pub(crate) place: Option<&'a Rc<Place>>,
    /// The other machines a pick is saved on.
    elsewhere: &'a [Elsewhere],
}

impl Open<'_> {
    fn chosen_pair(&self) -> (&str, &str) {
        let chosen = self.chosen.as_deref();
        chosen.map_or(("", ""), |one| (&one.instance_id, &one.model))
    }

    pub(crate) fn is_chosen(&self, instance: &str, slug: &str) -> bool {
        self.chosen.is_some() && self.chosen_pair() == (instance, slug)
    }

    /// The provider whose models are listed; none for the favourites.
    pub(crate) fn tab(&self) -> Option<&str> {
        self.state.tab.as_deref()
    }

    pub(crate) fn query(&self) -> &str {
        &self.state.search.text
    }

    /// What the list shows now.
    pub(crate) fn lines(&self) -> Vec<Line<'_>> {
        let list = &self.catalog.list;
        list.lines(
            self.tab(),
            self.query(),
            self.chosen_pair(),
            &self.state.open,
        )
    }

    /// Why a model cannot be picked here (`useScopedModelDisabledReason`).
    pub(crate) fn why_not(&self, instance: &str, slug: &str) -> Option<String> {
        let lacks = { self.elsewhere.iter() }.find(|one| !one.has(instance, slug))?;
        Some(format!(
            "This model is unavailable on {}. Select that environment to choose its model \
             separately.",
            lacks.name
        ))
    }

    /// Whether Enter and the arrows stop at a line.
    pub(crate) fn takes(&self, line: &Line<'_>) -> bool {
        match line {
            Line::Model { entry, model, .. } => {
                self.why_not(&entry.instance, &model.slug).is_none()
            }
            Line::Backend { unavailable, .. } => unavailable.is_none(),
            Line::Older { .. } => true,
        }
    }

    fn taken(&self) -> Vec<Line<'_>> {
        let mut lines = self.lines();
        lines.retain(|line| self.takes(line));
        lines
    }

    /// Where the keys are, among the lines that can be taken.
    pub(crate) fn at(&self) -> Option<usize> {
        self.state.at.filter(|at| *at < self.taken().len())
    }

    /// The tab and the open groups the list begins with: the favourites, else the chosen model's
    /// provider, else the first that can be used.
    fn first(&self) -> (Option<String>, HashSet<String>) {
        let list = &self.catalog.list;
        let chosen = self.chosen_pair();
        let tab = list.first_tab(chosen).and_then(|tab| {
            if list.provider(&tab).is_some() || self.whose == Whose::Message {
                return Some(tab);
            }
            let ready = list.providers().find(|one| one.ready);
            let first = ready.or_else(|| list.providers().next());
            first.map(|one| one.instance.clone())
        });
        (tab, list.opened(chosen))
    }
}

impl Main {
    /// The list with what it offers. None where that place has none open, or there is no thread to
    /// choose for.
    pub(crate) fn open_models(&self, whose: Whose) -> Option<Open<'_>> {
        Some(match whose {
            Whose::Message => Open {
                whose,
                state: &self.models,
                catalog: Cow::Borrowed(self.catalog()),
                chosen: Some(self.menu_selection()?),
                place: None,
                elsewhere: &[],
            },
            Whose::Place => {
                let picking = self.settings.picking.as_ref()?;
                let offer = (picking.place.read)(self);
                Open {
                    whose,
                    state: &picking.models,
                    catalog: Cow::Owned(offer.catalog),
                    chosen: offer.chosen.map(Cow::Owned),
                    place: Some(&picking.place),
                    elsewhere: self.settings_elsewhere(),
                }
            }
        })
    }

    fn models_mut(&mut self, whose: Whose) -> Option<&mut State> {
        match whose {
            Whose::Message => Some(&mut self.models),
            Whose::Place => { self.settings.picking.as_mut() }.map(|one| &mut one.models),
        }
    }

    pub(crate) fn start_model_list(&mut self, whose: Whose) {
        let Some((tab, open)) = self.open_models(whose).map(|open| open.first()) else {
            return;
        };
        if let Some(state) = self.models_mut(whose) {
            *state = State {
                tab,
                open,
                ..State::default()
            };
        }
    }

    /// The list that a setting has open.
    #[must_use]
    pub(crate) fn picking(&self) -> Option<&Picking> {
        self.settings.picking.as_ref()
    }

    /// What is typed to find a model in the list of a setting.
    pub(crate) fn place_search(&mut self) -> Option<&mut TextEdit> {
        { self.settings.picking.as_mut() }.map(|one| &mut one.models.search)
    }

    /// Opens a list of a place, or closes it if it is the one that is open. True when it is open.
    pub(crate) fn toggle_place(&mut self, place: &Rc<Place>, part: Part) -> bool {
        let key = place.key(part);
        let was = { self.picking() }.is_some_and(|one| one.place.key(one.part) == key);
        self.close_choice();
        if was {
            return false;
        }
        self.line_focused = None;
        self.settings.picking = Some(Picking {
            place: Rc::clone(place),
            part,
            models: State::default(),
        });
        self.start_model_list(Whose::Place);
        true
    }

    /// The tab of the message field's list; none for the favourites.
    #[must_use]
    pub fn model_tab(&self) -> Option<&str> {
        self.models.tab.as_deref()
    }

    fn mark_line(&mut self, whose: Whose, at: Option<usize>) {
        if let Some(state) = self.models_mut(whose) {
            state.at = at;
            state.pointed = false;
        }
    }

    pub(crate) fn show_model_tab(&mut self, whose: Whose, tab: Option<String>) {
        if let Some(state) = self.models_mut(whose) {
            state.tab = tab;
            state.search = TextEdit::new("");
        }
        self.mark_line(whose, None);
    }

    /// The query changed: the keys are at what it found first, and after an emptied one at the
    /// chosen model, if it is there. Where the first cannot be taken they are at none, as Enter
    /// does nothing there in the web app: the next one is not what was typed.
    pub(crate) fn models_searched(&mut self, whose: Whose) {
        let at = self.open_models(whose).and_then(|open| {
            if !open.query().trim().is_empty() {
                let first = open.lines().first().is_some_and(|line| open.takes(line));
                return first.then_some(0);
            }
            let taken = open.taken();
            taken.iter().position(|line| {
                matches!(line, Line::Model { entry, model, .. }
                    if open.is_chosen(&entry.instance, &model.slug))
            })
        });
        self.mark_line(whose, at);
    }

    /// The arrows go round the lines, from the first or the last where none is marked.
    pub(crate) fn move_model(&mut self, whose: Whose, down: bool) {
        let to = self.open_models(whose).and_then(|open| {
            let taken = open.taken().len();
            match open.at() {
                _ if taken == 0 => None,
                None => Some(if down { 0 } else { taken - 1 }),
                Some(at) if down => Some((at + 1) % taken),
                Some(at) => Some((at + taken - 1) % taken),
            }
        });
        self.mark_line(whose, to);
    }

    /// The pointer moves over a line, or left the list.
    pub(crate) fn point_model(&mut self, whose: Whose, at: Option<usize>) {
        let Some(state) = self.models_mut(whose) else {
            return;
        };
        if at.is_some() {
            state.at = at;
            state.pointed = true;
        } else if state.pointed {
            self.mark_line(whose, None);
        }
    }

    /// The tab before or after, among the favourites and the providers that have models.
    pub(crate) fn step_model_tab(&mut self, whose: Whose, next: bool) {
        let to = self.open_models(whose).map(|open| {
            let shown = |one: &&Entry| one.ready || one.setup.is_some();
            let ready = open.catalog.list.providers().filter(shown);
            let tabs: Vec<Option<String>> = std::iter::once(None)
                .chain(ready.map(|one| Some(one.instance.clone())))
                .collect();
            let here = tabs.iter().position(|tab| tab.as_deref() == open.tab());
            let count = tabs.len();
            let to = match here {
                Some(here) if next => (here + 1) % count,
                Some(here) => (here + count - 1) % count,
                None => 0,
            };
            tabs.into_iter().nth(to).flatten()
        });
        if let Some(tab) = to {
            self.show_model_tab(whose, tab);
        }
    }

    pub(crate) fn toggle_model_group(&mut self, whose: Whose, key: &str) {
        if let Some(state) = self.models_mut(whose)
            && !state.open.remove(key)
        {
            state.open.insert(key.to_owned());
        }
    }

    /// Whether Shift adds a model to the others in this list.
    pub(crate) fn adds_models(&self, whose: Whose) -> bool {
        whose == Whose::Message && self.offers_several()
    }

    /// Takes the line the keys are at: a model is chosen, a group is opened or closed. `add`
    /// (Shift) adds the model to those a new thread's message goes to, or takes it away, and the
    /// list stays.
    pub(crate) fn take_model_line(&mut self, whose: Whose, add: bool) {
        /// What stands on a line.
        enum On {
            Model(String, String),
            Group(String),
        }
        let on = self.open_models(whose).and_then(|open| {
            let line = open.taken().into_iter().nth(open.at()?)?;
            Some(match line {
                Line::Model { entry, model, .. } => {
                    On::Model(entry.instance.clone(), model.slug.clone())
                }
                Line::Backend { key, .. } | Line::Older { key, .. } => On::Group(key),
            })
        });
        match on {
            Some(On::Model(instance, slug)) if add && self.adds_models(whose) => {
                self.toggle_model(&instance, &slug);
            }
            Some(On::Model(instance, slug)) => self.take_model(whose, &instance, &slug),
            Some(On::Group(key)) => self.toggle_model_group(whose, &key),
            None => {}
        }
    }

    /// Takes the model the list numbers `place`, from 1.
    pub(crate) fn jump_model(&mut self, whose: Whose, place: usize) {
        let found = self.open_models(whose).and_then(|open| {
            let lines = open.taken().into_iter();
            let mut models = lines.filter_map(|line| match line {
                Line::Model { entry, model, .. } => {
                    Some((entry.instance.clone(), model.slug.clone()))
                }
                _ => None,
            });
            models.nth(place.checked_sub(1)?)
        });
        if let Some((instance, slug)) = found {
            self.take_model(whose, &instance, &slug);
        }
    }

    /// Chooses a model for whom the list is, and closes the list.
    pub(crate) fn take_model(&mut self, whose: Whose, instance: &str, slug: &str) {
        if whose == Whose::Message {
            self.choose_model(instance, slug);
            return;
        }
        let model = self.open_models(whose).and_then(|open| {
            if open.why_not(instance, slug).is_some() {
                return None;
            }
            // The chosen one keeps its options; another model has others.
            let same = open.chosen.as_deref();
            let same = same.filter(|_| open.is_chosen(instance, slug)).cloned();
            Some(same.unwrap_or_else(|| ModelSelection {
                instance_id: instance.to_owned(),
                model: slug.to_owned(),
                options: Vec::new(),
            }))
        });
        if let Some(model) = model {
            self.take_in_place(model);
        }
    }

    /// Sets an option of the chosen model, and closes the list.
    pub(crate) fn take_option(&mut self, whose: Whose, id: &str, value: Value) {
        if whose == Whose::Message {
            self.choose_option(id, value);
            return;
        }
        let chosen = self.open_models(whose).and_then(|open| open.chosen);
        if let Some(mut model) = chosen.map(Cow::into_owned) {
            catalog::set(&mut model, id, value);
            self.take_in_place(model);
        }
    }

    fn take_in_place(&mut self, model: ModelSelection) {
        if let Some(picking) = self.settings.picking.take() {
            (picking.place.take)(self, model);
        }
    }

    /// Marks a model as a favourite or takes the mark away. The server keeps the marks.
    pub(crate) fn mark_model(&mut self, whose: Whose, instance: &str, slug: &str) {
        let on = !self.catalog().list.favourite(instance, slug);
        let payload = model_list::favourite(instance, slug, on);
        // A refusal is said where the list is.
        if whose == Whose::Place {
            self.change_settings(payload);
            return;
        }
        self.notice = None;
        self.change_settings_or_say(payload);
    }
}
