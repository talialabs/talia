//! The state machine against upstream's `providerAuthFlow.ts`: the steps and
//! what came of them are in `flow.json`, made by `tests/upstream/regenerate.sh`.

use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_kernel::testing::{CountingUuids, id};
use talia_prims::ManualClock;
use talia_sign_ins::flow::{
    Attempt, Callback, CallbackKind, Controls, Field, Flow, Given, Interaction, Method, Owner,
    Refused, SignIn, States, StopSessions, refused,
};
use tokio::sync::{Notify, mpsc, watch};

/// Upstream's driver in `flow.mjs`.
struct Scripted {
    options: Value,
    did: Arc<Mutex<Vec<Value>>>,
    finish: Notify,
    held: watch::Sender<bool>,
    flow: OnceLock<Weak<Flow>>,
    /// Each time it was told that a change is over: whether one still ran.
    settled: Mutex<Vec<bool>>,
}

impl Scripted {
    fn did(&self, what: impl Into<String>) {
        self.did.lock().unwrap().push(json!(what.into()));
    }

    async fn waiting(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        let (ask, url) = ("ask".to_owned(), "https://example.com/login".to_owned());
        let pasted = method == "code";
        let mut replies = attempt.ask(if method == "fields" {
            let (name, label) = ("key", "Key");
            let secret = true;
            Interaction::Credentials {
                id: ask,
                fields: vec![Field {
                    name,
                    label,
                    secret,
                }],
            }
        } else if method == "device" {
            Interaction::DeviceCode {
                id: ask,
                url,
                user_code: "AB-12".to_owned(),
            }
        } else {
            Interaction::Browser {
                id: ask,
                url,
                requires_consent: false,
                accepts_callback: Some(pasted),
                callback_kind: pasted.then_some(CallbackKind::Code),
            }
        });
        let mut code = None;
        loop {
            let reply = tokio::select! {
                () = self.finish.notified() => break,
                reply = replies.next() => reply,
            };
            if reply.pasted() == "malformed" {
                reply.answer(Err(refused("complete", "Paste the code again.")));
                continue;
            }
            if method == "fields" {
                let key = reply.field("key").to_owned();
                if key == "slow" {
                    let _ = self.held.subscribe().wait_for(|held| !held).await;
                }
                reply.answer(if key.is_empty() {
                    Err(refused("respond", "Enter a key."))
                } else {
                    Ok(())
                });
                code = Some(key);
                continue;
            }
            code = Some(reply.pasted().to_owned());
            attempt.verifying();
            reply.answer(Ok(()));
        }
        attempt.verifying();
        if code.as_deref() == Some("wrong") {
            return Err(refused("start", "It did not take the code."));
        }
        Ok(())
    }
}

#[async_trait]
impl SignIn for Scripted {
    async fn methods(&self) -> Result<Vec<Method>, Refused> {
        let ids: &[&str] = match self.options["methods"].as_str() {
            Some("fail") => {
                return Err(refused("methods", "The agent does not say how to sign in."));
            }
            Some(_) => &[],
            None => &["code", "page", "device", "fields", "broken", "crash"],
        };
        let method = |id: &&str| Method {
            id: (*id).to_owned(),
            account_email: None,
            can_remove: None,
            name: (*id).to_owned(),
            description: None,
            kind: "agent",
        };
        Ok(ids.iter().map(method).collect())
    }

    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        self.did(format!("sign in with {method}"));
        match method {
            "broken" => return Err(refused("start", "Could not start it.")),
            "crash" => panic!("secret"),
            _ => {}
        }
        let result = tokio::select! {
            result = self.waiting(method, attempt) => result,
            () = attempt.stopped() => Err(refused("start", "never shown")),
        };
        self.did("stopping");
        let _ = self.held.subscribe().wait_for(|held| !held).await;
        self.did("stopped");
        result
    }

    async fn logout(&self) -> Result<Option<String>, Refused> {
        self.did("sign out");
        match self.options["logout"].as_str() {
            Some("fails") => Err(refused("logout", "It did not sign out.")),
            Some("breaks") => panic!("secret"),
            Some(_) => Ok(None),
            None => Ok(Some("Signed out of the agent.".to_owned())),
        }
    }

    fn settled(&self) {
        let flow = self.flow.get().and_then(Weak::upgrade).unwrap();
        self.settled.lock().unwrap().push(flow.is_changing());
    }
}

