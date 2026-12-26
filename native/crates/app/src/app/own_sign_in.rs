//! The app's own sign-in at the server of this computer has every scope, as upstream's desktop app
//! has at its own (`AuthAdministrativeClientScopes`). One that was made before the app asked for that,
//! or at a server that did not give it, is replaced by itself: another is made beside it, the client
//! goes over to it when nothing would be cut off, and then the session before is ended, as upstream
//! ends it (`replaceActiveForSubjectAndMethod`). What is reached by a link, over SSH or over Talia
//! Connect has the scopes it was given.

use talia_native_client::access::{Ask, Reply, is_standard};
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::Marker;
use talia_native_client::{Action, Refusal, Session};

use super::{App, Main};

#[derive(Default)]
pub(super) struct State {
    /// It was asked on this connection which session this is.
    asked: bool,
    asking: Option<u64>,
    heard: Option<Own>,
    /// The request that ends the session before, and which one that is.
    ending: Option<(u64, String)>,
    ended: Option<String>,
}

struct Own {
    session_id: String,
    scopes: Vec<String>,
}

impl Main {
    fn ask_own_session(&mut self) {
        let there = matches!(self.view.connection, Connection::Connected { .. });
        if !there || std::mem::replace(&mut self.own_sign_in.asked, true) {
            return;
        }
        let number = self.next_access();
        self.own_sign_in.asking = Some(number);
        self.act(Action::Access {
            number,
            ask: Ask::Own,
        });
    }

    /// The next connection may be to another version of the server.
    pub(super) fn own_sign_in_lost(&mut self) {
        self.own_sign_in.asked = false;
    }

    /// The client goes by another sign-in now: what the one before was allowed no longer counts.
    pub(super) fn paired_anew(&mut self) {
        self.own_sign_in.asked = false;
        self.connect_switch_signed_in_anew();
    }

    /// True when the answer was to something asked here.
    pub(super) fn own_sign_in_answered(
        &mut self,
        number: u64,
        answer: &Result<Reply, Refusal>,
    ) -> bool {
        let state = &mut self.own_sign_in;
        if state.asking.take_if(|asking| *asking == number).is_some() {
            // Without an answer it is asked again on the next connection.
            if let Ok(Reply::Own { session_id, scopes }) = answer {
                state.heard = Some(Own {
                    session_id: session_id.clone(),
                    scopes: scopes.clone(),
                });
                self.session_may_now(scopes);
            }
            return true;
        }
        let Some((_, session)) = state.ending.take_if(|(ending, _)| *ending == number) else {
            return false;
        };
        // One that was over already is ended too. A refusal: the next start tries again.
        if answer.is_ok() {
            state.ended = Some(session);
        }
        true
    }

    fn end_session_before(&mut self, session_id: String) {
        let number = self.next_access();
        self.own_sign_in.ending = Some((number, session_id.clone()));
        let ask = Ask::RevokeClient { session_id };
        self.act(Action::Access { number, ask });
    }
}

impl App {
    /// After the servers were heard: looks whether the sign-in at this computer's server is one that
    /// has every scope, and that none is left of before.
    pub(super) fn tend_own_sign_in(&mut self) {
        if !self.here.looked_after() {
            return;
        }
        let Some(id) = { self.here.environment_id() }.map(str::to_owned) else {
            return;
        };
        if !self.is_this_computer(&id) {
            return;
        }
        let Some(main) = self.screen_of_mut(&id) else {
            return;
        };
        main.ask_own_session();
        let ended = main.own_sign_in.ended.take();
        let own = main.own_sign_in.heard.take();
        if let Some(session) = ended {
            self.here.session_ended(&session);
        }
        let Some(own) = own else {
            return;
        };
        let before = Marker::read(&self.store).replaces;
        if let Some(before) = before.filter(|before| *before != own.session_id) {
            if let Some(main) = self.screen_of_mut(&id) {
                main.end_session_before(before);
            }
        } else if is_standard(&own.scopes) {
            // Not one that somebody made for less: that would take back what they decided.
            self.here.ask_every_scope(&own.session_id);
        }
    }

    /// A sign-in was made for a server whose screen goes by another one, which is still good: it is
    /// kept, and the client goes over to it. False when this is no such case.
    pub(super) fn goes_over_to(&mut self, session: &Session) -> bool {
        let id = session.environment_id.clone();
        let Some(main) = self.screen_of(&id) else {
            return false;
        };
        if matches!(main.view.connection, Connection::Blocked { .. })
            || !main.told.has_own(&session.origin)
        {
            return false;
        }
        let made = self.machines.times_paired(&id);
        let (kept, session) = (session.clone(), session.clone());
        self.keep(
            None,
            move |store| store.renew(&kept),
            move |app, renewed, _| {
                // One that was not kept is not gone over to: the next start would be shut out. A
                // server that was removed or paired by hand meanwhile stays so.
                if matches!(renewed, Ok(true)) && app.machines.times_paired(&id) == made {
                    app.renew_own_way(session);
                }
            },
        );
        true
    }
}
