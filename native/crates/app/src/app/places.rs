//! What the message field suggests: which list is open, what is in it, and what choosing does.

use std::collections::HashMap;

use rune::{Key, KeyEvent, Tx};
use serde_json::Value;
use talia_native_client::places::{
    self, Abilities, Found, Kind, Offer, Pick, Project, Provided, Row, Trigger, detect, trigger,
};
use talia_native_client::thread::Kind as ItemKind;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal};

use super::Main;
use crate::composer::FIELD;
use crate::field::Menu;

/// How long a folder's commands and skills are taken as they were read.
const SCAN_LASTS: Millis = 5 * 60_000;

#[derive(Default)]
pub struct State {
    pub(crate) mentions: Mentions,
}

#[derive(Default)]
pub(crate) struct Mentions {
    /// The trigger whose list is open, and the thread it was typed in.
    open: Option<Trigger>,
    thread: Option<String>,
    /// Escape closed the list of this one.
    dismissed: Option<(Kind, usize)>,
    /// The field's text when it was last looked at: the caret moving alone opens nothing.
    seen: String,
    rows: Vec<Row>,
    /// The row the keys are on, if it was moved.
    highlighted: Option<String>,
    /// What the last search found: of which folder, for which words.
    found: (String, String, Vec<Found>),
    searching: bool,
    /// By provider and folder.
    scans: HashMap<(String, String), Scan>,
}

struct Scan {
    asked: Millis,
    under_way: bool,
    provided: Option<Provided>,
}

/// The open list, as it is drawn.
pub struct Suggestions<'a> {
    pub kind: Kind,
    pub rows: &'a [Row],
    pub active: usize,
    /// An answer is under way, so an empty list is not the last word.
    pub loading: bool,
    /// What an empty list says once nothing is under way.
    pub empty: &'static str,
}

impl Main {
    /// The text of the field changed, or its caret moved.
    pub fn typed(&mut self, now: Millis) {
        let text = self.draft.text.to_string();
        let candidate = detect(&text, self.draft.focus);
        let key = candidate.as_ref().map(|one| (one.kind, one.start));
        let mentions = &mut self.places.mentions;
        let edited = mentions.seen != text;
        mentions.seen = text;
        if key.is_none() || key != mentions.dismissed {
            mentions.dismissed = None;
        }
        // An answer of the user to a question is taken as it is written.
        let open_key = mentions.open.as_ref().map(|one| (one.kind, one.start));
        let next = if mentions.dismissed.is_some() || self.asking_a_question() {
            None
        } else if edited || open_key == key {
            candidate
        } else {
            None
        };
        let mentions = &mut self.places.mentions;
        if next.as_ref().map(|one| (&one.kind, &one.query))
            != mentions.open.as_ref().map(|one| (&one.kind, &one.query))
        {
            mentions.highlighted = None;
        }
        if next.is_none() {
            mentions.rows.clear();
        }
        mentions.open = next;
        self.places.mentions.thread = self.thread_id().map(str::to_owned);
        self.fetch(now);
        self.list();
    }

    fn asking_a_question(&self) -> bool {
        self.ask().is_some()
    }

    /// Asks for what the open list needs and does not have.
    fn fetch(&mut self, now: Millis) {
        let Some(open) = &self.places.mentions.open else {
            return;
        };
        let Some((cwd, instance)) = self
            .thread_row()
            .zip(self.selection())
            .map(|(row, model)| (row.cwd.clone(), model.instance_id.clone()))
        else {
            return;
        };
        if cwd.is_empty() {
            return;
        }
        if open.kind == Kind::Path {
            let query = open.query.trim().to_owned();
            let mentions = &mut self.places.mentions;
            let have = mentions.found.0 == cwd && mentions.found.1 == query;
            // One search at a time: the next one goes when this answer is here.
            if have || mentions.searching {
                return;
            }
            mentions.searching = true;
            let (method, payload) = places::search(&cwd, &query);
            self.call(Call::read(method, payload), move |main, answer| {
                main.searched(cwd, query, answer);
            });
            return;
        }
        let key = (instance.clone(), cwd.clone());
        let scans = &mut self.places.mentions.scans;
        let old = scans.get(&key);
        if old.is_some_and(|one| one.under_way || now - one.asked < SCAN_LASTS) {
            return;
        }
        let provided = scans.remove(&key).and_then(|one| one.provided);
        scans.insert(
            key.clone(),
            Scan {
                asked: now,
                under_way: true,
                provided,
            },
        );
        let (method, payload) = places::scan(&instance, &cwd);
        self.call(Call::read(method, payload), move |main, answer| {
            main.scanned(key, answer);
        });
    }

    fn searched(&mut self, cwd: String, query: String, answer: Result<Value, Refusal>) {
        let mentions = &mut self.places.mentions;
        mentions.searching = false;
        // A search that failed found nothing; it is asked again after the next letter.
        let found = answer
            .map(|answer| places::found(&answer))
            .unwrap_or_default();
        mentions.found = (cwd, query, found);
        self.fetch(0);
        self.list();
    }

    fn scanned(&mut self, key: (String, String), answer: Result<Value, Refusal>) {
        if let Some(scan) = self.places.mentions.scans.get_mut(&key) {
            scan.under_way = false;
            if let Ok(answer) = answer
                && let Some(provided) = places::scanned(&answer, &key.0)
            {
                scan.provided = Some(provided);
            }
        }
        self.list();
    }

    /// Makes the rows of the open list again.
    fn list(&mut self) {
        let rows = self.rows_now().unwrap_or_default();
        self.places.mentions.rows = rows;
    }

