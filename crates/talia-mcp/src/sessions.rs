//! The sessions of MCP 2025-06-18 (`mcpStatefulRuntime.ts`): a client starts
//! one with `initialize` and names it in every later request.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const MAX_SESSIONS: usize = 10_000;

#[derive(Default)]
struct Session {
    /// Requests that are being answered, by JSON-RPC id. The text and the
    /// number 1 are different ids.
    running: Vec<(Value, CancellationToken)>,
    open_posts: usize,
    /// When it was last idle: the count of all such moments.
    idle_since: u64,
    /// Its client can put a question to a person.
    asks_people: bool,
    /// The requests the server sent it that wait for a response, by id.
    asked: Vec<(u64, oneshot::Sender<Value>)>,
}

#[derive(Default)]
struct State {
    by_id: HashMap<String, Session>,
    moments: u64,
    /// Requests the server has sent: their ids count over all sessions.
    requests: u64,
}

#[derive(Default)]
pub struct Sessions(Mutex<State>);

/// A request a session is answering. A session in use is never dropped to make
/// room for another.
pub struct Post {
    sessions: Arc<Sessions>,
    session: String,
    /// The ids of the requests sent to the client for this one.
    asked: Vec<u64>,
    pub cancelled: CancellationToken,
}

impl Post {
    /// Numbers a request to the client, whose response goes to `reply`. `None`
    /// when the session has just ended.
    pub fn ask(&mut self, reply: oneshot::Sender<Value>) -> Option<u64> {
        let mut state = self.sessions.state();
        let id = state.requests + 1;
        let session = state.by_id.get_mut(&self.session)?;
        session.asked.push((id, reply));
        state.requests = id;
        self.asked.push(id);
        Some(id)
    }
}

impl Drop for Post {
    fn drop(&mut self) {
        // Marks this request, so that it is taken off the list below.
        self.cancelled.cancel();
        let mut state = self.sessions.state();
        state.moments += 1;
        let now = state.moments;
        if let Some(session) = state.by_id.get_mut(&self.session) {
            session.open_posts -= 1;
            session.asked.retain(|(id, _)| !self.asked.contains(id));
            session.idle_since = now;
            session
                .running
                .retain(|(_, cancelled)| !cancelled.is_cancelled());
        }
    }
}

impl Sessions {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, id: String, asks_people: bool) {
        let mut state = self.state();
        while state.by_id.len() >= MAX_SESSIONS {
            let idle = state.by_id.iter().filter(|(_, it)| it.open_posts == 0);
            let Some(oldest) = idle.min_by_key(|(_, it)| it.idle_since) else {
                break;
            };
            let oldest = oldest.0.clone();
            state.by_id.remove(&oldest);
        }
        state.moments += 1;
        let session = Session {
            idle_since: state.moments,
            asks_people,
            ..Session::default()
        };
        state.by_id.insert(id, session);
    }

    pub fn exists(&self, id: &str) -> bool {
        self.state().by_id.contains_key(id)
    }

    pub fn asks_people(&self, id: &str) -> bool {
        self.state()
            .by_id
            .get(id)
            .is_some_and(|session| session.asks_people)
    }

    /// Ends a session. What it is still answering ends without an answer.
    pub fn end(&self, id: &str) {
        let ended = self.state().by_id.remove(id);
        for (_, cancelled) in ended.into_iter().flat_map(|session| session.running) {
            cancelled.cancel();
        }
    }

    /// The client's response to a request the server sent it in this session.
    /// One to no such request is dropped.
    pub fn replied(&self, session: &str, id: &Value, response: Value) {
        let mut state = self.state();
        let Some(session) = state.by_id.get_mut(session) else {
            return;
        };
        let wanted = id.as_u64();
        if let Some(at) = session
            .asked
            .iter()
            .position(|(asked, _)| wanted == Some(*asked))
        {
            let (_, reply) = session.asked.remove(at);
            // Whoever asked may have gone.
            let _gone = reply.send(response);
        }
    }

    /// `None` when the session has just ended.
    pub fn post(self: &Arc<Self>, id: &str, request: Option<&Value>) -> Option<Post> {
        let cancelled = CancellationToken::new();
        let mut state = self.state();
        let session = state.by_id.get_mut(id)?;
        session.open_posts += 1;
        if let Some(request) = request {
            session.running.push((request.clone(), cancelled.clone()));
        }
        drop(state);
        Some(Post {
            sessions: Arc::clone(self),
            session: id.to_owned(),
            asked: Vec::new(),
            cancelled,
        })
    }

    /// `notifications/cancelled`: a request of the same session, whichever
    /// connection it came over.
    pub fn cancel(&self, id: &str, request: &Value) {
        if let Some(session) = self.state().by_id.get(id) {
            for (running, cancelled) in &session.running {
                if running == request {
                    cancelled.cancel();
                }
            }
        }
    }
}
