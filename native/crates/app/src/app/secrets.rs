//! What is typed into the secret cards of a pane's thread.
//!
//! It stands in these fields and goes from them into one request, `secrets.answerRequest`, and
//! nowhere else. The fields keep no history, nothing can be copied out of them, and dropping one
//! wipes it: a form is dropped once its card is answered, and all of them when another thread or
//! another server is shown.

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::secret::{self, Request};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, Refusal, commits};

use crate::app::right::Surface;
use crate::app::{Main, Pane};
use crate::keys::settled;

const UNANSWERED: &str = "Could not answer the request. Try again.";

/// The card of one request that can be answered.
pub struct Form {
    /// One for each input of the request.
    pub fields: Vec<TextEdit>,
    /// Which of them show what is typed.
    pub shown: Vec<bool>,
    pub busy: bool,
    pub error: Option<String>,
    /// Saved or declined here: the card is going by the person's own hand.
    answered: bool,
    /// The keyboard is in the card.
    held: bool,
    revision: u64,
}

/// An input that is not secret is always shown, in a field of the same kind.
fn field(shown: bool) -> TextEdit {
    let mut field = TextEdit::new("").secure();
    field.set_revealed(shown);
    field
}

impl Form {
    fn new(asked: &Request) -> Self {
        let shown: Vec<bool> = asked.inputs.iter().map(|input| !input.secret).collect();
        Self {
            fields: shown.iter().map(|shown| field(*shown)).collect(),
            shown,
            busy: false,
            error: None,
            answered: false,
            held: false,
            revision: 0,
        }
    }

    fn typed(&self) -> impl Iterator<Item = &str> + Clone {
        self.fields.iter().map(|field| field.text.as_str())
    }

    /// Whether Save has something to send.
    #[must_use]
    pub fn complete(&self, asked: &Request) -> bool {
        asked.complete(self.typed())
    }

    /// Whether the card has the keyboard, or words.
    fn begun(&self) -> bool {
        self.held || self.typed().any(|words| !words.is_empty())
    }

    fn empty(&mut self) {
        let shown = self.shown.iter();
        self.fields = shown.map(|shown| field(*shown)).collect();
    }
}

/// Only the app's own sentence for the server's reason, or the server's words about the session:
/// anything else could repeat what was sent.
fn told(refusal: Refusal) -> String {
    let said = match refusal.tag.as_str() {
        "SecretRequestError" => secret::failure(&refusal.text),
        "EnvironmentAuthorizationError" if !refusal.text.trim().is_empty() => {
            Some(commits::refusal_words(&refusal))
        }
        _ => None,
    };
    said.unwrap_or_else(|| UNANSWERED.to_owned())
}

#[derive(Default)]
pub struct Secrets {
    forms: HashMap<String, Form>,
    changes: u64,
    /// Takes what is typed for a card that has just gone.
    gone: Option<TextEdit>,
    /// A card that was being filled in has gone, and nobody here answered it. Until the person presses somewhere or
    /// types into a field, what they type beside every field may still be meant for it.
    went: bool,
    /// When the card that had the keyboard was found to have gone: a press that lands then was
    /// aimed at it, and says nothing.
    went_at: Option<f64>,
}

impl Secrets {
    #[must_use]
    pub fn form(&self, item: &str) -> Option<&Form> {
        self.forms.get(item)
    }

    /// Changes whenever something of the card does.
    pub(super) fn revision(&self, item: &str) -> Option<u64> {
        self.forms.get(item).map(|form| form.revision)
    }

    /// Whether a card holds something typed that has not been sent.
    pub(super) fn typed(&self) -> bool {
        let mut open = self.forms.values().filter(|form| !form.busy);
        open.any(|form| form.typed().any(|words| !words.is_empty()))
    }

    /// Whether the card of this item is being filled in: it has the keyboard, or words.
    pub(super) fn begun(&self, item: &str) -> bool {
        self.form(item).is_some_and(Form::begun)
    }

    /// A card went from under the person, and what they type may be the rest of a secret.
    pub(crate) fn gone_under_hand(&self) -> bool {
        self.went
    }

    /// Whether what is typed while no field has the keyboard must not go to the message: a secret
    /// is asked for, or was a moment ago.
    pub(crate) fn takes_stray_keys(&self) -> bool {
        self.went || !self.forms.is_empty()
    }

    /// The person has gone on to something else.
    pub(crate) fn moved_on(&mut self) {
        self.went = false;
        self.went_at = None;
    }

    /// A press, or a key in a field or on a button: it means nothing right after a card went
    /// from under the keyboard.
    pub(crate) fn turned_elsewhere(&mut self, clock: f64, wait: f64) {
        if self.went_at.is_none_or(|at| settled(at, clock, wait)) {
            self.moved_on();
        }
    }

    /// Whether a card has the keyboard.
    pub(crate) fn has_keyboard(&self) -> bool {
        self.forms.values().any(|form| form.held)
    }

    /// Wipes all that is typed.
    pub(super) fn clear(&mut self) {
        self.forms.clear();
        self.gone = None;
        self.went = false;
        self.went_at = None;
    }
}

