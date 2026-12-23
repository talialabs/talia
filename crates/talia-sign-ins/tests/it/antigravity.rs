//! Antigravity's state machine and what it makes of links, against upstream's
//! `AntigravityAuth.ts`: `antigravity.json`, made by `tests/upstream/regenerate.sh`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp::error::AcpError;
use talia_kernel::testing::{CountingUuids, id};
use talia_prims::ManualClock;
use talia_sign_ins::antigravity::{Attempt, Authorization, Driver, Failure, Flow, Redirect};
use talia_sign_ins::flow::{Callback, Controls, Given, States, StopSessions, refused};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use url::Url;

const CODE_LINK: &str = "https://accounts.google.com/o/oauth2/auth?response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=test-state";
const LOOPBACK_LINK: &str = "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A51234%2F&state=test-state";

fn recorded(list: &str) -> Vec<Value> {
    let mut recorded: Value = serde_json::from_str(include_str!("../antigravity.json")).unwrap();
    serde_json::from_value(recorded[list].take()).unwrap()
}

/// The errors of `antigravity.mjs`.
fn failure(kind: &str) -> Failure {
    let request = |code, message: &str| Failure::Agent {
        error: AcpError::request(code, message),
        opening: true,
    };
    let exited = |how: &str| AcpError::Exited {
        how: how.to_owned(),
        stderr: ": secret".to_owned(),
    };
    match kind {
        "login" => refused("start", "The login did not work.").into(),
        "setup" => refused("start", "It is not installed.").into(),
        "forward" => refused("complete", "never shown").into(),
        "wrapped" => refused("runtime", "Update it.").into(),
        "subscription" => request(-32603, "SUBSCRIPTION_REQUIRED: secret"),
        "denied" => request(-32603, "The user Denied Access, secret"),
        "internal" => request(-32603, "secret"),
        "params" => request(-32602, "secret"),
        "exited" => exited(" with code 3").into(),
        "signal" => exited(" after signal SIGKILL").into(),
        "gone" => AcpError::Ended.into(),
        _ => panic!("no error {kind}"),
    }
}

/// Upstream's options in `antigravity.mjs`.
struct Scripted {
    options: Value,
    did: Mutex<Vec<Value>>,
    gates: Mutex<Vec<oneshot::Sender<Option<String>>>>,
}

impl Scripted {
    fn did(&self, what: impl Into<String>) {
        self.did.lock().unwrap().push(json!(what.into()));
    }

    fn way(&self) -> &str {
        self.options["way"].as_str().unwrap_or("code")
    }

    async fn wait(&self, what: &str) -> Result<(), Failure> {
        self.did(what);
        let (open, gate) = oneshot::channel();
        self.gates.lock().unwrap().push(open);
        match gate.await {
            Ok(Some(kind)) => Err(failure(&kind)),
            _ => Ok(()),
        }
    }

    fn show(&self, attempt: &Attempt, own: &str, redirect: Redirect) -> Result<(), Failure> {
        let urls = match self.options.get("url") {
            None => vec![json!(own)],
            Some(Value::Array(urls)) => urls.clone(),
            Some(Value::Null) => Vec::new(),
            Some(url) => vec![url.clone()],
        };
        let mut shown = urls.iter().map(|url| url.as_str().unwrap());
        shown.try_for_each(|url| attempt.show(url, redirect))
    }

    async fn login(&self, attempt: &Attempt) -> Result<(), Failure> {
        let code = attempt.code();
        let submitted = async {
            if let Ok(code) = code.await {
                self.did(format!("code {code}"));
            }
            std::future::pending().await
        };
        if self.show(attempt, CODE_LINK, Redirect::Code).is_err() {
            self.did("login");
            let detail = "Antigravity returned an invalid Google sign-in link.";
            return Err(refused("start", detail).into());
        }
        tokio::select! {
            done = self.wait("login") => done,
            done = submitted => done,
        }
    }

    async fn run(&self, attempt: &Attempt) -> Result<(), Failure> {
        if self.way() == "code" {
            self.login(attempt).await?;
        }
        attempt.starting(self.wait("initialize")).await?;
        let session = async {
            if self.way() == "loopback" {
                self.show(attempt, LOOPBACK_LINK, Redirect::Loopback)?;
            }
            self.wait("session").await
        };
        attempt.connecting(session).await?;
        attempt.checking();
        self.did("learn");
        Ok(())
    }
}