struct World {
    clock: ManualClock,
    driver: Arc<Scripted>,
    flow: Arc<Flow>,
    /// The flows in the order they were first seen.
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
            did: Arc::default(),
            finish: Notify::new(),
            held: watch::Sender::new(false),
            flow: OnceLock::new(),
            settled: Mutex::default(),
        });
        let env = talia_kernel::Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        };
        let sign_in = Arc::clone(&driver) as _;
        let flow = Arc::new(Flow::new(id("claudeAgent"), Owner::Provider, sign_in, env));
        let _ = driver.flow.set(Arc::downgrade(&flow));
        Self {
            clock,
            own: flow.subscribe("own").await,
            other: flow.subscribe("other").await,
            driver,
            flow,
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
            "finish" => return self.driver.finish.notify_waiters(),
            "hold" | "release" => {
                self.driver.held.send_replace(what == "hold");
                return;
            }
            "advance" => {
                let time = Duration::from_millis(step[1].as_u64().unwrap());
                return self.clock.advance(time).await;
            }
            _ => {}
        }
        let last = self.ids.last().cloned().unwrap_or("none".to_owned());
        let flow_id = |at: usize| text(at).unwrap_or(last.clone());
        let (flow, stop) = (Arc::clone(&self.flow), self.stop_sessions());
        let client = text(1).unwrap_or_default();
        let (second, third) = (text(2), text(3));
        let (own_id, pasted_id) = (flow_id(2), flow_id(3));
        let (sender, answer) = mpsc::unbounded_channel();
        self.answers.push(answer);
        tokio::spawn(async move {
            let result = match what.as_str() {
                "start" => flow.start(&client, second, Callback::default(), stop).await,
                "complete" => {
                    let pasted = second.unwrap();
                    flow.complete(&client, &pasted_id, pasted).await
                }
                "respond" => {
                    let values = |key| Given::Credentials([("key".to_owned(), key)].into());
                    let asked = third.as_deref().unwrap_or("ask");
                    let given = second.map(values);
                    flow.respond(&client, &last, asked, given).await
                }
                "cancel" => flow.cancel(&client, &own_id).await,
                "logout" => flow.logout(stop).await,
                "invalidate" => {
                    flow.invalidate().await;
                    Ok(Value::Null)
                }
                _ => panic!("no step {what}"),
            };
            let answer = result.unwrap_or_else(
                |error| json!({"refused": error.operation, "detail": error.detail}),
            );
            let _ = sender.send(json!({"to": what, "answer": answer}));
        });
    }

    /// A state as `flow.mjs` writes it down.
    fn named(&mut self, mut state: Value) -> Value {
        if let Some(id) = state["flowId"].as_str() {
            if !self.ids.iter().any(|known| known == id) {
                self.ids.push(id.to_owned());
            }
            let at = self.ids.iter().position(|known| known == id).unwrap();
            state["flowId"] = json!(format!("flow-{}", at + 1));
        }
        if let Some(methods) = state.get("methods").and_then(Value::as_array) {
            let ids: Vec<_> = methods
                .iter()
                .map(|one| one["id"].as_str().unwrap())
                .collect();
            state["methods"] = json!(ids.join(" "));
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
    let cases: Vec<Value> = serde_json::from_str(include_str!("../flow.json")).unwrap();
    for case in cases {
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

/// Upstream closes a flow with its instance, and tells nobody.
#[tokio::test]
async fn closing_ends_the_attempt_and_waits_for_it() {
    let mut world = World::new(json!({})).await;
    world
        .step(&[json!("start"), json!("own"), json!("code")])
        .await;
    world.drain(&Value::Null).await;
    world.driver.held.send_replace(true);
    let closed = tokio::spawn(world.flow.close());
    let seen = world.drain(&Value::Null).await;
    assert_eq!(seen["driver"], json!(["stopping"]));
    assert_eq!(seen["own"], json!([]));
    assert!(!closed.is_finished());
    assert!(world.flow.is_changing(), "nothing opens with it any more");
    world.driver.held.send_replace(false);
    closed.await.unwrap();
    world
        .step(&[json!("start"), json!("own"), json!("code")])
        .await;
    let seen = world.drain(&Value::Null).await;
    assert_eq!(seen["answers"][0]["answer"]["refused"], "start");
}

#[tokio::test]
async fn a_sign_out_that_breaks_does_not_shut_the_gate() {
    let mut world = World::new(json!({"logout": "breaks"})).await;
    world.step(&[json!("logout")]).await;
    let seen = world.drain(&Value::Null).await;
    let failed = "Could not sign out. Try again.";
    assert_eq!(seen["answers"][0]["answer"]["detail"], failed);
    assert_eq!(seen["own"][1]["message"], failed, "{seen}");
    assert!(!world.flow.is_changing());
}

/// Sessions that are opening end before the ones that run are stopped.
#[tokio::test]
async fn a_change_withdraws_what_opens() {
    let mut world = World::new(json!({})).await;
    for step in [&["start", "own", "code"][..], &["logout"], &["invalidate"]] {
        let access = world.flow.access();
        assert!(!access.is_cancelled());
        let step: Vec<_> = step.iter().map(|word| json!(word)).collect();
        world.step(&step).await;
        world.drain(&Value::Null).await;
        assert!(access.is_cancelled(), "{step:?}");
    }
    assert!(!world.flow.is_changing());
}

/// Whoever asks for the login when a change is over gets it.
#[tokio::test]
async fn a_change_is_over_when_it_is_told() {
    let mut world = World::new(json!({})).await;
    for steps in [
        &[&["start", "own", "broken"][..]][..],
        &[&["start", "own", "code"], &["cancel", "own"]],
        &[&["start", "own", "page"], &["finish"]],
        &[&["logout"]],
    ] {
        for step in steps {
            let step: Vec<_> = step.iter().map(|word| json!(word)).collect();
            world.step(&step).await;
            world.drain(&Value::Null).await;
        }
        let settled = std::mem::take(&mut *world.driver.settled.lock().unwrap());
        assert_eq!(settled, [false], "{steps:?}");
    }
}
