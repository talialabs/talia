//! Changing a pull request itself: the pickers of its labels, whose picks go when it closes, and
//! of its reviewers, whose picks go only by the button that names them (the host sends each one
//! asked a message), and the title and description rewritten in place.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rune::{TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::commits::{pulls, refusal_words};
use talia_native_client::pull_edit::{self, BATCH, Labels, People, Pick};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal, pull_review};

use super::commits::pulls::Shown;
use super::notices::Notice;
use super::{Main, PaneId};
use crate::steady::SHOWN_FOR;

pub const WAKE: WakeKey = WakeKey::new(100);
/// How long the typing rests before the host is asked.
const REST: Millis = 250;
const WITHIN: Duration = Duration::from_secs(120);

const LABEL_CANDIDATES: &str = "pullRequests.labelCandidates";
const SET_LABELS: &str = "pullRequests.setLabels";
const REVIEWER_CANDIDATES: &str = "pullRequests.reviewerCandidates";
const REQUEST_REVIEWERS: &str = "pullRequests.requestReviewers";
const UPDATE: &str = "pullRequests.update";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Labels,
    Reviewers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Title,
    Body,
}

/// A person as they are sent: who and what kind.
type Asked = (String, String, String);

/// The open picker.
pub struct Picker {
    /// The page it was opened on.
    page: String,
    shown: Shown,
    pub kind: Kind,
    number: u64,
    pub query: TextEdit,
    pub labels: Option<Result<Labels, String>>,
    pub people: Option<Result<People, String>>,
    /// What the host was last asked for, and its answer.
    searched: Option<(String, Option<Result<People, String>>)>,
    pub label_draft: Vec<(String, Pick<String>)>,
    pub people_draft: Vec<(String, Pick<Asked>)>,
    typed: String,
    due: Option<Millis>,
}

impl Picker {
    /// The host's answer to what is typed now.
    #[must_use]
    pub fn found(&self) -> Option<&Result<People, String>> {
        let (query, answer) = self.searched.as_ref()?;
        (query == self.query.text.trim()).then_some(answer.as_ref()?)
    }
}

#[derive(Default)]
pub struct State {
    blank: TextEdit,
    picker: Option<Picker>,
    /// Fields being rewritten, by page; what is typed stays while the app runs.
    fields: HashMap<(String, Part), Field>,
    saving: HashMap<(String, Part), u64>,
    tries: u64,
}

/// A title or description being rewritten.
struct Field {
    typed: TextEdit,
    /// What the host had when the rewriting began, or when it was last found changed.
    from: String,
    /// What the host was found to have instead, which is shown before anything goes over it, and
    /// when.
    changed: Option<(String, Millis)>,
    /// A box was ticked: the person typed none of it, so it is never kept to be sent later.
    tick: bool,
}

impl State {
    pub(super) fn take_over(&mut self, old: Self) {
        self.fields = old.fields;
        self.fields.retain(|_, field| !field.tick);
    }
}

/// One write of those a closing picker sends.
struct Write {
    method: &'static str,
    payload: Value,
    failed: String,
    hint: &'static str,
}

impl Main {
    fn edit_key(&self) -> Option<String> {
        self.shown_pull().map(|shown| shown.key)
    }

    /// The picker open on the shown page.
    #[must_use]
    pub fn pull_picker(&self) -> Option<&Picker> {
        let picker = self.pull_edit.picker.as_ref()?;
        (self.edit_key()? == picker.page).then_some(picker)
    }

    fn picker_mut(&mut self) -> Option<&mut Picker> {
        self.pull_picker()?;
        self.pull_edit.picker.as_mut()
    }

