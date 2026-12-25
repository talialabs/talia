//! What helps with writing in a markdown field of a pull request's page: the list after `@`,
//! `#` and `!`, the same for every such field (`PullRequestMarkdownTextarea`).

use std::collections::{HashMap, HashSet};

use rune::{Key, KeyEvent, TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::comment_help::{self, Completion, Options, Support, Trigger};
use talia_native_client::time::Millis;

use super::pull_edit::Part;
use super::{Main, PaneId};

pub const WAKE: WakeKey = WakeKey::new(195);
/// How long the typing rests before the host is searched.
const REST: Millis = 200;
/// How long an answer of the host is taken as it was given.
const LASTS: Millis = 30_000;

const OPTIONS: &str = "pullRequests.filterOptions";

/// One of the markdown fields of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// A new comment on a line of the diff.
    Line,
    /// The comment or the summary of the review.
    Draft,
    Reply,
    /// A comment being rewritten.
    Rewrite,
    /// Words over a comment that is gone.
    Gone,
    /// The description being rewritten.
    Body,
    /// The comment of an annotation of a live page, which is only dictated into.
    Mark,
    /// A comment on lines of the changes or of a file, which is only dictated into.
    Note,
    /// What is written under lines of the review guide, by the number of the draft.
    Guide(u32),
}

/// What the host was asked: the project, the sign typed and what to search for.
type Asked = (String, char, Option<String>);

#[derive(Default)]
pub struct State {
    /// The field the caret is in, the page it is on and the pane: two panes can show one page.
    focused: Option<(Field, String, PaneId)>,
    /// What its open list hangs on.
    hung: String,
    /// The fields that are scrolled out of sight, by what a list would hang on.
    unseen: HashSet<String>,
    /// Its text when it was last looked at.
    seen: String,
    /// Escape closed the list of the trigger that starts here.
    dismissed: Option<usize>,
    /// The row the keys are on, and for which words.
    highlight: (String, usize),
    /// The words that have rested, and those that are to.
    rested: Option<String>,
    due: Option<(Millis, String)>,
    /// The answers, each with when it was asked; none while it is on its way.
    answers: HashMap<Asked, (Millis, Option<Result<Options, ()>>)>,
    /// The last list the host gave for a project and sign.
    last: HashMap<(String, char), Options>,
}

/// The open list, as it is drawn.
pub struct List {
    pub trigger: Trigger,
    pub rows: Vec<Completion>,
    pub active: usize,
    pub pending: bool,
    pub failed: bool,
}

impl Main {
    #[must_use]
    pub fn help_edit(&self, field: Field) -> Option<&TextEdit> {
        match field {
            Field::Line => self.pull_writing().map(|writing| &writing.text),
            Field::Draft => Some(self.pull_draft()),
            Field::Reply => Some(self.pull_reply()),
            Field::Rewrite => self.pull_rewriting().map(|(_, field)| field),
            Field::Gone => self.pull_rewrite_gone().map(|(_, field)| field),
            Field::Body => self.pull_field(Part::Body),
            Field::Mark => self.mark_field(),
            Field::Note => self.writing_line_comment().map(|writing| &writing.text),
            Field::Guide(id) => self.guide_field(id),
        }
    }

    pub(crate) fn help_edit_mut(&mut self, field: Field) -> Option<&mut TextEdit> {
        let pane = self.pane();
        match field {
            Field::Line => self.pull_writing_mut(pane),
            Field::Draft => self.pull_draft_mut(pane),
            Field::Reply => self.pull_reply_mut(pane),
            Field::Rewrite => self.pull_rewriting_mut(pane),
            Field::Gone => self.pull_gone_mut(pane),
            Field::Body => self.pull_field_mut(pane, Part::Body),
            Field::Mark => self.mark_field_mut(),
            Field::Note => {
                let place = self.writing_key()?;
                self.line_comment_field(&place)
            }
            Field::Guide(id) => self.guide_field_mut(id),
        }
    }

    /// What the field is on: a pull request's page, or the thread and the changes or the file.
    fn help_page(&self, field: Field) -> Option<String> {
        if field == Field::Note {
            let (thread, section) = self.writing_key()?;
            return Some(format!("{thread}#{section}"));
        }
        self.pull_key()
    }

    fn help_focused(&self, field: Field) -> bool {
        let page = self.help_page(field);
        (self.comment_help.focused.as_ref()).is_some_and(|(one, of, pane)| {
            *one == field && Some(of) == page.as_ref() && *pane == self.pane()
        })
    }