#[async_trait]
impl Driver for Scripted {
    fn uses_browser(&self) -> bool {
        self.way() != "key"
    }

    async fn sign_in(&self, attempt: &Attempt) -> Result<(), Failure> {
        tokio::select! {
            result = self.run(attempt) => result,
            () = attempt.stopped() => Err(refused("start", "never shown").into()),
        }
    }

    async fn sign_out(&self, given_up: &CancellationToken) -> Result<(), Failure> {
        let work = async {
            self.wait("initialize").await?;
            if self.options["logout"] == "never" {
                let detail =
                    "This Antigravity version does not support sign-out. Update the provider.";
                return Err(refused("logout", detail).into());
            }
            self.wait("logout").await?;
            self.did("forget");
            Ok(())
        };
        tokio::select! {
            result = work => result,
            () = given_up.cancelled() => Err(refused("logout", "never shown").into()),
        }
    }

    async fn forward(&self, _callback: &Url) -> bool {
        self.wait("forward").await.is_ok()
    }
}

struct World {
    clock: ManualClock,
    driver: Arc<Scripted>,
    flow: Arc<Flow>,
    /// The attempts in the order they were first seen.
    ids: Vec<String>,
    answers: Vec<mpsc::UnboundedReceiver<Value>>,
    own: States,
    other: States,
}

impl World {
    async fn new(options: Value) -> Self {
        let clock = ManualClock::default();
        let driver = Arc::new(Scripted {
            options,
            did: Mutex::default(),
            gates: Mutex::default(),
        });
        let env = talia_kernel::Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let flow = Flow::new(id("antigravity"), Arc::clone(&driver) as _, env);
        Self {
            clock,
            own: flow.subscribe("own").await,
            other: flow.subscribe("other").await,
            driver,
            flow: Arc::new(flow),
            ids: Vec::new(),
            answers: Vec::new(),
        }
    }

    fn stop_sessions(&self) -> StopSessions {
        let driver = Arc::clone(&self.driver);
        Box::pin(async move {
            driver.did("stop sessions");
            if driver.options["sessions"] == "fail" {
                return Err(refused("stopSessions", "Could not stop all sessions."));
            }
            Ok(())
        })
    }

    /// Does one step; a call goes on by itself.
    async fn step(&mut self, step: &[Value]) {
        let text = |at: usize| step.get(at).and_then(Value::as_str).map(str::to_owned);
        let what = text(0).unwrap();
        match what.as_str() {
            "subscribe" => return,
            "next" => {
                let gate = self.driver.gates.lock().unwrap().pop().unwrap();
                let _ = gate.send(text(1));
                return;
            }
            "advance" => {
                let time = Duration::from_millis(step[1].as_u64().unwrap());
                return self.clock.advance(time).await;
            }
            _ => {}
        }
        let last = self.ids.last().cloned().unwrap_or("none".to_owned());
        let (flow, stop) = (Arc::clone(&self.flow), self.stop_sessions());
        let client = text(1).unwrap_or_default();
        let (second, third) = (text(2), text(3));
        let (sender, answer) = mpsc::unbounded_channel();
        self.answers.push(answer);
        tokio::spawn(async move {
            let result = match what.as_str() {
                "start" => flow.start(&client, None, Callback::default(), stop).await,
                "complete" => flow.complete(&client, &last, second.unwrap()).await,
                "respond" => {
                    let values = |code| Given::Credentials([("code".to_owned(), code)].into());
                    let interaction = third.unwrap_or(last.clone());
                    let given = second.map(values);
                    flow.respond(&client, &last, &interaction, given).await
                }
                "cancel" => flow.cancel(&client, &second.unwrap_or(last)).await,
                "logout" => flow.logout(stop).await,
                _ => panic!("no step {what}"),
            };
            let answer = result.unwrap_or_else(
                |error| json!({"refused": error.operation, "detail": error.detail}),
            );
            let _ = sender.send(json!({"to": what, "answer": answer}));
        });
    }