    /// Opens this picker; a second press closes it.
    pub fn toggle_pull_picker(&mut self, page: &str, kind: Kind) {
        if !self.pull_may_write() || self.edit_key().as_deref() != Some(page) {
            return;
        }
        if self.pull_picker().is_some_and(|open| open.kind == kind) {
            self.close_pull_picker();
            return;
        }
        self.close_pull_picker();
        let Some(shown) = self.shown_pull() else {
            return;
        };
        self.pull_edit.tries += 1;
        let number = self.pull_edit.tries;
        let payload = shown.payload.clone();
        self.pull_edit.picker = Some(Picker {
            page: shown.key.clone(),
            shown,
            kind,
            number,
            query: TextEdit::default(),
            labels: None,
            people: None,
            searched: None,
            label_draft: Vec::new(),
            people_draft: Vec::new(),
            typed: String::new(),
            due: None,
        });
        let method = match kind {
            Kind::Labels => LABEL_CANDIDATES,
            Kind::Reviewers => REVIEWER_CANDIDATES,
        };
        self.call(Call::read(method, payload), move |main, answer| {
            let Some(picker) = main.pull_edit.picker.as_mut() else {
                return;
            };
            if picker.number != number {
                return;
            }
            match picker.kind {
                Kind::Labels => picker.labels = Some(read(answer)),
                Kind::Reviewers => picker.people = Some(read(answer)),
            }
        });
    }

    #[must_use]
    pub fn pull_picker_query(&self) -> &TextEdit {
        self.pull_picker()
            .map_or(&self.pull_edit.blank, |picker| &picker.query)
    }

