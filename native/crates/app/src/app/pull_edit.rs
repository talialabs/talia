//! Changing a pull request itself: the pickers of its labels, whose picks go when it closes, and
//! of its reviewers, whose picks go only by the button that names them (the host sends each one
//! asked a message), and the title and description rewritten in place.

use std::collections::HashMap;
use std::time::Duration;

use rune::{TextEdit, WakeKey};
use serde_json::{Value, json};
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_edit::{self, BATCH, Labels, People, Pick};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal, pull_review};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;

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
    fields: HashMap<(String, Part), TextEdit>,
    saving: HashMap<(String, Part), u64>,
    tries: u64,
}

impl State {
    pub(super) fn take_over(&mut self, old: Self) {
        self.fields = old.fields;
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

    pub(crate) fn pull_picker_query_mut(&mut self) -> Option<&mut TextEdit> {
        self.picker_mut().map(|picker| &mut picker.query)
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
        self.send_writes(picker.shown.clone(), reviewer_writes(&picker).into_iter());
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
            self.send_writes(picker.shown, writes.into_iter());
        }
    }

    /// One after the other, then the page is read again.
    fn send_writes(&mut self, shown: Shown, mut writes: std::vec::IntoIter<Write>) {
        let Some(write) = writes.next() else {
            self.reread_pull(shown);
            return;
        };
        let call = Call::change(write.method, write.payload).within(WITHIN);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.send_writes(shown, writes),
            Err(refusal) => {
                main.edit_failed(&refusal, shown.number, &write.failed, write.hint);
                // What is left goes only where the host itself answered.
                if refusal.never_sent() || pull_review::unsure(&refusal) {
                    main.reread_pull(shown);
                } else {
                    main.send_writes(shown, writes);
                }
            }
        });
    }

    fn edit_failed(&mut self, refusal: &Refusal, number: u64, failed: &str, hint: &str) {
        let words = refusal_words(refusal);
        let notice = if refusal.never_sent() {
            Notice::error(failed).text(format!("#{number}: {words} Nothing was sent."))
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
        self.pull_edit.fields.get(&(self.edit_key()?, part))
    }

    pub(crate) fn pull_field_mut(&mut self, part: Part) -> Option<&mut TextEdit> {
        let key = self.edit_key()?;
        self.pull_edit.fields.get_mut(&(key, part))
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
        self.pull_edit
            .fields
            .insert((key, part), TextEdit::new(text));
    }

    pub fn cancel_pull_edit(&mut self, part: Part) {
        if let Some(key) = self.edit_key() {
            self.pull_edit.fields.remove(&(key, part));
        }
    }

    /// Writes the field to the host. It stays open, with its words, until the host has them.
    pub fn save_pull_edit(&mut self, page: &str, part: Part) {
        let may = self.pull_may_write();
        let Some(shown) = self.shown_pull().filter(|shown| may && shown.key == page) else {
            return;
        };
        let at = (shown.key.clone(), part);
        let Some(typed) = self.pull_edit.fields.get(&at).map(|one| one.text.clone()) else {
            return;
        };
        if self.pull_edit.saving.contains_key(&at) {
            return;
        }
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let (field, value, failed, hint) = match part {
            Part::Title => (
                "title",
                typed.trim().to_owned(),
                "The title could not be saved",
                "The host refused the new title.",
            ),
            Part::Body => (
                "body",
                typed.clone(),
                "Could not save the description",
                "The host refused the new description.",
            ),
        };
        let unchanged = match part {
            Part::Title => value.is_empty() || value == detail.title,
            Part::Body => value == detail.body,
        };
        if unchanged {
            self.pull_edit.fields.remove(&at);
            return;
        }
        self.pull_edit.tries += 1;
        let number = self.pull_edit.tries;
        self.pull_edit.saving.insert(at.clone(), number);
        self.notice = None;
        let mut payload = shown.payload.clone();
        payload[field] = json!(value);
        let call = Call::change(UPDATE, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            if main.pull_edit.saving.get(&at) != Some(&number) {
                return;
            }
            main.pull_edit.saving.remove(&at);
            match answer {
                Ok(_) => {
                    // Words typed since are kept.
                    if main
                        .pull_edit
                        .fields
                        .get(&at)
                        .is_some_and(|one| one.text == typed)
                    {
                        main.pull_edit.fields.remove(&at);
                    }
                    main.reread_pull(shown);
                }
                Err(refusal) => {
                    main.edit_failed(&refusal, shown.number, failed, hint);
                    if !refusal.never_sent() {
                        main.reread_pull(shown);
                    }
                }
            }
        });
    }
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
