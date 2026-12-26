//! A sign-in of the app's own at a server that is bound to a key: whoever has only its token can do
//! nothing with it. The app makes one where Talia Connect is switched on with a sign-in that cannot
//! be given the right to that ([`crate::connect`]); pairing by a link still gives one without a key.
//!
//! The key belongs to this one sign-in and is kept with its token, in one text ([`MARK`]): so the
//! two are saved, moved and removed together, wherever a token is. What is kept is the first token.
//! It is good for an hour, and for as long as the server knows the session it can be traded for the
//! next one, which is only in memory (`renew_token` in `crates/talia-auth`).

use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, StatusCode};
use serde::Deserialize;
use url::Url;
use url::form_urlencoded::Serializer;

use super::{Keys, LARGEST_DESCRIPTION, Unopened, Unsent, Way, secret};
use crate::connect::{BadKey, Key, Pass, World};
use crate::http::{HttpError, PROTOCOL};
use crate::store::{Session, Token};

/// What a kept text with a key begins with. No token of a server's does: those have no colon.
const MARK: &str = "dpop:";
const PATH: &str = "/oauth/token";
const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
const PAIRING_CODE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
const PATIENCE: Duration = Duration::from_secs(30);
/// Between two looks whether the token has to be renewed, at least and at most: a pause does not
/// count the time a computer slept.
const PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

/// The app's own sign-in at a server, with what it needs to use it.
pub(crate) struct Own {
    session: Session,
    pub(super) bound: Option<Bound>,
}

impl Deref for Own {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.session
    }
}

impl PartialEq for Own {
    fn eq(&self, other: &Self) -> bool {
        self.session == other.session
    }
}

pub(super) struct Bound {
    /// The key and the token that were kept. None when they cannot be read: then nothing is sent.
    kept: Option<(Arc<Key>, Token)>,
    world: World,
    pass: Mutex<Option<Pass>>,
    /// Held while a token is asked for: once at a time.
    asking: tokio::sync::Mutex<()>,
}

/// What a kept text has in it. None for a token without a key.
fn parts(kept: &str) -> Option<Option<(Arc<Key>, Token)>> {
    let rest = kept.strip_prefix(MARK)?;
    Some(rest.split_once(':').and_then(|(key, token)| {
        let key = Key::read(&URL_SAFE_NO_PAD.decode(key).ok()?).ok()?;
        Some((Arc::new(key), token.into()))
    }))
}

impl From<Session> for Own {
    fn from(session: Session) -> Self {
        let bound = parts(&session.token.0).map(|kept| Bound {
            kept,
            world: World::real(),
            pass: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
        });
        Self { session, bound }
    }
}

impl Bound {
    fn held(&self) -> Option<Pass> {
        let pass = self.pass.lock().unwrap_or_else(PoisonError::into_inner);
        pass.clone().filter(|pass| !pass.ends_soon())
    }

    fn hold(&self, pass: Option<Pass>) {
        *self.pass.lock().unwrap_or_else(PoisonError::into_inner) = pass;
    }
}

#[derive(Deserialize)]
struct Given {
    access_token: String,
    token_type: String,
    expires_in: i64,
}

/// A new sign-in that is saved nowhere yet. No `Debug`: it opens the server.
pub(crate) struct Traded {
    /// As it is to be kept.
    pub(crate) token: Token,
    /// The same way to the server as before, by the new sign-in.
    pub(crate) keys: Keys,
}

/// The system, by the name a server writes in its list.
fn system() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    }
}

