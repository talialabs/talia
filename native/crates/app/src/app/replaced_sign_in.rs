//! The end of a sign-in that a press on the switch "Talia Connect" has replaced (`connect/right.rs`
//! in the client library). Both are good until the client goes by the new one; the store keeps which
//! session is to be ended (`replaced-sign-ins.json`), and that is tried on each connection until the
//! server has done it. Never the one that the client goes by: the server is asked for that first.

use talia_native_client::access::{Ask, Reply};
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, Refusal, Session};

use super::{App, Main};

#[derive(Default)]
pub(super) struct State {
    /// It was looked on this connection whether there is one.
    looked: bool,
    /// They are to be ended, once it is known which one the client goes by.
    waiting: Vec<String>,
    asking: Option<u64>,
    /// The requests that end sessions, and which ones those are.
    ending: Vec<(u64, String)>,
    ended: Vec<String>,
}

impl Main {
    /// Another connection, or another sign-in on it.
    pub(super) fn replaced_sign_in_lost(&mut self) {
        self.replaced_sign_in.looked = false;
    }

    /// Asks which session this is, before any is ended.
    fn end_replaced(&mut self, sessions: Vec<String>) {
        if sessions.is_empty() {
            return;
        }
        let number = self.next_access();
        self.replaced_sign_in.waiting = sessions;
        self.replaced_sign_in.asking = Some(number);
        self.act(Action::Access {
            number,
            ask: Ask::Own,
        });
    }

    /// True when the answer was to something asked here. Without a good one it is tried again on the
    /// next connection.
    pub(super) fn replaced_sign_in_answered(
        &mut self,
        number: u64,
        answer: &Result<Reply, Refusal>,
    ) -> bool {
        let state = &mut self.replaced_sign_in;
        if state.asking.take_if(|asking| *asking == number).is_some() {
            let waiting = std::mem::take(&mut state.waiting);
            if let Ok(Reply::Own { session_id, scopes }) = answer {
                self.session_may_now(scopes);
                for session in waiting {
                    if session != *session_id {
                        self.end_replaced_session(session);
                    }
                }
            }
            return true;
        }
        let Some(at) = { state.ending.iter() }.position(|(ending, _)| *ending == number) else {
            return false;
        };
        let (_, session) = state.ending.remove(at);
        // One that was over already is ended too.
        if answer.is_ok() {
            state.ended.push(session);
        }
        true
    }

    fn end_replaced_session(&mut self, session_id: String) {
        let number = self.next_access();
        let state = &mut self.replaced_sign_in;
        state.ending.push((number, session_id.clone()));
        let ask = Ask::RevokeClient { session_id };
        self.act(Action::Access { number, ask });
    }
}

impl App {
    /// After the servers were heard.
    pub(super) fn tend_replaced_sign_ins(&mut self) {
        for id in self.all_servers() {
            let Some(main) = self.server_mut(&id) else {
                continue;
            };
            let ended = std::mem::take(&mut main.replaced_sign_in.ended);
            let there = matches!(main.view.connection, Connection::Connected { .. });
            // A press under way goes by the one before until it is through.
            let looks = there && !main.switches_connect() && !main.replaced_sign_in.looked;
            main.replaced_sign_in.looked |= looks;
            for session in ended {
                let server = id.clone();
                // One that stays written down is ended once more, which changes nothing.
                self.keep(
                    None,
                    move |store| store.replaced_is_ended(&server, &session),
                    |_, _, _| (),
                );
            }
            if looks {
                let (server, id) = (id.clone(), id);
                self.keep(
                    None,
                    move |store| store.replaced_sign_ins(&server),
                    move |app, sessions, _| {
                        if let Some(main) = app.server_mut(&id) {
                            main.end_replaced(sessions);
                        }
                    },
                );
            }
        }
    }

    /// A press has saved another sign-in for this way: the client goes over to it, unless the way
    /// was given yet another one meanwhile.
    pub(super) fn goes_by_what_is_saved(&mut self, way: Session) {
        let saved = way.clone();
        self.keep(
            None,
            move |store| store.has(&saved),
            move |app, has, _| {
                if has {
                    app.renew_own_way(way);
                }
            },
        );
    }
}
