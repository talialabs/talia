//! The cards of the open thread that ask for a link to a machine, and the one dialog that links.
//!
//! The pairing code stands in the dialog's masked field, which keeps no history of it and copies
//! nothing out, and goes from there into one request. It is wiped with the dialog: when that is
//! closed, when its card goes, and when another thread or server is shown.

use std::collections::HashMap;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::link_request::{self as link, Asked};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, Refusal, commits, usage};

use crate::app::{Main, Pane};

const UNANSWERED: &str = "Could not answer the request. Try again.";

/// The card of one request that can be answered.
#[derive(Default)]
pub struct Card {
    asked: Option<Asked>,
    /// "Decline" is on its way.
    pub busy: bool,
    pub error: Option<String>,
    revision: u64,
}

pub struct Dialog {
    item: String,
    pub asked: Asked,
    /// What is typed, when the agent gave no address.
    typed: TextEdit,
    pub code: TextEdit,
    /// Where the address led when the code was typed: it goes nowhere else.
    code_for: String,
    pub access: String,
    /// The access list is open.
    pub choosing: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl Dialog {
    /// The address the code goes to: the agent's, else what is typed.
    #[must_use]
    pub fn address(&self) -> &str {
        match &self.asked.url {
            Some(url) => url,
            None => &self.typed.text,
        }
    }

    #[must_use]
    pub fn typed(&self) -> &TextEdit {
        &self.typed
    }

    /// Whether "Link" has something to send.
    #[must_use]
    pub fn complete(&self) -> bool {
        let typed = !self.address().trim().is_empty() && !self.code.text.trim().is_empty();
        !self.busy && typed && !self.stale()
    }

    /// The address was changed to another place after the code was typed.
    #[must_use]
    pub fn stale(&self) -> bool {
        !self.code.text.is_empty() && self.code_for != link::destination(self.address())
    }

    fn drop_stale_code(&mut self) {
        if self.stale() {
            self.code = TextEdit::new("").secure();
        }
    }
}

#[derive(Default)]
pub struct Links {
    cards: HashMap<String, Card>,
    dialog: Option<Dialog>,
    changes: u64,
    /// Counts dialogs, so that an answer for one that is gone changes nothing.
    attempt: u64,
    /// Unknown until the session is read. The server refuses what it does not allow.
    refused: bool,
}

impl Links {
    #[must_use]
    pub fn card(&self, item: &str) -> Option<&Card> {
        self.cards.get(item)
    }

    #[must_use]
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    /// This session may answer.
    #[must_use]
    pub fn allowed(&self) -> bool {
        !self.refused
    }

    /// Changes whenever something of the card does.
    pub(super) fn revision(&self, item: &str) -> Option<u64> {
        self.cards.get(item).map(|card| card.revision)
    }

    /// Wipes what is typed and drops the dialog.
    pub(super) fn close(&mut self) {
        self.dialog = None;
        self.attempt += 1;
    }

    /// The keyboard leaves the pane. A link that is being made keeps its dialog, so that what the
    /// server says of it is seen.
    pub(super) fn leave(&mut self) {
        if !self.dialog.as_ref().is_some_and(|open| open.busy) {
            self.close();
        }
    }

    pub(super) fn clear(&mut self) {
        self.close();
        self.cards.clear();
    }
}

/// Only the app's own sentence for the server's reason, or the server's words about the session:
/// anything else could repeat what was sent.
fn told(refusal: Refusal) -> String {
    let said = match refusal.tag.as_str() {
        "PeerLinkRequestError" => link::failure(&refusal.text).map(str::to_owned),
        "EnvironmentAuthorizationError" if !refusal.text.trim().is_empty() => {
            Some(commits::refusal_words(&refusal))
        }
        _ => None,
    };
    said.unwrap_or_else(|| UNANSWERED.to_owned())
}

impl Main {
    /// Keeps the card of every request that can be answered, and closes the dialog of one that
    /// went.
    pub(super) fn keep_links(&mut self) {
        // While the thread is not there, nothing says that a card went.
        let Some(items) = self.card_items() else {
            return;
        };
        let open: Vec<(String, Asked)> = items
            .filter_map(|item| match &item.kind {
                Kind::Link(asked) if asked.state == link::State::Pending => {
                    Some((item.id.clone(), (**asked).clone()))
                }
                _ => None,
            })
            .collect();
        let has = |item: &str| open.iter().any(|(one, _)| one == item);
        (self.link_cards.cards).retain(|item, _| has(item));
        if (self.link_cards.dialog.as_ref()).is_some_and(|dialog| !has(&dialog.item)) {
            self.link_cards.close();
        }
        let mut new = false;
        for (item, asked) in open {
            self.link_cards.cards.entry(item).or_insert_with(|| {
                new = true;
                Card {
                    asked: Some(asked),
                    ..Card::default()
                }
            });
        }
        if new {
            self.read_link_permission();
        }
    }