    pub(crate) fn pull_picker_query_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let open = self.with_pane(pane, |main| main.pull_picker().is_some())?;
        let picker = self.pull_edit.picker.as_mut().filter(|_| open)?;
        Some(&mut picker.query)
    }

    pub fn toggle_pull_candidate(&mut self, name: &str) {
        let Some(picker) = self.picker_mut() else {
            return;
        };
        let Some(Ok(labels)) = &picker.labels else {
            return;
        };
        let Some(label) = labels.candidates.iter().find(|one| one.name == name) else {
            return;
        };
        let applied = label.is_applied;
        pull_edit::toggle(&mut picker.label_draft, name, name.to_owned(), applied);
    }

    pub fn toggle_pull_reviewer(&mut self, key: &str) {
        let Some(picker) = self.picker_mut() else {
            return;
        };
        let loaded = match &picker.people {
            Some(Ok(people)) => people.candidates.as_slice(),
            _ => return,
        };
        let searched = match picker.found() {
            Some(Ok(people)) => people.candidates.as_slice(),
            _ => &[],
        };
        let Some(person) = loaded.iter().chain(searched).find(|one| one.key() == key) else {
            return;
        };
        let item = (person.id.clone(), person.kind.clone(), person.login.clone());
        let requested = person.is_requested;
        pull_edit::toggle(&mut picker.people_draft, key, item, requested);
    }

    /// What the send button of the reviewers' picker says: who is asked and whose request is
    /// taken back. `None` while the picks are what the host has.
    #[must_use]
    pub fn pull_reviewer_words(&self) -> Option<String> {
        let (add, remove) = reviewer_changes(self.pull_picker()?);
        let (add, remove) = (names(&add), names(&remove));
        match (add.is_empty(), remove.is_empty()) {
            (false, false) => Some(format!(
                "Ask {add} for a review, take back the request to {remove}"
            )),
            (false, true) => Some(format!("Ask {add} for a review")),
            (true, false) => Some(format!("Take back the request to {remove}")),
            (true, true) => None,
        }
    }

    /// Sends the picked reviewers, if the button pressed still says who they are.
    pub fn send_pull_reviewers(&mut self, page: &str, words: &str) {
        if !self.pull_may_write()
            || self.edit_key().as_deref() != Some(page)
            || self.pull_reviewer_words().as_deref() != Some(words)
        {
            return;
        }
        let Some(picker) = self.pull_edit.picker.take() else {
            return;
        };
        self.notice = None;
        self.send_writes(
            picker.shown.clone(),
            reviewer_writes(&picker).into_iter(),
            false,
        );
    }

    /// Closes the picker. Labels that differ from what the host has are sent; reviewers are not.
    pub fn close_pull_picker(&mut self) {
        if self.pull_picker().is_none() {
            // One left open on another page was never closed: nothing of it goes.
            self.pull_edit.picker = None;
            return;
        }
        let Some(picker) = self.pull_edit.picker.take() else {
            return;
        };
        let writes = match picker.kind {
            Kind::Labels => label_writes(&picker),
            Kind::Reviewers => Vec::new(),
        };
        if !writes.is_empty() {
            self.notice = None;
            self.send_writes(picker.shown, writes.into_iter(), false);
        }
    }

    /// One after the other, then the page is read again.
    fn send_writes(&mut self, shown: Shown, mut writes: std::vec::IntoIter<Write>, later: bool) {
        let Some(write) = writes.next() else {
            self.reread_pull(shown);
            return;
        };
        let call = Call::change(write.method, write.payload).within(WITHIN);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.send_writes(shown, writes, true),
            Err(refusal) => {
                main.edit_failed(&refusal, shown.number, &write.failed, write.hint, later);
                // What is left goes only where the host itself answered.
                if refusal.never_sent() || pull_review::unsure(&refusal) {
                    main.reread_pull(shown);
                } else {
                    main.send_writes(shown, writes, true);
                }
            }
        });
    }

    /// `later`: an earlier part of the same press has gone out already.
    fn edit_failed(
        &mut self,
        refusal: &Refusal,
        number: u64,
        failed: &str,
        hint: &str,
        later: bool,
    ) {
        let words = refusal_words(refusal);
        let notice = if refusal.never_sent() {
            let gone = if later {
                "The rest was not sent."
            } else {
                "Nothing was sent."
            };
            Notice::error(failed).text(format!("#{number}: {words} {gone}"))
        } else if pull_review::unsure(refusal) {
            Notice::error("No answer came; it may have been done")
                .text(format!("#{number}: look at it before trying again."))
        } else {
            let why = pull_review::readable_failure(&words, hint);
            Notice::error(failed).text(format!("#{number}: {why}"))
        };
        self.notify(notice);
    }

    /// The search of the reviewers' picker: asks the host once the typing rests.
    pub(crate) fn pull_edit_tick(&mut self, now: Millis) -> Option<Millis> {
        let picker = self.picker_mut()?;
        if picker.kind != Kind::Reviewers {
            return None;
        }
        if picker.typed != picker.query.text {
            picker.typed.clone_from(&picker.query.text);
            picker.due = Some(now + REST);
            return picker.due;
        }
        if picker.due.is_none_or(|due| due > now) {
            return picker.due;
        }
        picker.due = None;
        let searchable = self
            .pull_page()
            .and_then(|page| page.detail.as_ref())
            .is_some_and(|detail| detail.capabilities.reviewers.search_candidates == Some(true));
        let picker = self.pull_edit.picker.as_ref()?;
        let loaded = picker.people.as_ref().and_then(|one| one.as_ref().ok());
        let query = pull_edit::host_query(loaded, searchable, &picker.query.text)?;
        let number = picker.number;
        let mut payload = picker.shown.payload.clone();
        payload["query"] = json!(query);
        self.pull_edit.picker.as_mut()?.searched = Some((query.clone(), None));
        self.call(
            Call::read(REVIEWER_CANDIDATES, payload),
            move |main, answer| {
                if let Some(picker) = main.pull_edit.picker.as_mut()
                    && picker.number == number
                    && let Some((asked, found)) = picker.searched.as_mut()
                    && *asked == query
                {
                    *found = Some(read(answer));
                }
            },
        );
        None
    }

    /// The field of the title or the description, while it is being rewritten.
    #[must_use]
    pub fn pull_field(&self, part: Part) -> Option<&TextEdit> {
        let field = self.pull_edit.fields.get(&(self.edit_key()?, part))?;
        Some(&field.typed)
    }

    /// What the host has now, where Save found it changed since the rewriting began.
    #[must_use]
    pub fn pull_field_changed(&self, part: Part) -> Option<&str> {
        let field = self.pull_edit.fields.get(&(self.edit_key()?, part))?;
        field.changed.as_ref().map(|(now, _)| now.as_str())
    }

    pub(crate) fn pull_field_mut(&mut self, pane: PaneId, part: Part) -> Option<&mut TextEdit> {
        let key = self.with_pane(pane, Self::edit_key)??;
        let field = self.pull_edit.fields.get_mut(&(key, part))?;
        Some(&mut field.typed)
    }

    #[must_use]
    pub fn pull_saving(&self, part: Part) -> bool {
        self.edit_key()
            .is_some_and(|key| self.pull_edit.saving.contains_key(&(key, part)))
    }

    pub fn edit_pull(&mut self, part: Part) {
        let Some(key) = self.edit_key() else { return };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let text = match part {
            Part::Title => detail.title.clone(),
            Part::Body => detail.body.clone(),
        };
        let field = Field {
            typed: TextEdit::new(text.clone()),
            from: text,
            changed: None,
            tick: false,
        };
        self.pull_edit.fields.insert((key, part), field);
    }

    /// On how many pull requests a title or a description of the person's own waits.
    pub(super) fn pulls_rewritten(&self) -> usize {
        let typed = |field: &Field| {
            let words = field.typed.text.trim();
            !field.tick && !words.is_empty() && field.typed.text != field.from
        };
        let pages: HashSet<&str> = { self.pull_edit.fields.iter() }
            .filter(|(_, field)| typed(field))
            .map(|((page, _), _)| page.as_str())
            .collect();
        pages.len()
    }

    pub fn cancel_pull_edit(&mut self, page: &str, part: Part) {
        if self.edit_key().as_deref() == Some(page) {
            self.pull_edit.fields.remove(&(page.to_owned(), part));
        }
    }

    /// Writes the field to the host, which is read first: what somebody else has written there
    /// since the rewriting began is shown, and goes only under a second press. The field stays
    /// open, with its words, until the host has them.
    pub fn save_pull_edit(&mut self, page: &str, part: Part, now: Millis) {
        let may = self.pull_may_write();
        let Some(shown) = self.shown_pull().filter(|shown| may && shown.key == page) else {
            return;
        };
        let at = (shown.key.clone(), part);
        let Some(field) = self.pull_edit.fields.get(&at) else {
            return;
        };
        // "Save over it" takes no press this soon after it appears: a press meant for "Save", such as
        // the second of a slow double click, has not read the newer text.
        let too_soon = field
            .changed
            .as_ref()
            .is_some_and(|(_, at)| now < at + SHOWN_FOR);
        if self.pull_edit.saving.contains_key(&at) || too_soon {
            return;
        }
        let typed = field.typed.text.clone();
        let value = match part {
            Part::Title => typed.trim().to_owned(),
            Part::Body => typed.clone(),
        };
        // Nothing of the person's to send.
        if value == field.from || (part == Part::Title && value.is_empty()) {
            self.pull_edit.fields.remove(&at);
            return;
        }
        self.pull_edit.tries += 1;
        let number = self.pull_edit.tries;
        self.pull_edit.saving.insert(at.clone(), number);
        self.notice = None;
        self.note_time(now);
        let save = Save {
            shown,
            at,
            number,
            typed,
            value,
            pressed: now,
        };
        let payload = json!({ "reference": save.shown.payload });
        // Not `Call::read`, which would be asked again on a new connection and send the words
        // long after the press.
        let call = Call::change(pulls::INVALIDATE, payload).within(WITHIN);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.compare_pull_edit(save),
            Err(refusal) => main.pull_edit_unread(&save, &refusal),
        });
    }

    fn compare_pull_edit(&mut self, save: Save) {
        let mut payload = save.shown.payload.clone();
        payload["allowStale"] = false.into();
        let call = Call::change(pulls::DETAIL, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let name = match save.at.1 {
                Part::Title => "title",
                Part::Body => "body",
            };
            let now = answer.and_then(|detail| {
                let now = detail[name].as_str().map(str::to_owned);
                now.ok_or_else(|| Refusal {
                    tag: String::new(),
                    text: "The host's answer could not be read.".to_owned(),
                })
            });
            match now {
                Ok(now) => main.send_pull_edit(save, now),
                Err(refusal) => main.pull_edit_unread(&save, &refusal),
            }
        });
    }

    fn send_pull_edit(&mut self, save: Save, now: String) {
        let Save {
            shown,
            at,
            number,
            typed,
            value,
            pressed,
        } = save;
        if self.pull_edit.saving.get(&at) != Some(&number) {
            return;
        }
        let seen = self.time_noted();
        let away = self.edit_key().as_ref() != Some(&at.0);
        let Some(field) = self.pull_edit.fields.get_mut(&at) else {
            self.pull_edit.saving.remove(&at);
            return;
        };
        if now == value {
            self.pull_edit.saving.remove(&at);
            if field.typed.text == typed {
                self.pull_edit.fields.remove(&at);
            }
            self.reread_pull(shown);
            return;
        }
        if now != field.from && field.tick {
            self.pull_edit.saving.remove(&at);
            self.pull_edit.fields.remove(&at);
            let number = shown.number;
            let said = format!(
                "#{number}: The description was changed on the host. Look at it and tick again."
            );
            self.notify(Notice::error("Could not save the description").text(said));
            self.reread_pull(shown);
            return;
        }
        if now != field.from {
            field.from.clone_from(&now);
            field.changed = Some((now, seen));
            self.pull_edit.saving.remove(&at);
            if away {
                let failed = match at.1 {
                    Part::Title => "The title could not be saved",
                    Part::Body => "Could not save the description",
                };
                self.not_saved_over(failed, shown.number);
            }
            self.reread_pull(shown);
            return;
        }
        let (name, failed, hint) = match at.1 {
            Part::Title => (
                "title",
                "The title could not be saved",
                "The host refused the new title.",
            ),
            Part::Body => (
                "body",
                "Could not save the description",
                "The host refused the new description.",
            ),
        };
        if self.pressed_too_long_ago(pressed) {
            self.drop_tick(&at);
            self.pull_edit.saving.remove(&at);
            let number = shown.number;
            let said =
                format!("#{number}: Reading it again took more than 15 seconds. Nothing was sent.");
            self.notify(Notice::error(failed).text(said));
            return;
        }
        let mut payload = shown.payload.clone();
        payload[name] = json!(value);
        let call = Call::change(UPDATE, payload).within(WITHIN).since(pressed);
        self.call(call, move |main, answer| {
            if main.pull_edit.saving.get(&at) != Some(&number) {
                return;
            }
            main.pull_edit.saving.remove(&at);
            match answer {
                Ok(_) => {
                    // Words typed since are kept, over what was just written.
                    if let Some(field) = main.pull_edit.fields.get_mut(&at) {
                        if field.typed.text == typed {
                            main.pull_edit.fields.remove(&at);
                        } else {
                            field.from = value;
                            field.changed = None;
                        }
                    }
                    main.reread_pull(shown);
                }
                Err(refusal) => {
                    main.drop_tick(&at);
                    main.edit_failed(&refusal, shown.number, failed, hint, false);
                    if !refusal.never_sent() {
                        main.reread_pull(shown);
                    }
                }
            }
        });
    }

    /// Forgets the body a box was ticked in, after a save that did not go through: the box
    /// shows what the host has, to be ticked again.
    fn drop_tick(&mut self, at: &(String, Part)) {
        if self
            .pull_edit
            .fields
            .get(at)
            .is_some_and(|field| field.tick)
        {
            self.pull_edit.fields.remove(at);
        }
    }

    /// The body with a box ticked, as the field a save is made from.
    pub(super) fn pull_tick_field(&mut self, body: String) {
        self.edit_pull(Part::Body);
        let Some(key) = self.edit_key() else { return };
        if let Some(field) = self.pull_edit.fields.get_mut(&(key, Part::Body)) {
            field.typed = TextEdit::new(body);
            field.tick = true;
        }
    }

    /// The host could not be read before the words went: nothing was written.
    fn pull_edit_unread(&mut self, save: &Save, refusal: &Refusal) {
        if self.pull_edit.saving.get(&save.at) != Some(&save.number) {
            return;
        }
        self.pull_edit.saving.remove(&save.at);
        self.drop_tick(&save.at);
        let failed = match save.at.1 {
            Part::Title => "The title could not be saved",
            Part::Body => "Could not save the description",
        };
        let words = refusal_words(refusal);
        let number = save.shown.number;
        let notice = Notice::error(failed).text(format!("#{number}: {words} Nothing was sent."));
        self.notify(notice);
    }
}