    /// A state as `antigravity.mjs` writes it down.
    fn named(&mut self, mut state: Value) -> Value {
        if let Some(id) = state["flowId"].as_str() {
            if !self.ids.iter().any(|known| known == id) {
                self.ids.push(id.to_owned());
            }
            let at = self.ids.iter().position(|known| known == id).unwrap();
            let name = json!(format!("flow-{}", at + 1));
            if let Some(asked) = state.get_mut("interaction").and_then(|it| it.get_mut("id")) {
                *asked = name.clone();
            }
            state["flowId"] = name;
        }
        state
    }

    /// What has come of the steps so far.
    async fn drain(&mut self, step: &Value) -> Value {
        // Lets everything run until it waits.
        self.clock.advance(Duration::ZERO).await;
        self.clock.advance(Duration::ZERO).await;
        let drained =
            |from: &mut States| std::iter::from_fn(|| from.try_recv().ok()).collect::<Vec<_>>();
        let (own, other) = (drained(&mut self.own), drained(&mut self.other));
        let answers = self.answers.iter_mut();
        let answers: Vec<Value> = answers
            .flat_map(|from| std::iter::from_fn(|| from.try_recv().ok()))
            .collect();
        let own: Vec<_> = own.into_iter().map(|state| self.named(state)).collect();
        let other: Vec<_> = other.into_iter().map(|state| self.named(state)).collect();
        let answers: Vec<_> = answers
            .into_iter()
            .map(|mut one| {
                one["answer"] = self.named(one["answer"].take());
                one
            })
            .collect();
        let driver = std::mem::take(&mut *self.driver.did.lock().unwrap());
        json!({"step": step, "answers": answers, "own": own, "other": other, "driver": driver})
    }
}

#[tokio::test]
async fn it_goes_through_upstreams_states() {
    for case in recorded("flows") {
        let name = case["name"].as_str().unwrap();
        let mut world = World::new(case["driver"].clone()).await;
        for expected in case["steps"].as_array().unwrap() {
            let step = &expected["step"];
            world.step(step.as_array().unwrap()).await;
            let ours = world.drain(step).await;
            assert_eq!(&ours, expected, "{name}, {step}");
        }
    }
}

#[tokio::test]
async fn no_session_opens_while_it_changes() {
    let mut world = World::new(json!({})).await;
    let access = world.flow.access();
    assert!(!world.flow.is_changing());
    world.step(&[json!("start"), json!("own")]).await;
    assert!(!access.is_cancelled());
    world.drain(&Value::Null).await;
    assert!(access.is_cancelled(), "what was opening is given up");
    assert!(world.flow.is_changing());
    let closed = world.flow.close();
    closed.await;
    assert!(world.flow.is_changing(), "nothing opens with it any more");
    let seen = world.drain(&Value::Null).await;
    assert_eq!(seen["own"], json!([]), "nobody is told");
}

#[test]
fn only_googles_own_links_are_shown() {
    for case in recorded("links") {
        let text = case["text"].as_str().unwrap();
        for (kind, redirect) in [("code", Redirect::Code), ("loopback", Redirect::Loopback)] {
            let link = Authorization::parse(text, redirect);
            assert!(link.as_ref().is_none_or(|link| link.url == text));
            let ours = link.map(|link| [link.redirect_uri, link.state]);
            assert_eq!(json!(ours), case[kind], "{kind} {text:?}");
        }
    }
}

#[test]
fn a_code_is_told_from_other_words() {
    let link = Authorization::parse(CODE_LINK, Redirect::Code).unwrap();
    for case in recorded("codes") {
        let text = case["text"].as_str().unwrap();
        assert_eq!(json!(link.code(text)), case["code"], "{text:?}");
    }
}

#[test]
fn only_an_answer_to_this_sign_in_is_brought_to_the_agent() {
    let link = Authorization::parse(LOOPBACK_LINK, Redirect::Loopback).unwrap();
    for case in recorded("callbacks") {
        let text = case["text"].as_str().unwrap();
        let ours = match link.callback(text) {
            Ok(url) => json!({"text": text, "url": url.as_str()}),
            Err(refused) => json!({"text": text, "refused": refused}),
        };
        assert_eq!(ours, case);
    }
}
