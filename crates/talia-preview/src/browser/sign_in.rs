//! HTTP sign-in (`requestAuth` of `ServerBrowser.ts`): a page asks for a user
//! name and password, which the person who holds the tab may give, and an
//! agent may only turn down. They go to Chromium and nowhere else: they are
//! not kept, logged or said in a status.
//!
//! This is what gets credentials to a server, so all of it is here.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use super::tab::{Dialog, Tab};
use crate::cdp::CdpError;

/// Of a sign-in that is waited for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// Which prompt an answer is for.
    pub challenge_id: String,
    /// The request Chromium holds.
    request: String,
    /// The same request by the name its navigation has.
    navigation: Option<String>,
}

/// An answer to whatever dialog is showing.
#[derive(Default)]
pub(crate) struct DialogAnswer<'a> {
    pub accept: bool,
    pub prompt_text: Option<&'a str>,
    /// Said for a sign-in, and only for one.
    pub auth_challenge_id: Option<&'a str>,
    pub username: Option<&'a str>,
    pub password: Option<&'a str>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DialogError {
    #[error("No dialog is pending.")]
    None,
    #[error("The browser dialog has changed. Read its current status before responding.")]
    Changed,
    #[error(transparent)]
    Browser(#[from] CdpError),
}

/// How many paused requests are remembered; a challenge follows its pause.
const MOST_PAUSED: usize = 64;

/// The documents asked for lately: the request held and its navigation.
#[derive(Debug, Default)]
pub(crate) struct Paused(Mutex<VecDeque<(String, String)>>);

impl Tab {
    /// Has Chromium hold each document's request, which is what it takes to
    /// be asked for credentials. A session has one `Fetch.enable`, so what
    /// `also` holds is said here.
    pub(super) async fn hear_sign_in(&self, also: Option<Value>) -> Result<(), CdpError> {
        // The app asks for credentials itself.
        if self.drawn().is_some() {
            let Some(also) = also else { return Ok(()) };
            let documents = json!({ "patterns": [also], "handleAuthRequests": false });
            return self.call("Fetch.enable", documents).await.map(drop);
        }
        let request =
            json!({ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" });
        let patterns: Vec<Value> = also.into_iter().chain([request]).collect();
        let documents = json!({ "patterns": patterns, "handleAuthRequests": true });
        self.call("Fetch.enable", documents).await.map(drop)
    }

    fn paused(&self) -> std::sync::MutexGuard<'_, VecDeque<(String, String)>> {
        self.paused.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `Fetch.requestPaused`: it goes on as it is.
    pub(crate) fn request_paused(&self, event: &Value) {
        let Some(request) = event["requestId"].as_str() else {
            return;
        };
        if let Some(navigation) = event["networkId"].as_str() {
            let mut paused = self.paused();
            paused.push_back((request.to_owned(), navigation.to_owned()));
            if paused.len() > MOST_PAUSED {
                paused.pop_front();
            }
        }
        self.tell("Fetch.continueRequest", json!({ "requestId": request }));
    }

    fn continue_with(&self, request: &str, response: Value) {
        let params = json!({ "requestId": request, "authChallengeResponse": response });
        self.tell("Fetch.continueWithAuth", params);
    }

    fn cancel(&self, request: &str) {
        self.continue_with(request, json!({ "response": "CancelAuth" }));
    }

    /// `Fetch.authRequired`.
    pub(crate) fn sign_in_asked(&self, event: &Value) {
        let Some(request) = event["requestId"].as_str() else {
            return;
        };
        let challenge = &event["authChallenge"];
        let text = |name: &str| challenge[name].as_str().unwrap_or_default();
        let proxy = if text("source") == "Proxy" {
            "The proxy "
        } else {
            ""
        };
        let mut message = format!("{proxy}{} asks you to sign in.", text("origin"));
        if !text("realm").is_empty() {
            message.push_str(" It says: ");
            message.push_str(text("realm"));
        }
        let navigation = self
            .paused()
            .iter()
            .rev()
            .find(|(held, _)| held == request)
            .map(|(_, navigation)| navigation.clone());
        let dialog = Dialog {
            id: self.uuids.v4(),
            kind: "auth".to_owned(),
            message,
            default_value: String::new(),
            auth: Some(SignIn {
                challenge_id: self.uuids.v4(),
                request: request.to_owned(),
                navigation,
            }),
        };
        // Only one dialog can be answered at a time.
        if !self.show_dialog(dialog) {
            self.cancel(request);
        }
    }

    /// Turns down the sign-in that is waited for, if one is: for another
    /// dialog, or for a navigation other than the one it holds.
    pub(crate) fn abandon_sign_in(&self, navigation: Option<&str>) {
        let abandoned = self.take_dialog_if(|auth| {
            navigation.is_none() || auth.navigation.as_deref() != navigation
        });
        if let Some(auth) = abandoned {
            self.cancel(&auth.request);
            self.broadcast_control();
        }
    }

    /// Answers the dialog that is showing.
    pub(crate) async fn answer_dialog(&self, answer: DialogAnswer<'_>) -> Result<(), DialogError> {
        let dialog = self.dialog().ok_or(DialogError::None)?;
        let challenge = dialog.auth.as_ref().map(|auth| auth.challenge_id.as_str());
        if challenge != answer.auth_challenge_id {
            return Err(DialogError::Changed);
        }
        if let Some(challenge) = challenge {
            // Taken first: a wrong password is asked for again at once.
            let Some(auth) = self.take_dialog_if(|auth| auth.challenge_id == challenge) else {
                return Err(DialogError::Changed);
            };
            let response = if answer.accept {
                json!({
                    "response": "ProvideCredentials",
                    "username": answer.username.unwrap_or_default(),
                    "password": answer.password.unwrap_or_default(),
                })
            } else {
                json!({ "response": "CancelAuth" })
            };
            self.continue_with(&auth.request, response);
        } else {
            let mut params = json!({ "accept": answer.accept });
            if let Some(prompt) = answer.prompt_text {
                params["promptText"] = prompt.into();
            }
            self.call("Page.handleJavaScriptDialog", params).await?;
            // The page may have opened another meanwhile.
            self.dialog_answered(&dialog.id);
        }
        // What the dialog held up may change the page.
        self.refs().end();
        self.broadcast_control();
        Ok(())
    }

    /// What `work` comes to, or none once the page asks to sign in, which
    /// holds its navigation until somebody answers (`settleOnAuth`).
    pub(crate) async fn unless_signing_in<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut changed = self.changes();
        let asked = async {
            while !self.dialog().is_some_and(|dialog| dialog.auth.is_some()) {
                if changed.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::select! {
            biased;
            done = work => Some(done),
            () = asked => None,
        }
    }
}