impl Keys {
    /// Trades a proof, with what `fields` say, for a token that is bound to its key. It goes only to
    /// the server of these keys, after that has said that it is the one.
    async fn trade(
        &self,
        origin: &str,
        key: &Arc<Key>,
        world: &World,
        fields: &[(&str, &str)],
    ) -> Result<Pass, Unopened> {
        let unfit = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string());
        let url = Url::parse(origin).map_err(|error| unfit(&error))?;
        let proof = key.prove("POST", &format!("{origin}{PATH}"), None, &world.once());
        let proof = proof.map_err(|bad| unfit(&bad))?;
        let body = Serializer::new(String::new())
            .append_pair(
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            )
            .append_pair("requested_token_type", ACCESS_TOKEN)
            .extend_pairs(fields)
            .finish();
        let request = Request::builder()
            .method(Method::POST)
            .uri(PATH)
            .header(header::HOST, url.authority())
            .header(header::USER_AGENT, crate::rpc::AGENT)
            .header("x-t3-orchestration-protocol", PROTOCOL)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::CONTENT_LENGTH, body.len())
            .header("dpop", secret(&proof).map_err(Unopened::Failed)?)
            .body(Full::new(Bytes::from(body)))
            .map_err(|error| unfit(&error))?;
        let trading = async {
            // The connection of the client may be the one that this is for.
            let answered = self.on_checked(origin, request, None, false).await;
            let (answer, _) = answered.map_err(|error| match error {
                Unsent::Words(why) | Unsent::Lost(why) => Unopened::Failed(why),
                Unsent::Unopened(why) => why,
            })?;
            match answer.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Unopened::SignIn),
                status if status.is_success() => {}
                status => return Err(unfit(&HttpError::Status(status))),
            }
            let body = Limited::new(answer.into_body(), LARGEST_DESCRIPTION);
            let body = body.collect().await.map_err(|error| unfit(&error))?;
            let given: Option<Given> = serde_json::from_slice(&body.to_bytes()).ok();
            // One that is not bound would open the server for whoever has it.
            given
                .filter(|given| given.token_type == "DPoP")
                .ok_or_else(|| {
                    Unopened::Failed("The server gave no session for this app's key.".to_owned())
                })
        };
        let given = tokio::time::timeout(PATIENCE, trading).await;
        let given = given.unwrap_or_else(|_| Err(unfit(&HttpError::Silent)))?;
        Ok(Pass::new(
            origin,
            given.access_token.into(),
            Arc::clone(key),
            world.clone(),
            given.expires_in,
        ))
    }

    /// Trades a pairing code for a sign-in that is bound to a new key, at the address these keys go
    /// to.
    pub(crate) async fn trade_code(&self, code: &str) -> Result<Traded, Unopened> {
        let Way::Paired(own) = self.way() else {
            return Err(Unopened::SignIn);
        };
        let bad = |bad: BadKey| Unopened::Failed(bad.to_string());
        let kept = Key::make().map_err(bad)?;
        let key = Arc::new(Key::read(&kept).map_err(bad)?);
        let world = World::real();
        let fields = [
            ("subject_token", code),
            ("subject_token_type", PAIRING_CODE),
            ("client_label", "talia desktop"),
            ("client_device_type", "desktop"),
            ("client_os", system()),
        ];
        let pass = self.trade(&own.origin, &key, &world, &fields).await?;
        let kept = URL_SAFE_NO_PAD.encode(kept);
        let token = Token(format!("{MARK}{kept}:{}", pass.token.0));
        let session = Session {
            token: token.clone(),
            ..own.session.clone()
        };
        let own = Own::from(session);
        if let Some(bound) = &own.bound {
            bound.hold(Some(pass));
        }
        Ok(Traded {
            token,
            keys: self.fixed(Way::Paired(Arc::new(own))),
        })
    }

    /// What is good for a request now, by a sign-in that is bound to a key.
    pub(super) async fn pass_of(&self, own: &Own, bound: &Bound) -> Result<Pass, Unopened> {
        if let Some(pass) = bound.held() {
            return Ok(pass);
        }
        let _one = bound.asking.lock().await;
        // Whoever was first got one for all.
        if let Some(pass) = bound.held() {
            return Ok(pass);
        }
        let (key, token) = bound.kept.as_ref().ok_or(Unopened::SignIn)?;
        let fields = [
            ("subject_token", token.0.as_str()),
            ("subject_token_type", ACCESS_TOKEN),
        ];
        let pass = self.trade(&own.origin, key, &bound.world, &fields).await?;
        bound.hold(Some(pass.clone()));
        Ok(pass)
    }

    /// Another one after the server turned `refused` down. None when that one was new.
    pub(super) async fn another_of(
        &self,
        own: &Own,
        bound: &Bound,
        refused: &Pass,
    ) -> Option<Result<Pass, Unopened>> {
        if refused.is_young() {
            return None;
        }
        // Unless there is another one by now.
        if { bound.held() }.is_some_and(|held| held.token == refused.token) {
            bound.hold(None);
        }
        Some(self.pass_of(own, bound).await)
    }

    /// Renews ahead of the end of each token while a socket is open: the server keeps a session
    /// that is renewed. Ends when the server does not know it any more.
    pub(super) async fn keep_bound(&self, own: Arc<Own>) {
        let Some(bound) = &own.bound else {
            return;
        };
        loop {
            let left = { bound.held() }.map_or(Duration::ZERO, |pass| pass.left());
            tokio::time::sleep(left.clamp(PAUSE, LONGEST_PAUSE)).await;
            match self.pass_of(&own, bound).await {
                Ok(_) => {}
                Err(Unopened::SignIn) => return,
                Err(_) => tokio::time::sleep(LONGEST_PAUSE).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(token: &str) -> Own {
        Own::from(Session {
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: "a".to_owned(),
            label: "a".to_owned(),
            token: token.into(),
        })
    }

    #[test]
    fn a_kept_text_has_the_key_and_the_token_or_is_not_used() {
        assert!(own("a.b").bound.is_none());
        let key = Key::make().unwrap();
        let text = format!("{MARK}{}:a.b", URL_SAFE_NO_PAD.encode(key));
        let bound = own(&text).bound.unwrap();
        assert_eq!(bound.kept.unwrap().1.0, "a.b");
        for broken in ["dpop:", "dpop:a.b", "dpop:AAAA:a.b"] {
            assert!(own(broken).bound.unwrap().kept.is_none(), "{broken}");
        }
    }

    /// It would be sent as it is otherwise, with the key.
    #[tokio::test]
    async fn one_that_cannot_be_read_is_not_sent() {
        let session = own("dpop:AAAA:a.b").session;
        let pass = Keys::of(session).pass().await;
        assert!(matches!(pass, Err(Unopened::SignIn)));
    }
}