    /// Keeps what the open list hangs on: the field that took the caret.
    pub(crate) fn help_hang(&mut self, on: &str) {
        on.clone_into(&mut self.comment_help.hung);
    }

    /// A field came into sight or left it.
    pub(crate) fn help_seen(&mut self, on: &str, seen: bool) {
        if seen {
            self.comment_help.unseen.remove(on);
        } else {
            self.comment_help.unseen.insert(on.to_owned());
        }
    }

    pub(crate) fn help_hung_on(&self) -> &str {
        &self.comment_help.hung
    }

    /// The field the caret is in.
    #[must_use]
    pub fn help_focused_field(&self) -> Option<Field> {
        let (field, ..) = self.comment_help.focused.as_ref()?;
        self.help_focused(*field).then_some(*field)
    }

    fn help_support(&self) -> Option<Support> {
        let abilities = &self.pull_page()?.detail.as_ref()?.capabilities;
        let support = Support {
            mentions: abilities.mentions == Some(true),
            sigils: abilities.reference_sigils.clone(),
        };
        support.completes().then_some(support)
    }

    fn help_project(&self) -> Option<String> {
        let shown = self.shown_pull()?;
        Some(shown.payload.get("projectId")?.as_str()?.to_owned())
    }

    /// What is being typed at the caret of the field, where its list is open.
    #[must_use]
    pub fn help_trigger(&self, field: Field) -> Option<Trigger> {
        // While a field is dictated into it holds still, and lists nothing.
        if field == Field::Note || !self.help_focused(field) || self.field_is_held(field) {
            return None;
        }
        let edit = self.help_edit(field)?;
        if edit.anchor != edit.focus {
            return None;
        }
        comment_help::detect(&edit.text, edit.focus, &self.help_support()?)
            .filter(|trigger| Some(trigger.start) != self.comment_help.dismissed)
    }

    /// The caret came into the field, or left it.
    pub fn help_focus(&mut self, field: Field, on: bool, now: Millis) {
        if !on {
            // What the pane shows may have changed before the caret is said to have left.
            let focused = self.comment_help.focused.as_ref();
            let note = field == Field::Note
                && focused.is_some_and(|(one, _, pane)| *one == field && *pane == self.pane());
            if note || self.help_focused(field) {
                self.comment_help.focused = None;
            }
            return;
        }
        if self.help_focused(field) {
            return;
        }
        let Some(page) = self.help_page(field) else {
            return;
        };
        self.comment_help.seen = self
            .help_edit(field)
            .map(|edit| edit.text.to_string())
            .unwrap_or_default();
        self.comment_help.dismissed = None;
        self.comment_help.focused = Some((field, page, self.pane()));
        self.help_look(now);
    }

    /// The field's text or caret changed by the person's own doing.
    pub fn help_typed(&mut self, field: Field, now: Millis) {
        self.help_focus(field, true, now);
        let text = self.help_edit(field).map(|edit| edit.text.to_string());
        let Some(text) = text else { return };
        if text != self.comment_help.seen {
            self.comment_help.dismissed = None;
            self.comment_help.seen = text;
        }
        self.help_look(now);
    }

    fn help_open(&self) -> Option<Trigger> {
        let (field, ..) = self.comment_help.focused.as_ref()?;
        self.help_trigger(*field)
    }

    /// Asks the host for what the open list needs.
    fn help_look(&mut self, now: Millis) {
        let Some(trigger) = self.help_open() else {
            self.comment_help.rested = None;
            self.comment_help.due = None;
            return;
        };
        let key = comment_help::key(&trigger);
        let waited = self.comment_help.due.as_ref().map(|(_, key)| key);
        if waited != Some(&key) {
            self.comment_help.due =
                (self.comment_help.rested.as_ref() != Some(&key)).then(|| (now + REST, key));
        }
        self.help_ask(&trigger, now);
    }

    fn help_asked(&self, trigger: &Trigger) -> Option<Asked> {
        let search = comment_help::search(trigger.sigil, self.comment_help.rested.as_deref());
        Some((self.help_project()?, trigger.sigil, search))
    }

