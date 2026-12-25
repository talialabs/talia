//! Signing in to an MCP server that the agent asks for: which servers were signed in to here, what
//! the server says of them, and the dialog that is open.
//!
//! The address the browser ends on holds a code. It lives only in the dialog's field, which keeps
//! no history of it, and goes when the dialog does.

use std::collections::HashMap;

use rune::TextEdit;
use talia_native_client::mcp_sign_in::{self, Asked, Gateway};
use talia_native_client::thread::{Item, Kind};
use talia_native_client::time::Millis;
use talia_native_client::{Refusal, commits, tools, usage};

use crate::app::Main;
use crate::app::notices::Notice;

/// What keeps a notice from coming again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    /// The agent's own server is no longer loaded here.
    TurnOff,
    /// A server talia gives the agents stays; only its notice does not.
    DontAsk,
}

/// What the card or the line of one notice shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub signed_in: bool,
    /// This session may sign in.
    pub allowed: bool,
    pub summary: Option<String>,
    /// The agents here no longer load it.
    pub off: bool,
    /// What a line offers beside "Sign in".
    pub quiet: Option<Quiet>,
}

pub struct Dialog {
    item: String,
    asked: Asked,
    /// The page to approve on, once the server has named it.
    pub link: Option<String>,
    pub callback: TextEdit,
    /// Waiting for the server.
    pub busy: bool,
    pub error: Option<String>,
    pub copied: bool,
}

impl Dialog {
    #[must_use]
    pub fn server(&self) -> &str {
        self.asked.name()
    }

    /// Whether "Finish sign-in" has something to send.
    #[must_use]
    pub fn complete(&self) -> bool {
        !self.busy && self.link.is_some() && self.asked.complete(&self.callback.text).is_some()
    }
}

#[derive(Default)]
pub struct McpSignIns {
    dialog: Option<Dialog>,
    /// Counts dialogs and their tries, so that an answer for one that is gone changes nothing.
    attempt: u64,
    /// When the server of a thread was signed in to from here.
    signed: HashMap<(String, String), Millis>,
    gateway: Gateway,
    /// Unknown until the session is read. The server refuses what it does not allow.
    refused: bool,
    /// The session may change the settings.
    writes: bool,
    /// The thread and its latest notice that the server was last asked about.
    read_for: Option<(String, Millis)>,
}

impl McpSignIns {
    #[must_use]
    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    /// Wipes what is typed and drops the dialog.
    pub(super) fn close(&mut self) {
        self.dialog = None;
        self.attempt += 1;
    }

    /// Another thread is shown.
    pub(super) fn leave(&mut self) {
        self.close();
        self.read_for = None;
    }
}

const UNANSWERED: &str = "The server did not answer. Try again.";
const NOT_A_PAGE: &str = "This sign-in link is not a web address, so it was not opened.";

/// Only the server's own words about the sign-in: anything else could repeat what was sent.
fn told(refusal: Refusal) -> String {
    let own = matches!(
        refusal.tag.as_str(),
        "ProviderMcpSignInError" | "EnvironmentAuthorizationError"
    );
    match own && !refusal.text.trim().is_empty() {
        true => commits::refusal_words(&refusal),
        false => UNANSWERED.to_owned(),
    }
}

fn asked(item: &Item) -> Option<&Asked> {
    match &item.kind {
        Kind::McpSignIn(asked)
        | Kind::Notice {
            asks: Some(asked), ..
        } => Some(asked),
        _ => None,
    }
}

impl Main {
    /// What the sign-in of an item shows, for a card and for a line.
    pub(super) fn mcp_of(&self, item: &Item) -> Option<Card> {
        asked(item).map(|asked| self.mcp_card(asked))
    }

    #[must_use]
    pub fn mcp_card(&self, asked: &Asked) -> Card {
        let key = (asked.thread.clone(), asked.server.clone());
        let here = self.mcp.signed.get(&key).is_some_and(|at| asked.at <= *at);
        let settings = self.server_config().settings();
        let server = &*asked.server;
        let quiet = if tools::can_turn_off(settings, server) {
            let managed = self.mcp_managed("disabledAgentMcpServers").is_some();
            (!managed).then_some(Quiet::TurnOff)
        } else {
            let managed = self.mcp_managed("dismissedMcpSignIns").is_some();
            (!managed && tools::can_dismiss_sign_in(settings, server)).then_some(Quiet::DontAsk)
        };
        Card {
            off: tools::agent_server_off(settings, server),
            quiet: quiet.filter(|_| self.mcp.writes),
            signed_in: here || self.mcp.gateway.signed_in(&asked.server),
            allowed: !self.mcp.refused,
            summary: self.mcp.gateway.summary(&asked.server).map(str::to_owned),
        }
    }

    /// Asks about the servers when a notice appears, and closes the dialog of one that went.
    pub(super) fn keep_mcp_sign_ins(&mut self) {
        // While the thread is not there, nothing says that a notice went.
        let Some(items) = self.card_items() else {
            return;
        };
        let items: Vec<_> = items.collect();
        let notices = items.iter().filter_map(|item| asked(item));
        let latest = notices.map(|asked| asked.at).max();
        let gone = (self.mcp.dialog.as_ref())
            .is_some_and(|open| !items.iter().any(|item| item.id == open.item));
        let read_for = latest.zip(self.thread_id().map(str::to_owned));
        if gone {
            self.mcp.close();
        }
        if let Some((at, thread)) = read_for
            && self.mcp.read_for.as_ref() != Some(&(thread.clone(), at))
        {
            self.mcp.read_for = Some((thread, at));
            self.read_mcp_servers();
            self.read_mcp_permission();
        }
    }

