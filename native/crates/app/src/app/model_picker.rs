//! The open list of models: its tab, what was typed to search it and the line the keys are at.

use std::collections::HashSet;

use rune::TextEdit;
use talia_native_client::model_list::{self, Line};

use crate::app::Main;
use crate::field::Menu;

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

/// Whether Enter and the arrows stop at a line.
pub(crate) fn takes(line: &Line<'_>) -> bool {
    !matches!(
        line,
        Line::Backend {
            unavailable: Some(_),
            ..
        }
    )
}

impl Main {
    /// The list opens on the favourites, else on the chosen model's provider.
    pub(crate) fn start_model_list(&mut self) {
        let Some(chosen) = self.menu_selection() else {
            return;
        };
        let chosen = (chosen.instance_id.as_str(), chosen.model.as_str());
        let list = &self.catalog().list;
        let (tab, open) = (list.first_tab(chosen), list.opened(chosen));
        self.models = State {
            tab,
            open,
            ..State::default()
        };
    }

    /// What the list shows now.
    #[must_use]
    pub(crate) fn model_lines(&self) -> Vec<Line<'_>> {
        let Some(chosen) = self.menu_selection() else {
            return Vec::new();
        };
        let chosen = (chosen.instance_id.as_str(), chosen.model.as_str());
        let state = &self.models;
        let list = &self.catalog().list;
        list.lines(
            state.tab.as_deref(),
            &state.search.text,
            chosen,
            &state.open,
        )
    }

    #[must_use]
    pub fn model_tab(&self) -> Option<&str> {
        self.models.tab.as_deref()
    }

    #[must_use]
    pub(crate) fn model_query(&self) -> &str {
        &self.models.search.text
    }

    /// Where the keys are, among the lines that can be taken.
    #[must_use]
    pub(crate) fn model_at(&self) -> Option<usize> {
        let at = self.models.at?;
        let lines = self.model_lines();
        (at < lines.iter().filter(|line| takes(line)).count()).then_some(at)
    }

    fn mark_line(&mut self, at: Option<usize>) {
        self.models.at = at;
        self.models.pointed = false;
    }

    pub(crate) fn show_model_tab(&mut self, tab: Option<String>) {
        self.models.tab = tab;
        self.models.search = TextEdit::new("");
        self.mark_line(None);
    }

    /// The query changed: the keys are at what it found first, and after an emptied one at the
    /// chosen model, if it is there.
    pub(crate) fn models_searched(&mut self) {
        let at = if self.model_query().trim().is_empty() {
            let chosen = self.menu_selection();
            let lines = self.model_lines();
            chosen.and_then(|chosen| {
                let mut lines = lines.iter().filter(|line| takes(line));
                lines.position(|line| {
                    matches!(line, Line::Model { entry, model, .. }
                        if entry.instance == chosen.instance_id && model.slug == chosen.model)
                })
            })
        } else {
            Some(0)
        };
        self.mark_line(at);
    }

    /// The arrows go round the lines, from the first or the last where none is marked.
    pub(crate) fn move_model(&mut self, down: bool) {
        let taken = self.model_lines().iter().filter(|line| takes(line)).count();
        let to = match self.model_at() {
            _ if taken == 0 => None,
            None => Some(if down { 0 } else { taken - 1 }),
            Some(at) if down => Some((at + 1) % taken),
            Some(at) => Some((at + taken - 1) % taken),
        };
        self.mark_line(to);
    }

    /// The pointer moves over a line, or left the list.
    pub(crate) fn point_model(&mut self, at: Option<usize>) {
        if at.is_some() {
            self.models.at = at;
            self.models.pointed = true;
        } else if self.models.pointed {
            self.mark_line(None);
        }
    }

    /// The tab before or after, among the favourites and the providers that have models.
    pub(crate) fn step_model_tab(&mut self, next: bool) {
        if self.menu() != Some(Menu::Model) {
            return;
        }
        let ready =
            { self.catalog().list.providers() }.filter(|one| one.ready || one.setup.is_some());
        let tabs: Vec<Option<String>> = std::iter::once(None)
            .chain(ready.map(|one| Some(one.instance.clone())))
            .collect();
        let here = tabs.iter().position(|tab| *tab == self.models.tab);
        let count = tabs.len();
        let to = match here {
            Some(here) if next => (here + 1) % count,
            Some(here) => (here + count - 1) % count,
            None => 0,
        };
        self.show_model_tab(tabs.into_iter().nth(to).flatten());
    }

    pub(crate) fn toggle_model_group(&mut self, key: &str) {
        if !self.models.open.remove(key) {
            self.models.open.insert(key.to_owned());
        }
    }

    /// Takes the line the keys are at: a model is chosen, a group is opened or closed. `add`
    /// (Shift) adds the model to those a new thread's message goes to, or takes it away, and the
    /// list stays.
    pub(crate) fn take_model_line(&mut self, add: bool) {
        let Some(at) = self.model_at() else {
            return;
        };
        let lines = self.model_lines();
        let line = lines.into_iter().filter(takes).nth(at);
        match line {
            Some(Line::Model { entry, model, .. }) => {
                let (instance, slug) = (entry.instance.clone(), model.slug.clone());
                if add && self.offers_several() {
                    self.toggle_model(&instance, &slug);
                } else {
                    self.choose_model(&instance, &slug);
                }
            }
            Some(Line::Backend { key, .. } | Line::Older { key, .. }) => {
                self.toggle_model_group(&key);
            }
            None => {}
        }
    }

    /// Takes the model the list numbers `place`, from 1.
    pub(crate) fn jump_model(&mut self, place: usize) {
        let lines = self.model_lines();
        let mut models = lines.into_iter().filter_map(|line| match line {
            Line::Model { entry, model, .. } => Some((entry.instance.clone(), model.slug.clone())),
            _ => None,
        });
        let found = place.checked_sub(1).and_then(|at| models.nth(at));
        if let Some((instance, slug)) = found {
            self.choose_model(&instance, &slug);
        }
    }

    /// Marks a model as a favourite or takes the mark away. The server keeps the marks.
    pub(crate) fn mark_model(&mut self, instance: &str, slug: &str) {
        let on = !self.catalog().list.favourite(instance, slug);
        let payload = model_list::favourite(instance, slug, on);
        self.notice = None;
        self.change_settings_or_say(payload);
    }
}
