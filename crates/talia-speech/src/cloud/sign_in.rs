//! OpenRouter's sign-in (`OpenRouterSignIn.ts`): OAuth with PKCE, which makes
//! an API key for this environment. The verifier and the key stay here; a
//! client only opens the address.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt as _, Limited};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use talia_prims::{Clock, Random, clock};

use super::net::Net;

const AUTHORIZE: &str = "https://openrouter.ai/auth";
const EXCHANGE: &str = "https://openrouter.ai/api/v1/auth/keys";
/// OpenRouter's codes last ten minutes; a sign-in left open longer is given up.
const LIFETIME: Duration = Duration::from_secs(600);
/// Each start is a click, and a flood of them must not grow without bound.
const MOST_PENDING: usize = 16;
/// The longest the exchange may take.
const TIMEOUT: Duration = Duration::from_secs(30);

/// How a sign-in stands, as the wire names it: `pending`, `signed-in`,
/// `rejected`, `unavailable` or `expired`.
pub(crate) type Status = &'static str;

struct Pending {
    state: String,
    verifier: String,
    until: Duration,
}

#[derive(Default)]
struct Held {
    /// The oldest first.
    pending: VecDeque<Pending>,
    /// How finished sign-ins ended, kept as long as one could be waited for.
    ended: HashMap<String, (Status, Duration)>,
}

#[derive(Default)]
pub(crate) struct SignIns(Mutex<Held>);

impl SignIns {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a sign-in: the address to open, and its state. OpenRouter
    /// returns to `callback`, or shows a code to paste without one.
    pub(crate) fn start(
        &self,
        random: &dyn Random,
        now: Duration,
        callback: Option<&str>,
        label: &str,
    ) -> (String, String) {
        let token = |length| {
            let mut bytes = vec![0; length];
            random.fill(&mut bytes);
            URL_SAFE_NO_PAD.encode(bytes)
        };
        let (state, verifier) = (token(32), token(64));
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        if let Some(callback) = callback {
            query.append_pair("callback_url", callback);
        }
        query
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("key_label", label)
            .append_pair("state", &state);
        let address = format!("{AUTHORIZE}?{}", query.finish());
        let mut held = self.held();
        held.pending.retain(|pending| pending.until > now);
        held.ended.retain(|_, (_, until)| *until > now);
        while held.pending.len() >= MOST_PENDING {
            held.pending.pop_front();
        }
        held.pending.push_back(Pending {
            state: state.clone(),
            verifier,
            until: now + LIFETIME,
        });
        (address, state)
    }

    /// Takes a pending sign-in's verifier, so that one code is exchanged for
    /// it. `None`: there is no such sign-in; `Some(None)`: it has expired.
    pub(crate) fn take(&self, state: &str, now: Duration) -> Option<Option<String>> {
        let mut held = self.held();
        let at = held.pending.iter().position(|one| one.state == state)?;
        let pending = held.pending.remove(at)?;
        Some((pending.until > now).then_some(pending.verifier))
    }

    /// Notes how a sign-in that was taken ended.
    pub(crate) fn ended(&self, state: &str, status: Status, now: Duration) {
        let mut held = self.held();
        held.ended
            .insert(state.to_owned(), (status, now + LIFETIME));
    }

    pub(crate) fn status(&self, state: &str, now: Duration) -> Status {
        let held = self.held();
        let pending = held.pending.iter().any(|one| {
            let same = one.state == state;
            same && one.until > now
        });
        if pending {
            return "pending";
        }
        let ended = held.ended.get(state).filter(|(_, until)| *until > now);
        ended.map_or("expired", |(status, _)| status)
    }
}

/// Exchanges a code for a key. The error is how the sign-in ended.
pub(crate) async fn exchange(
    net: &Net,
    time: &dyn Clock,
    code: &str,
    verifier: &str,
) -> Result<String, Status> {
    #[derive(Deserialize)]
    struct Exchanged {
        key: String,
    }
    let asked = async {
        let body = talia_json::stringify(&json!({
            "code": code,
            "code_verifier": verifier,
            "code_challenge_method": "S256",
        }));
        let body = Some(("application/json", body.into_bytes()));
        let response = net.send(EXCHANGE, None, body).await;
        let response = response.map_err(|_| "unavailable")?;
        let status = response.status();
        if !status.is_success() {
            // The number only: a body could say what was sent.
            tracing::warn!(status = status.as_u16(), "OpenRouter refused a sign-in");
            return Err(match status.as_u16() {
                400 | 403 => "rejected",
                _ => "unavailable",
            });
        }
        let body = Limited::new(response.into_body(), 64 << 10);
        let body = body.collect().await.map_err(|_| "unavailable")?.to_bytes();
        let exchanged = talia_json::from_slice::<Exchanged>(&body);
        exchanged
            .map(|exchanged| exchanged.key)
            .map_err(|_| "unavailable")
    };
    let asked = clock::timeout(time, TIMEOUT, asked).await;
    asked.unwrap_or(Err("unavailable"))
}