    fn read_mcp_servers(&mut self) {
        self.call(mcp_sign_in::servers(), |main, answer| {
            if let Ok(answer) = answer {
                main.mcp.gateway = Gateway::read(&answer);
                main.refold();
            }
        });
    }

    fn read_mcp_permission(&mut self) {
        self.with_session(|main, session| {
            if let Some(session) = session {
                main.mcp.refused = !usage::may_answer(&session);
                main.mcp.writes = usage::may_write_settings(&session);
                main.refold();
            }
        });
    }

    /// "Sign in" of a card.
    pub fn begin_mcp_sign_in(&mut self, item: &str) {
        let found = self.card_items().and_then(|mut items| {
            let item = items.find(|one| one.id == item)?;
            asked(item).cloned()
        });
        let Some(asked) = found else { return };
        // The dialog is drawn for the pane with the keyboard only.
        self.focus_pane(self.pane());
        self.start_mcp_sign_in(item.to_owned(), asked);
    }

    /// "Turn off" or "Don't ask again" of a notice.
    pub fn quiet_mcp_sign_in(&mut self, item: &str) {
        let found = self.card_items().and_then(|mut items| {
            let item = items.find(|one| one.id == item)?;
            asked(item).cloned()
        });
        let Some(asked) = found else { return };
        let (call, failed) = match self.mcp_card(&asked).quiet {
            Some(Quiet::TurnOff) => (
                tools::switch_agent(&asked.server, false),
                format!("Could not turn off {}", asked.name()),
            ),
            Some(Quiet::DontAsk) => {
                let settings = self.server_config().settings();
                (
                    tools::dismiss_sign_in(settings, &asked.server),
                    "Could not save the setting".to_owned(),
                )
            }
            None => return,
        };
        self.call(call, move |main, answer| match answer {
            Ok(settings) => {
                main.settings_saved(settings);
                main.each_pane(Self::refold);
            }
            Err(refusal) => {
                let why = commits::refusal_words(&refusal);
                main.notify(Notice::error(failed).text(why));
            }
        });
    }

    /// "Try again" of the dialog, after the server named no page.
    pub fn restart_mcp_sign_in(&mut self) {
        if let Some(open) = self.mcp.dialog.take() {
            self.start_mcp_sign_in(open.item, open.asked);
        }
    }

    fn start_mcp_sign_in(&mut self, item: String, asked: Asked) {
        self.mcp.attempt += 1;
        let attempt = self.mcp.attempt;
        let mut callback = TextEdit::new("").secure();
        callback.set_revealed(true);
        let call = asked.start();
        let key = (asked.thread.clone(), asked.server.clone());
        self.mcp.dialog = Some(Dialog {
            item,
            asked,
            link: None,
            callback,
            busy: true,
            error: None,
            copied: false,
        });
        self.call(call, move |main, answer| {
            let answer = match answer {
                Ok(answer) => answer,
                Err(refusal) => return main.mcp_sign_in_failed(attempt, told(refusal)),
            };
            if let Some(at) = mcp_sign_in::signed_in_at(&answer) {
                main.mcp_signed_in(key.clone(), at);
            }
            if main.mcp.attempt != attempt {
                return;
            }
            let Some(open) = main.mcp.dialog.as_mut() else {
                return;
            };
            match mcp_sign_in::authorization_url(&answer) {
                // Signed in already.
                None => main.mcp.close(),
                Some(link) if talia_native_client::sign_in::is_web_address(link) => {
                    open.link = Some(link.to_owned());
                    open.busy = false;
                }
                Some(_) => main.mcp_sign_in_failed(attempt, NOT_A_PAGE.to_owned()),
            }
        });
    }

    /// "Finish sign-in".
    pub fn finish_mcp_sign_in(&mut self) {
        let Some(open) = self.mcp.dialog.as_mut() else {
            return;
        };
        if open.busy || open.link.is_none() {
            return;
        }
        let Some(call) = open.asked.complete(&open.callback.text) else {
            return;
        };
        open.busy = true;
        open.error = None;
        let key = (open.asked.thread.clone(), open.asked.server.clone());
        let attempt = self.mcp.attempt;
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                let at = mcp_sign_in::signed_in_at(&answer).unwrap_or_default();
                main.mcp_signed_in(key, at);
                if main.mcp.attempt == attempt {
                    main.mcp.close();
                }
            }
            Err(refusal) => {
                main.mcp_sign_in_failed(attempt, told(refusal));
                // It may have gone through all the same.
                main.read_mcp_servers();
            }
        });
    }

    /// Also when its dialog is gone: the sign-in happened.
    fn mcp_signed_in(&mut self, key: (String, String), at: Millis) {
        let latest = self.mcp.signed.entry(key).or_default();
        *latest = (*latest).max(at);
        self.read_mcp_servers();
        self.refold();
    }

    fn mcp_sign_in_failed(&mut self, attempt: u64, error: String) {
        if self.mcp.attempt != attempt {
            return;
        }
        if let Some(open) = self.mcp.dialog.as_mut() {
            open.busy = false;
            open.error = Some(error);
        }
    }

    /// The system did not open the page.
    pub fn agent_sign_in_not_opened(&mut self) {
        if let Some(open) = self.mcp.dialog.as_mut() {
            open.error = Some(
                "Could not open the sign-in page. Copy the link and open it in your browser."
                    .to_owned(),
            );
        }
    }

    pub fn mcp_link_copied(&mut self) {
        if let Some(open) = self.mcp.dialog.as_mut() {
            open.copied = true;
        }
    }

    pub fn close_agent_sign_in(&mut self) {
        self.mcp.close();
    }

    /// The field of the dialog that is open.
    pub fn agent_callback_mut(&mut self) -> Option<&mut TextEdit> {
        self.mcp.dialog.as_mut().map(|open| &mut open.callback)
    }
}
