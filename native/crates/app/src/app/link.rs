//! The cards of the open thread that ask for a link to a machine, and the one dialog that links.
//!
//! The pairing code stands in the dialog's masked field, which keeps no history of it and copies
//! nothing out, and goes from there into one request. It is wiped with the dialog: when that is
//! closed, when its card goes, and when another thread or server is shown.

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::handoff_link::Machine;
use talia_native_client::link_request::{self as link, Asked, Target};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, Refusal, commits};

use crate::app::link_several::Failure;
use crate::app::{App, Main, Pane};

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
    /// What is picked in the list of machines.
    pub pick: Option<Target>,
    /// The first pick was made, or something was touched before it could be: from then on only the
    /// person picks.
    settled: bool,
    /// The list of links that was asked for with this dialog: one from before says nothing.
    pub(super) lists: u64,
    /// That list is open.
    pub listing: bool,
    /// The machine the person has a code for, though this app is not connected to it.
    pub by_hand: Option<String>,
    /// The machine this app could not make a code on.
    pub no_code: Option<String>,
    /// What is typed, when the agent gave no address.
    typed: TextEdit,
    pub code: TextEdit,
    /// The machine or the address the code was typed for: it goes nowhere else.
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

    /// The agent named neither a machine nor an address.
    #[must_use]
    pub fn picks(&self) -> bool {
        self.asked.url.is_none() && self.asked.machine.is_none()
    }

    /// The first pick still waits for machines to pick from.
    pub(super) fn awaits_pick(&self) -> bool {
        self.picks() && !self.settled
    }

    fn settle(&mut self, pick: Option<Target>) {
        if self.awaits_pick() {
            self.pick = pick;
        }
        self.settled = true;
    }

    /// The code was typed for something else than `key`, see `app/link_ask.rs`.
    #[must_use]
    pub fn stale(&self, key: &str) -> bool {
        !self.code.text.is_empty() && self.code_for != key
    }

    fn drop_stale_code(&mut self, key: &str) {
        if self.stale(key) {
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

    /// Whether a card can be answered.
    pub(crate) fn any(&self) -> bool {
        !self.cards.is_empty()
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

    /// Whether "Add environment" holds something typed. A link that is being made has been sent.
    pub(super) fn typed(&self) -> bool {
        self.dialog.as_ref().is_some_and(|open| {
            !open.busy && !(open.typed.text.is_empty() && open.code.text.is_empty())
        })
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
pub(super) fn told(refusal: Refusal) -> String {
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
        self.with_session(|main, session| {
            if let Some(session) = session {
                main.link_cards.refused = !link::may_answer(&session);
                let cards: Vec<String> = main.link_cards.cards.keys().cloned().collect();
                for item in cards {
                    main.change_link(&item, |_| {});
                }
            }
        });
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
        // It asks the server which machines are linked already.
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        // The dialog is drawn for the pane with the keyboard only.
        self.focus_pane(self.pane());
        self.link_cards.close();
        self.link_cards.dialog = Some(Dialog {
            item: item.to_owned(),
            access: asked.default_access().to_owned(),
            asked,
            pick: None,
            settled: false,
            lists: 0,
            listing: false,
            by_hand: None,
            no_code: None,
            typed: TextEdit::new(""),
            code: TextEdit::new("").secure(),
            code_for: String::new(),
            choosing: false,
            busy: false,
            error: None,
        });
        // Which machines are linked already.
        let lists = self.ask_links_for_dialog();
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.lists = lists;
        }
    }

    /// The first pick, or that there is none.
    pub(super) fn settle_peer_pick(&mut self, pick: Option<Target>) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.settle(pick);
        }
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

    fn open_peer_dialog(&mut self) -> Option<&mut Dialog> {
        { self.link_cards.dialog.as_mut() }.filter(|open| !open.busy)
    }

    pub fn list_peer_machines(&mut self, listing: bool) {
        if let Some(open) = self.open_peer_dialog() {
            open.listing = listing;
        }
    }

    /// Another machine, or an address. What was typed and the access were for the one before.
    pub fn pick_peer_machine(&mut self, pick: Target) {
        let Some(open) = self.open_peer_dialog() else {
            return;
        };
        open.listing = false;
        if open.pick.as_ref() != Some(&pick) {
            open.settled = true;
            open.pick = Some(pick);
            open.access = open.asked.default_access().to_owned();
            open.typed = TextEdit::new("");
            open.code = TextEdit::new("").secure();
            (open.by_hand, open.no_code, open.error) = (None, None, None);
        }
    }

    /// "Use a pairing code instead".
    pub fn paste_peer_code(&mut self, machine: &str) {
        if let Some(open) = self.open_peer_dialog() {
            open.by_hand = Some(machine.to_owned());
        }
    }

    /// The machine that no code could be made on, and the one a code is typed for: what of them no
    /// longer counts goes (`App::tend_link_choices`).
    pub(super) fn drop_peer_choices(&mut self, no_code: bool, by_hand: bool) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            if no_code {
                (open.no_code, open.error) = (None, None);
            }
            if by_hand {
                open.by_hand = None;
            }
        }
    }

    pub fn toggle_link_access(&mut self) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            // It says what agents may do there: another machine does not come under it.
            open.settle(Some(Target::Address));
            open.choosing = !open.choosing;
        }
    }

    pub fn choose_link_access(&mut self, access: Option<&str>) {
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.choosing = false;
            if let Some(access) = access {
                open.settle(Some(Target::Address));
                access.clone_into(&mut open.access);
            }
        }
    }

    /// "Link" with a code that was typed, for a machine this app reaches or else for the address.
    pub(super) fn send_peer_link(&mut self, machine: Option<&Machine>) {
        let Some(open) = self.open_peer_dialog() else {
            return;
        };
        let (thread, item) = (&open.asked.thread, &open.item);
        let (access, code) = (&open.access, &open.code.text);
        let call = match machine {
            Some(machine) => link::link_machine(thread, item, machine, access, code),
            None => {
                // One whose address is typed is named, and nothing else may answer there.
                let picked = match &open.pick {
                    Some(Target::Machine(id)) => Some(id.as_str()),
                    _ => None,
                };
                let named = open.asked.machine.as_deref().or(picked);
                link::link(thread, item, named, open.address(), access, code)
            }
        };
        if let Some(call) = call {
            self.answer_peer_link(call);
        }
    }

    /// "Use this link".
    pub(super) fn use_peer_link(&mut self, machine: &str) {
        let Some(open) = self.open_peer_dialog() else {
            return;
        };
        let call = link::use_existing(&open.asked.thread, &open.item, machine);
        self.answer_peer_link(call);
    }

    fn answer_peer_link(&mut self, call: Call) {
        let Some(open) = self.open_peer_dialog() else {
            return;
        };
        (open.busy, open.listing, open.choosing) = (true, false, false);
        open.error = None;
        let attempt = self.link_cards.attempt;
        self.call(call, move |main, answer| {
            main.peer_link_answered(attempt, answer.map(|_| ()).map_err(told));
        });
    }

    /// What came of the answer to the card.
    pub(super) fn peer_link_answered(&mut self, dialog: u64, came: Result<(), String>) {
        if self.link_cards.attempt != dialog {
            return;
        }
        match came {
            // The card says how it went once the server does.
            Ok(()) => self.link_cards.close(),
            Err(why) => {
                if let Some(open) = self.link_cards.dialog.as_mut() {
                    open.busy = false;
                    open.error = Some(why);
                }
            }
        }
    }

    /// The app makes the code itself: until it is here nothing in the dialog changes. The number of
    /// the dialog, the thread and the card it answers, and the access that was picked.
    pub(super) fn wait_for_peer_code(&mut self) -> Option<(u64, (String, String), String)> {
        let open = self.open_peer_dialog()?;
        (open.busy, open.listing, open.choosing) = (true, false, false);
        open.error = None;
        let asked = (open.asked.thread.clone(), open.item.clone());
        let access = open.access.clone();
        Some((self.link_cards.attempt, asked, access))
    }

    /// The thread and the card that the dialog answers, while it waits for a code.
    pub(super) fn waiting_link(&self, dialog: u64) -> Option<(String, String)> {
        let open = { self.link_cards.dialog.as_ref() }.filter(|open| open.busy)?;
        let same = self.link_cards.attempt == dialog;
        same.then(|| (open.asked.thread.clone(), open.item.clone()))
    }

    /// The machine gave no code: the dialog asks for one.
    pub(super) fn no_peer_code(&mut self, dialog: u64, machine: &str, why: Failure) {
        if self.link_cards.attempt != dialog {
            return;
        }
        if let Some(open) = self.link_cards.dialog.as_mut() {
            open.busy = false;
            open.no_code = Some(machine.to_owned());
            open.error = Some(match why.why {
                Some(more) => format!("{}. {more}.", why.what),
                None => format!("{}. Paste a code from there instead.", why.what),
            });
        }
    }

    /// "Decline".
    pub fn decline_link(&mut self, item: &str) {
        let Some(card) = self.link_cards.cards.get(item) else {
            return;
        };
        let (false, true, Some(asked)) = (card.busy, self.link_cards.allowed(), &card.asked) else {
            return;
        };
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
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

impl App {
    /// The field for the code. One that was typed for something else is wiped first.
    pub(crate) fn peer_code_mut(&mut self) -> &mut TextEdit {
        let key = self.link_asked(self.shown_server()).map(|shown| shown.key);
        self.field(move |main| {
            let open = main.link_cards.dialog.as_mut()?;
            let key = key?;
            open.settle(Some(Target::Address));
            open.drop_stale_code(&key);
            open.code_for = key;
            Some(&mut open.code)
        })
    }

    pub(crate) fn peer_address_mut(&mut self) -> &mut TextEdit {
        let key = self.link_asked(self.shown_server()).map(|shown| shown.key);
        self.field(move |main| {
            let open = main.link_cards.dialog.as_mut()?;
            open.settle(Some(Target::Address));
            open.drop_stale_code(&key?);
            Some(&mut open.typed)
        })
    }
}
