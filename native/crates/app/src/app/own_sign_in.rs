//! The app's own sign-in at the server of this computer has every scope, as upstream's desktop app
//! has at its own (`AuthAdministrativeClientScopes`). One that was made before the app asked for that,
//! or at a server that did not give it, is replaced by itself: another is made beside it, the client
//! goes over to it when nothing is being asked, and then the session before is ended, as upstream
//! ends it (`replaceActiveForSubjectAndMethod`). One that was made and not gone over to is ended too:
//! nobody else has its token. One that is bound to this device's key, as pairing by a link gives it,
//! is left to run out: with it the server would end all that this device has there. What is reached
//! by a link, over SSH or over Talia Connect has the scopes it was given.

use talia_native_client::access::{Ask, Extent, Reply, extent};
use talia_native_client::connection::State as Connection;
use talia_native_client::first_run::Marker;
use talia_native_client::{Action, Refusal, Session};

use super::unwritten::{Change, Taken};
use super::{App, Main};

#[derive(Default)]
pub(super) struct State {
    /// It was asked on this connection which session this is.
    asked: bool,
    asking: Option<u64>,
    heard: Option<Own>,
    /// The requests that end sessions, and which ones those are.
    ending: Vec<(u64, String)>,
    ended: Vec<String>,
    /// This session is to have another beside it with every scope, once nothing is being ended.
    widen: Option<String>,
}

struct Own {
    session_id: String,
    scopes: Vec<String>,
    by_key: bool,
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
            if let Ok(Reply::Own {
                session_id,
                scopes,
                by_key,
            }) = answer
            {
                state.heard = Some(Own {
                    session_id: session_id.clone(),
                    scopes: scopes.clone(),
                    by_key: *by_key,
                });
                self.session_may_now(scopes);
            }
            return true;
        }
        let Some(at) = { state.ending.iter() }.position(|(ending, _)| *ending == number) else {
            return false;
        };
        let (_, session) = state.ending.remove(at);
        // One that was over already is ended too. A refusal: the next connection tries again.
        if answer.is_ok() {
            state.ended.push(session);
        }
        true
    }

    fn end_session(&mut self, session_id: String) {
        let ending = { self.own_sign_in.ending.iter() }.any(|(_, one)| *one == session_id);
        if ending {
            return;
        }
        let number = self.next_access();
        self.own_sign_in.ending.push((number, session_id.clone()));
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
        let ended = std::mem::take(&mut main.own_sign_in.ended);
        let own = main.own_sign_in.heard.take();
        for session in &ended {
            self.here.session_ended(session);
        }
        if let Some(Own {
            session_id,
            scopes,
            by_key,
        }) = own
        {
            let extent = extent(&scopes);
            let marker = Marker::read(&self.store);
            self.here.goes_by(&marker, &session_id, extent, by_key);
            let left = marker.left_over(&session_id);
            let Some(main) = self.screen_of_mut(&id) else {
                return;
            };
            for session in left {
                main.end_session(session);
            }
            // Not one that somebody made for less: that would take back what they decided.
            main.own_sign_in.widen = (extent == Extent::Standard).then_some(session_id);
        }
        let Some(main) = self.screen_of_mut(&id) else {
            return;
        };
        if main.own_sign_in.ending.is_empty()
            && let Some(session) = main.own_sign_in.widen.take()
        {
            self.here.ask_every_scope(&session);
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
        let taken = Taken::default();
        let change = Change::Renew {
            environment_id: id.clone(),
            origin: session.origin.clone(),
            taken: taken.clone(),
        };
        self.keep_change(
            change,
            None,
            move |store| {
                let renewed = store.renew(&kept);
                taken.note(matches!(renewed, Ok(true)));
                renewed
            },
            move |app, renewed, _| {
                // The one before is ended: it is not to be saved over this one.
                let is_kept = matches!(renewed, Ok(true));
                app.newer_one_came(&id, &session.origin, is_kept);
                // One that was not kept is not gone over to: the next start would be shut out.
                if !is_kept {
                    app.end_what_was_made(&id);
                // A server that was paired by hand meanwhile stays so until the next start.
                } else if app.machines.times_paired(&id) == made {
                    app.renew_own_way(session);
                }
            },
        );
        true
    }

    /// Nobody will have its token. Without a connection the next start ends it.
    fn end_what_was_made(&mut self, id: &str) {
        let made = Marker::read(&self.store).made_here();
        if let Some(main) = self.screen_of_mut(id) {
            for session in made {
                main.end_session(session);
            }
        }
    }
}
