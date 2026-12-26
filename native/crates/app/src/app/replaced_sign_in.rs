//! The end of a sign-in that a press has replaced (`connect/anew.rs` in the client library): that on
//! the switch "Talia Connect", or another one, as nothing here asks which. Both are good until the client goes by the new one; the store keeps which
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

    /// Another sign-in was saved for this way (`connect/anew.rs`): the client goes over to it, unless the way
    /// was given yet another one meanwhile.
    pub(super) fn goes_over_to_saved(&mut self, way: Session) {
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

#[cfg(test)]
mod tests {
    use super::super::Server;
    use super::*;

    fn asked(main: &Main) -> Vec<(u64, Ask)> {
        let Server::Scripted(actions) = &main.server else {
            return Vec::new();
        };
        let asked = actions.iter().filter_map(|action| match action {
            Action::Access { number, ask } => Some((*number, ask.clone())),
            _ => None,
        });
        asked.collect()
    }

    fn own(session: &str) -> Result<Reply, Refusal> {
        Ok(Reply::Own {
            session_id: session.to_owned(),
            scopes: Vec::new(),
        })
    }

    fn lost() -> Result<Reply, Refusal> {
        Err(Refusal {
            tag: String::new(),
            text: "It did not answer.".to_owned(),
        })
    }

    #[test]
    fn the_one_that_the_client_goes_by_is_not_ended() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.end_replaced(Vec::new());
        assert_eq!(asked(&main).len(), 0);

        main.end_replaced(vec!["old".to_owned(), "older".to_owned()]);
        let (number, ask) = asked(&main).pop().expect("a question");
        assert_eq!(ask, Ask::Own);
        assert!(main.replaced_sign_in_answered(number, &own("old")));
        let all = asked(&main);
        let (number, ask) = all[1].clone();
        let session_id = "older".to_owned();
        assert_eq!((all.len(), ask), (2, Ask::RevokeClient { session_id }));

        // One that is over already counts as ended.
        assert!(main.replaced_sign_in_answered(number, &Ok(Reply::Revoked(false))));
        assert_eq!(main.replaced_sign_in.ended, ["older"]);
        assert!(!main.replaced_sign_in_answered(number, &Ok(Reply::Revoked(false))));
    }

    #[test]
    fn what_the_server_did_not_do_is_not_taken_as_done() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        // Which one it goes by was not said: none is ended.
        main.end_replaced(vec!["old".to_owned()]);
        let (number, _) = asked(&main).pop().expect("a question");
        assert!(main.replaced_sign_in_answered(number, &lost()));
        assert_eq!(asked(&main).len(), 1);

        main.end_replaced(vec!["old".to_owned()]);
        let (number, _) = asked(&main).pop().expect("a question");
        main.replaced_sign_in_answered(number, &own("new"));
        let (number, _) = asked(&main).pop().expect("a question");
        main.replaced_sign_in_answered(number, &lost());
        assert!(main.replaced_sign_in.ended.is_empty());
    }
}