/// What one press of Save is sending.
struct Save {
    shown: Shown,
    at: (String, Part),
    number: u64,
    /// The field as it was pressed.
    typed: String,
    /// What goes to the host.
    value: String,
    /// When Save was pressed.
    pressed: Millis,
}

fn read<T: Listed>(answer: Result<Value, Refusal>) -> Result<T, String> {
    let value = answer.map_err(|refusal| refusal_words(&refusal))?;
    T::read(value).ok_or_else(|| "The host's answer could not be read.".to_owned())
}

trait Listed: Sized {
    fn read(value: Value) -> Option<Self>;
}

impl Listed for Labels {
    fn read(value: Value) -> Option<Self> {
        pull_edit::parse(value)
    }
}

impl Listed for People {
    fn read(value: Value) -> Option<Self> {
        pull_edit::parse(value)
    }
}

fn label_writes(picker: &Picker) -> Vec<Write> {
    let Some(Ok(labels)) = &picker.labels else {
        return Vec::new();
    };
    let applied = |name: &str, _: &String| {
        let now = labels.candidates.iter().find(|one| one.name == name);
        now.is_some_and(|label| label.is_applied)
    };
    let (add, remove) = pull_edit::changes(picker.label_draft.clone(), applied);
    let write = |names: &[String], applied: bool| {
        let mut payload = picker.shown.payload.clone();
        payload["labels"] = json!(names);
        payload["applied"] = json!(applied);
        let list = names.join(", ");
        Write {
            method: SET_LABELS,
            payload,
            failed: if applied {
                format!("Could not put {list} on")
            } else {
                format!("Could not take {list} off")
            },
            hint: "The host refused it. Check that you have triage access on this repository.",
        }
    };
    // Adding first keeps the labels from showing none between the two.
    let added = add.chunks(BATCH).map(|names| write(names, true));
    let removed = remove.chunks(BATCH).map(|names| write(names, false));
    added.chain(removed).collect()
}