impl Pane {
    /// Empties the fields of every card. The cards stay.
    pub(super) fn wipe_secrets(&mut self) {
        let items: Vec<String> = self.secrets.forms.keys().cloned().collect();
        for item in items {
            self.change_secret(&item, Form::empty);
        }
    }

    /// Changes a form and has its row drawn again.
    fn change_secret(&mut self, item: &str, change: impl FnOnce(&mut Form)) {
        let Some(form) = self.secrets.forms.get_mut(item) else {
            return;
        };
        change(form);
        self.secrets.changes += 1;
        form.revision = self.secrets.changes;
        self.revision += 1;
        let drawn = { self.rows.iter_mut() }.find(|entry| entry.row.key() == item);
        if let Some(entry) = drawn {
            entry.aside.secret = Some(self.secrets.changes);
            entry.version = self.revision;
        }
    }

    /// The field that is typed into.
    pub(crate) fn secret_field(&mut self, item: &str, index: usize) -> &mut TextEdit {
        // What the server said stays: this is also asked for when nothing was typed.
        self.change_secret(item, |_| {});
        let form = self.secrets.forms.get_mut(item);
        match form.and_then(|form| form.fields.get_mut(index)) {
            Some(field) => field,
            None => self.secrets.gone.insert(field(false)),
        }
    }
}

impl Main {
    fn asked(&self, item: &str) -> Option<&Request> {
        let mut items = self.card_items()?;
        match &items.find(|one| one.id == item)?.kind {
            Kind::Secret(asked) if asked.open() => Some(asked),
            _ => None,
        }
    }

    /// Makes the form of every card that can be answered and drops the others.
    pub(super) fn keep_secret_forms(&mut self) {
        // While the thread is not there, nothing says that a card went.
        let Some(items) = self.card_items() else {
            return;
        };
        let open: Vec<(String, Option<Form>)> = items
            .filter_map(|item| match &item.kind {
                Kind::Secret(asked) if asked.open() => {
                    let new = self.secrets.form(&item.id).is_none();
                    Some((item.id.clone(), new.then(|| Form::new(asked))))
                }
                _ => None,
            })
            .collect();
        // A pane that shows something else now has not lost a card: the person went elsewhere.
        let talks = matches!(self.surface(), None | Some(Surface::Side(_)));
        let mut went = false;
        (self.secrets.forms).retain(|item, form| {
            let stays = open.iter().any(|(one, _)| one == item);
            // An answer that is on its way is the person's own.
            // A card nobody touched takes no words with it.
            went |= talks && !stays && !form.busy && !form.answered && form.begun();
            stays
        });
        self.secrets.went |= went;
        for (item, form) in open {
            if let Some(form) = form {
                self.secrets.forms.insert(item, form);
            }
        }
    }

    /// The keyboard came into a card, or left it.
    pub(crate) fn secret_held(&mut self, item: &str, held: bool, clock: f64) {
        if !held && self.secrets.went && self.secrets.form(item).is_none() {
            self.secrets.went_at = Some(clock);
        }
        self.change_secret(item, |form| form.held = held);
        if held {
            self.where_dictated(Self::stop_dictating_for_a_secret);
        }
        // What waited behind the card while it had the keyboard may come forward.
        // A side chat's pane holds no requests of its own: the thread's are settled where it is shown.
        if !held && self.held().is_none() {
            self.settle_requests();
        }
    }

    /// Shows or hides what is typed into one field.
    pub fn reveal_secret(&mut self, item: &str, index: usize) {
        self.change_secret(item, |form| {
            if let (Some(shown), Some(field)) =
                (form.shown.get_mut(index), form.fields.get_mut(index))
            {
                *shown = !*shown;
                field.set_revealed(*shown);
            }
        });
    }

    pub fn save_secret(&mut self, item: &str) {
        let (Some(asked), Some(form)) = (self.asked(item), self.secrets.form(item)) else {
            return;
        };
        if form.busy || !form.complete(asked) {
            return;
        }
        // What is typed stays in its fields, and nowhere else, until it can go.
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        let Some(payload) = asked.save(item, form.typed()) else {
            return;
        };
        self.answer_secret(item, payload);
    }

    pub fn decline_secret(&mut self, item: &str) {
        let Some(asked) = self.asked(item) else {
            return;
        };
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        if self.secrets.form(item).is_some_and(|form| !form.busy) {
            let payload = asked.decline(item);
            self.answer_secret(item, payload);
        }
    }

    fn answer_secret(&mut self, item: &str, payload: serde_json::Value) {
        self.change_secret(item, |form| {
            form.busy = true;
            form.error = None;
        });
        let item = item.to_owned();
        // Never sent twice: a lost answer is told as such, not as a refusal.
        self.call(
            Call::change(secret::METHOD, payload).private(),
            move |main, answer| {
                main.secret_answered(&item, answer);
            },
        );
    }

    fn secret_answered(&mut self, item: &str, answer: Result<serde_json::Value, Refusal>) {
        self.change_secret(item, |form| {
            form.busy = false;
            match answer {
                // The card goes when the server says so.
                Ok(_) => {
                    form.empty();
                    form.answered = true;
                }
                Err(refusal) => form.error = Some(told(refusal)),
            }
        });
    }
}