    fn rows_now(&self) -> Option<Vec<Row>> {
        let mentions = &self.places.mentions;
        let open = mentions.open.as_ref()?;
        let thread = self.thread_row()?;
        let instance = &self.selection()?.instance_id;
        let provider = self.catalog().provider(instance);
        let scan = mentions.scans.get(&(instance.clone(), thread.cwd.clone()));
        let provided = scan
            .and_then(|scan| scan.provided.as_ref())
            .or_else(|| provider.map(|provider| &provider.provided));
        let none = Abilities::default();
        let abilities = provided.map_or(&none, |one| one.in_folder(&thread.cwd).0);
        let projects: Vec<Project<'_>> = self
            .view
            .shell
            .projects
            .iter()
            .map(|project| Project {
                title: &project.title,
                root: &project.workspace_root,
            })
            .collect();
        let found = &mentions.found;
        let said = self.thread().is_some_and(|thread| {
            let mut items = thread.items.iter();
            items.any(|item| matches!(item.kind, ItemKind::User { .. }))
        });
        let alone = self.draft.text[open.end.min(self.draft.text.len())..]
            .trim()
            .is_empty()
            && self.pictures().is_empty();
        let offer = Offer {
            abilities,
            driver: provided.map_or("", |one| one.driver.as_str()),
            provider: provider.map_or("Provider", |one| one.name.as_str()),
            at_start: trigger::at_prompt_start(&self.draft.text, open),
            compact: said && alone,
            hide_clear: said,
            projects: &projects,
            // What another folder's search found is not offered.
            found: if found.0 == thread.cwd { &found.2 } else { &[] },
        };
        Some(places::rows(open, &offer))
    }

    /// The open list: only while the field has the keyboard and still holds its trigger.
    #[must_use]
    pub fn suggestions(&self) -> Option<Suggestions<'_>> {
        let mentions = &self.places.mentions;
        let open = mentions.open.as_ref()?;
        let now = detect(&self.draft.text, self.draft.focus)?;
        let elsewhere = mentions.thread.as_deref() != self.thread_id();
        if elsewhere || !self.draft.focused || (now.kind, now.start) != (open.kind, open.start) {
            return None;
        }
        let cwd = self.thread_row().map_or("", |row| row.cwd.as_str());
        let loading = match open.kind {
            Kind::Path => {
                mentions.searching
                    || mentions.found.0 != cwd
                    || mentions.found.1 != open.query.trim()
            }
            Kind::Slash | Kind::Skill => mentions.scans.values().any(|scan| scan.under_way),
        };
        let empty = match open.kind {
            Kind::Path if open.query.trim().is_empty() => "Type to search files and folders.",
            Kind::Path => "No matching files or folders.",
            Kind::Skill => "No skills found. Try / to browse provider commands.",
            Kind::Slash => "No matching command.",
        };
        let rows = &mentions.rows;
        let highlighted = mentions.highlighted.as_ref();
        let active = highlighted.and_then(|id| rows.iter().position(|row| row.id == *id));
        Some(Suggestions {
            kind: open.kind,
            rows,
            active: active.unwrap_or(0),
            loading,
            empty,
        })
    }

    /// The keys an open list takes from the field. True when it took this one.
    pub fn suggestion_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = event.mods;
        if mods.cmd || mods.alt || mods.shift {
            return false;
        }
        let Some(shown) = self.suggestions() else {
            return false;
        };
        let (count, active) = (shown.rows.len(), shown.active);
        match event.key {
            Key::Escape => {
                self.dismiss_suggestions();
                true
            }
            Key::Down | Key::Up if count > 0 => {
                let step = if event.key == Key::Down { 1 } else { count - 1 };
                let next = (active + step) % count;
                let mentions = &mut self.places.mentions;
                mentions.highlighted = mentions.rows.get(next).map(|row| row.id.clone());
                true
            }
            Key::Enter | Key::Tab if count > 0 => {
                let id = self
                    .places
                    .mentions
                    .rows
                    .get(active)
                    .map(|row| row.id.clone());
                if let Some(id) = id {
                    self.choose_suggestion(&id, tx);
                }
                true
            }
            _ => false,
        }
    }

    pub fn dismiss_suggestions(&mut self) {
        let mentions = &mut self.places.mentions;
        mentions.dismissed = mentions.open.take().map(|one| (one.kind, one.start));
        mentions.rows.clear();
    }

    /// Writes what the row stands for into the field.
    pub fn choose_suggestion(&mut self, id: &str, tx: &mut Tx) {
        let mentions = &self.places.mentions;
        let Some(row) = mentions.rows.iter().find(|row| row.id == id) else {
            return;
        };
        let pick = row.pick.clone();
        let Some(now) = detect(&self.draft.text, self.draft.focus) else {
            return;
        };
        // A file that answered other words than those in the field now is not written.
        if matches!(pick, Pick::Path(_))
            && row_is_found(row)
            && mentions.found.1 != now.query.trim()
        {
            return;
        }
        let (text, caret) = places::apply(&self.draft.text, &now, &pick);
        self.draft.replace_text(text.clone());
        self.draft.set_caret(caret);
        let mentions = &mut self.places.mentions;
        mentions.seen = text;
        mentions.open = None;
        mentions.highlighted = None;
        mentions.rows.clear();
        if pick == Pick::Model {
            if self.menu() != Some(Menu::Model) {
                self.open_menu(Menu::Model);
            }
        } else {
            tx.focus(FIELD, false);
        }
    }
}

/// A row of the search, not a project.
fn row_is_found(row: &Row) -> bool {
    row.id.starts_with("path:")
}