    fn read_link_permission(&mut self) {
        let session = Source::Own(usage::SESSION.to_owned());
        self.get_file(
            session,
            |_| None,
            |main, file| {
                let session: Option<Value> = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                if let Some(session) = session {
                    main.link_cards.refused = !link::may_answer(&session);
                    let cards: Vec<String> = main.link_cards.cards.keys().cloned().collect();
                    for item in cards {
                        main.change_link(&item, |_| {});
                    }
                }
            },
        );
    }

    /// Changes a card and has its row drawn again.
    fn change_link(&mut self, item: &str, change: impl FnOnce(&mut Card)) {
        // Borrowed field by field, which through [`Main`] cannot be done.
        let pane: &mut Pane = self;
        let Some(card) = pane.link_cards.cards.get_mut(item) else {
            return;
        };
        change(card);
        pane.link_cards.changes += 1;
        card.revision = pane.link_cards.changes;
        pane.revision += 1;
        let drawn = { pane.rows.iter_mut() }.find(|entry| entry.row.key() == item);
        if let Some(entry) = drawn {
            entry.aside.link = Some(pane.link_cards.changes);
            entry.version = pane.revision;
        }
    }

    /// "Review link…" of a card.
    pub fn open_peer_link(&mut self, item: &str) {
        let Some(card) = self.link_cards.cards.get(item) else {
            return;
        };
        let (false, Some(asked)) = (card.busy, card.asked.clone()) else {
            return;
        };
        // The dialog is drawn for the pane with the keyboard only.
        self.focus_pane(self.pane());
        self.link_cards.close();
        self.link_cards.dialog = Some(Dialog {
            item: item.to_owned(),
            access: asked.default_access().to_owned(),
            asked,
            typed: TextEdit::new(""),
            code: TextEdit::new("").secure(),
            code_for: String::new(),
            choosing: false,
            busy: false,
            error: None,
        });
    }

    /// Not while the link is being made: it would be made all the same.
    pub fn close_peer_link(&mut self) {
        if !self
            .link_cards
            .dialog
            .as_ref()
            .is_some_and(|open| open.busy)
        {
            self.link_cards.close();
        }
    }

    pub fn link_code_mut(&mut self) -> Option<&mut TextEdit> {
        let open = self.link_cards.dialog.as_mut()?;
        open.drop_stale_code();
        open.code_for = link::destination(open.address());
        Some(&mut open.code)
    }

    pub fn link_address_mut(&mut self) -> Option<&mut TextEdit> {
        let open = self.link_cards.dialog.as_mut()?;
        open.drop_stale_code();
        Some(&mut open.typed)
    }

    pub fn toggle_link_access(&mut self) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.choosing = !open.choosing;
        }
    }

    pub fn choose_link_access(&mut self, access: Option<&str>) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.choosing = false;
            if let Some(access) = access {
                access.clone_into(&mut open.access);
            }
        }
    }

    /// "Link" of the dialog.
    pub fn link_machine(&mut self) {
        let allowed = self.link_cards.allowed();
        let Some(open) = self.link_cards.dialog.as_mut() else {
            return;
        };
        if open.busy || !allowed {
            return;
        }
        let Some(call) = link::link(
            &open.asked.thread,
            &open.item,
            open.asked.machine.as_deref(),
            open.address(),
            &open.access,
            &open.code.text,
        ) else {
            return;
        };
        open.busy = true;
        open.error = None;
        let attempt = self.link_cards.attempt;
        self.call(call, move |main, answer| {
            if main.link_cards.attempt != attempt {
                return;
            }
            match answer {
                // The card says how it went once the server does.
                Ok(_) => main.link_cards.close(),
                Err(refusal) => {
                    if let Some(open) = main.link_cards.dialog.as_mut() {
                        open.busy = false;
                        open.error = Some(told(refusal));
                    }
                }
            }
        });
    }

    /// "Decline".
    pub fn decline_link(&mut self, item: &str) {
        let Some(card) = self.link_cards.cards.get(item) else {
            return;
        };
        let (false, true, Some(asked)) = (card.busy, self.link_cards.allowed(), &card.asked) else {
            return;
        };
        let call: Call = link::decline(&asked.thread, item);
        self.change_link(item, |card| {
            card.busy = true;
            card.error = None;
        });
        let item = item.to_owned();
        self.call(call, move |main, answer| {
            main.change_link(&item, |card| {
                card.busy = false;
                card.error = answer.err().map(told);
            });
        });
    }
}