/// Logins as a sentence has them.
fn names(people: &[Asked]) -> String {
    let logins: Vec<&str> = people.iter().map(|(_, _, login)| login.as_str()).collect();
    match logins.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => logins.concat(),
    }
}

/// Who is to be asked and whose request is to be taken back.
fn reviewer_changes(picker: &Picker) -> (Vec<Asked>, Vec<Asked>) {
    let Some(Ok(people)) = &picker.people else {
        return (Vec::new(), Vec::new());
    };
    // Those loaded first: they carry what the host has asked already.
    let searched = match &picker.searched {
        Some((_, Some(Ok(found)))) => found.candidates.as_slice(),
        _ => &[],
    };
    let requested = |key: &str, _: &Asked| {
        let mut all = people.candidates.iter().chain(searched);
        all.find(|one| one.key() == key)
            .is_some_and(|person| person.is_requested)
    };
    pull_edit::changes(picker.people_draft.clone(), requested)
}

fn reviewer_writes(picker: &Picker) -> Vec<Write> {
    let (add, remove) = reviewer_changes(picker);
    let write = |people: &[Asked], requested: bool| {
        let mut payload = picker.shown.payload.clone();
        let who = people.iter();
        payload["reviewers"] = who
            .map(|(id, kind, _)| json!({"id": id, "kind": kind}))
            .collect();
        payload["requested"] = json!(requested);
        let logins = names(people);
        Write {
            method: REQUEST_REVIEWERS,
            payload,
            failed: if requested {
                format!("Could not ask {logins} for a review")
            } else {
                format!("Could not take back the review request to {logins}")
            },
            hint: "The host refused it. Check that you have write access on this repository, and \
                   that they still have access to it.",
        }
    };
    // Removing first lets a host that keeps one reviewer take the new one.
    let removed = remove.chunks(BATCH).map(|some| write(some, false));
    let added = add.chunks(BATCH).map(|some| write(some, true));
    removed.chain(added).collect()
}