    fn help_ask(&mut self, trigger: &Trigger, now: Millis) {
        let Some(asked) = self.help_asked(trigger) else {
            return;
        };
        match self.comment_help.answers.get(&asked) {
            Some((_, None)) => return,
            Some((at, Some(Ok(_)))) if now - at < LASTS => return,
            // A failure is asked again, but not at once.
            Some((at, Some(Err(())))) if now - at < LASTS / 6 => return,
            _ => {}
        }
        self.comment_help.answers.insert(asked.clone(), (now, None));
        let (project, sigil, search) = &asked;
        let mut payload = if *sigil == '@' {
            json!({"kind": "authors", "projectId": project})
        } else {
            json!({"kind": "references", "projectId": project, "sigil": sigil.to_string()})
        };
        if let Some(search) = search {
            payload["query"] = Value::from(search.as_str());
        }
        self.call(Call::read(OPTIONS, payload), move |main, answer| {
            let options = answer
                .ok()
                .and_then(|answer| serde_json::from_value::<Options>(answer).ok())
                .ok_or(());
            if let Ok(options) = &options {
                let of = (asked.0.clone(), asked.1);
                main.comment_help.last.insert(of, options.clone());
            }
            if let Some(held) = main.comment_help.answers.get_mut(&asked) {
                held.1 = Some(options);
            }
        });
    }

    /// The typing rested: the host is searched. Gives when to look again.
    pub(crate) fn help_tick(&mut self, now: Millis) -> Option<Millis> {
        let due = self.comment_help.due.as_ref().map(|(due, _)| *due)?;
        if due > now {
            return Some(due);
        }
        // Every pane runs the timers: the one with the field asks.
        let focused = self.comment_help.focused.as_ref();
        if focused.is_some_and(|(.., pane)| *pane != self.pane()) {
            return None;
        }
        let (_, key) = self.comment_help.due.take()?;
        self.comment_help.rested = Some(key);
        if let Some(trigger) = self.help_open() {
            self.help_ask(&trigger, now);
        }
        None
    }

    /// The open list of the field.
    #[must_use]
    pub fn help_list(&self, field: Field) -> Option<List> {
        // A list does not lie over other content while its field is out of sight.
        if self.comment_help.unseen.contains(&self.comment_help.hung) {
            return None;
        }
        let trigger = self.help_trigger(field)?;
        let asked = self.help_asked(&trigger)?;
        let answer = self.comment_help.answers.get(&asked);
        let answer = answer.and_then(|(_, answer)| answer.as_ref());
        // Until the host answers, what it said last narrows here.
        let options = match answer {
            Some(Ok(options)) => Some(options),
            _ => self.comment_help.last.get(&(asked.0.clone(), asked.1)),
        };
        let rows = options
            .map(|options| comment_help::completions(&trigger, options))
            .unwrap_or_default();
        let (query, index) = &self.comment_help.highlight;
        let active = if *query == trigger.query {
            (*index).min(rows.len().saturating_sub(1))
        } else {
            0
        };
        let pending = answer.is_none()
            || self.comment_help.rested.as_deref() != Some(&comment_help::key(&trigger));
        Some(List {
            rows,
            active,
            pending,
            failed: matches!(answer, Some(Err(()))),
            trigger,
        })
    }

    pub fn help_highlight(&mut self, field: Field, index: usize) {
        if let Some(trigger) = self.help_trigger(field) {
            self.comment_help.highlight = (trigger.query, index);
        }
    }

    /// The keys of the open list, before the field has them. True when the key was the list's.
    pub fn help_key(&mut self, field: Field, event: &KeyEvent) -> bool {
        let Some(list) = self.help_list(field) else {
            return false;
        };
        if event.key == Key::Escape {
            self.comment_help.dismissed = Some(list.trigger.start);
            return true;
        }
        let mods = event.mods;
        let plain = !(mods.shift || mods.cmd || mods.ctrl || mods.alt || mods.logo);
        let count = list.rows.len();
        if count == 0 || !plain {
            return false;
        }
        match event.key {
            Key::Up | Key::Down => {
                let step = if event.key == Key::Down { 1 } else { count - 1 };
                self.help_highlight(field, (list.active + step) % count);
                true
            }
            Key::Enter | Key::Tab => {
                if let Some(row) = list.rows.get(list.active) {
                    self.help_choose(field, &row.token());
                }
                true
            }
            _ => false,
        }
    }

    /// Puts the chosen words in the place of what was typed.
    pub fn help_choose(&mut self, field: Field, token: &str) {
        let Some(trigger) = self.help_trigger(field) else {
            return;
        };
        let Some(edit) = self.help_edit_mut(field) else {
            return;
        };
        let put = comment_help::insert(&edit.text, &trigger, token);
        edit.set_selection(trigger.start, trigger.end);
        edit.insert(&put.words);
        edit.set_selection(put.cursor, put.cursor);
        let text = edit.text.to_string();
        self.comment_help.seen = text;
        self.comment_help.dismissed = put.still_triggers.then_some(trigger.start);
    }
}
