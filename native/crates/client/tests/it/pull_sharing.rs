//! Where a pull request call goes, against what the web app's own router did on the same machines
//! (`tests/upstream/pull_routing.mjs`): the same calls, to the same machines, with the same inputs,
//! given the same answers.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::client::{Call, NOT_REACHED};
use talia_native_client::pull_sharing::route::{
    self, Heard, Machines, Memory, Said, Say, question,
};
use talia_native_client::pull_sharing::{
    Permission, Trusted, connection_key, is_local, permission_of,
};
use talia_native_client::rpc::Refusal;

/// The machines of a story, answering each question with what the web app's router was told.
struct Replay {
    machines: Vec<Value>,
    trusted: RefCell<Vec<Trusted>>,
    /// The calls the web app made for this step that are still to come.
    waiting: RefCell<Vec<Value>>,
    made: RefCell<Vec<(String, String, Value)>>,
}

fn text(of: &Value) -> &str {
    of.as_str().expect("a text")
}

fn permission(of: &Value) -> Permission {
    serde_json::from_value(of.clone()).expect("a permission")
}

impl Replay {
    fn machine(&self, id: &str) -> &Value {
        let found = self.machines.iter().find(|one| one["id"] == id);
        found.expect("a machine of the story")
    }

    /// Keeps a permission as the app does: by the address it was given for.
    fn trust(&self, id: &str, url: &str, permission: Permission) {
        let mut trusted = self.trusted.borrow_mut();
        trusted.retain(|one| one.environment_id != id);
        trusted.push(Trusted {
            environment_id: id.to_owned(),
            connection_key: connection_key(id, &[url.to_owned()]).expect("an address"),
            permission,
        });
    }

    fn change(&self, permissions: &Value) {
        for (id, next) in permissions.as_object().expect("permissions") {
            let url = text(&self.machine(id)["url"]).to_owned();
            self.trust(id, &url, permission(next));
        }
    }
}

impl Machines for Replay {
    fn known(&self) -> Vec<String> {
        self.machines
            .iter()
            .map(|one| text(&one["id"]).to_owned())
            .collect()
    }

    fn permission(&self, machine: &str) -> Permission {
        let url = text(&self.machine(machine)["url"]);
        permission_of(&self.trusted.borrow(), machine, &[url.to_owned()])
    }

    fn connected(&self, machine: &str) -> bool {
        self.machine(machine)["connected"] == true
    }

    fn local(&self, machine: &str) -> bool {
        is_local(text(&self.machine(machine)["url"]))
    }

    fn checks(&self, machine: &str) -> bool {
        self.machine(machine)["checks"] == true
    }

    // A recorded story takes no time.
    fn now(&self) -> i64 {
        0
    }

    fn ask(&self, machine: &str, call: Call) -> Heard {
        let (say, heard) = question();
        let mut waiting = self.waiting.borrow_mut();
        self.made.borrow_mut().push((
            machine.to_owned(),
            call.method.to_owned(),
            call.payload.clone(),
        ));
        let at = waiting.iter().position(|one| {
            one["machine"] == machine
                && one["method"] == call.method
                && one["input"] == call.payload
        });
        let Some(at) = at else {
            drop(say);
            return heard;
        };
        let told = waiting.remove(at);
        if told["then"]["permission"].is_object() {
            self.change(&told["then"]["permission"]);
        }
        let refused = |fail: &Value| Refusal {
            tag: text(&fail["_tag"]).to_owned(),
            text: fail.to_string(),
        };
        let not_in_time = || Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "It did not answer in time.".to_owned(),
        };
        say.answer(if told["hang"] == true {
            Err(not_in_time())
        } else if told["fail"]["_tag"] == "EnvironmentRpcUnavailableError" {
            Err(route::not_sent())
        } else if told["fail"].is_object() {
            Err(refused(&told["fail"]))
        } else {
            Ok(told["ok"].clone())
        });
        heard
    }
}

/// Every answer is there at once, so one look finishes it.
fn done<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("a question was left unanswered"),
    }
}

/// What the router came to, in the words the web app's is recorded in.
fn came(said: &Said, expected: &Value) -> bool {
    match &said.answer {
        Ok(value) => expected["ok"] == *value && expected.get("ok").is_some(),
        Err(refusal) => {
            let fail = &expected["fail"];
            let tag = text(&fail["_tag"]);
            if tag == "EnvironmentRpcUnavailableError" {
                return refusal.tag == NOT_REACHED;
            }
            let told: Value = serde_json::from_str(&refusal.text).expect("the error's fields");
            refusal.tag == tag && told["operation"] == fail["operation"]
        }
    }
}

/// With its fields in one order: the server reads them by name.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|field| field.0);
            let fields = fields
                .into_iter()
                .map(|(name, value)| (name.clone(), sorted(value)));
            Value::Object(fields.collect())
        }
        Value::Array(items) => items.iter().map(sorted).collect(),
        other => other.clone(),
    }
}

/// The web app asks some machines to forget at once, in no set order, and tells the origin
/// the state it saw without waiting, so that call comes whenever it comes.
fn ordered(calls: &[(String, String, Value)]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut forgetting: Vec<String> = Vec::new();
    let mut told: Vec<String> = Vec::new();
    for (machine, method, input) in calls {
        let line = format!("{machine} {method} {}", sorted(input));
        if method == "pullRequests.reportState" {
            told.push(line);
        } else if method == "pullRequests.invalidate" {
            forgetting.push(line);
        } else {
            forgetting.sort();
            all.append(&mut forgetting);
            all.push(line);
        }
    }
    forgetting.sort();
    all.append(&mut forgetting);
    all.append(&mut told);
    all
}

/// The names of the calls the app sends, as they are written in `Call`.
fn method(name: &str) -> &'static str {
    Box::leak(name.to_owned().into_boxed_str())
}

#[test]
fn every_call_goes_where_the_web_app_sends_it() {
    let stories: Value =
        serde_json::from_str(include_str!("../upstream/expected/pull_routing.json"))
            .expect("the answers");
    let stories = stories.as_array().expect("stories");
    assert!(stories.len() > 30);
    for story in stories {
        let name = text(&story["name"]);
        let machines = story["machines"].as_array().expect("machines").clone();
        let replay = Rc::new(Replay {
            machines: machines.clone(),
            trusted: RefCell::default(),
            waiting: RefCell::default(),
            made: RefCell::default(),
        });
        for machine in &machines {
            let url = machine.get("movedFrom").unwrap_or(&machine["url"]);
            replay.trust(
                text(&machine["id"]),
                text(url),
                permission(&machine["permission"]),
            );
        }
        let memory = Rc::new(RefCell::new(Memory::default()));
        for (at, step) in story["steps"].as_array().expect("steps").iter().enumerate() {
            if step["set"].is_object() {
                replay.change(&step["set"]);
            }
            let calls = step["calls"].as_array().expect("calls");
            *replay.waiting.borrow_mut() = calls.clone();
            replay.made.borrow_mut().clear();
            let name_of = method(text(&step["method"]));
            let call = Call::read(name_of, step["input"].clone());
            let said = done(route::send(
                Rc::clone(&replay) as Rc<dyn Machines>,
                Rc::clone(&memory),
                text(&step["origin"]).to_owned(),
                call,
            ));
            let expected: Vec<_> = calls
                .iter()
                .map(|one| {
                    (
                        text(&one["machine"]).to_owned(),
                        text(&one["method"]).to_owned(),
                        one["input"].clone(),
                    )
                })
                .collect();
            let step_name = format!("{name}, step {at}: {}", text(&step["method"]));
            assert_eq!(
                ordered(&replay.made.borrow()),
                ordered(&expected),
                "{step_name}"
            );
            assert!(
                came(&said, &step["result"]),
                "{step_name}: {:?}",
                said.answer
            );
        }
    }
}

#[test]
fn a_call_that_names_no_pull_request_stays() {
    assert!(route::routed("pullRequests.comment"));
    assert!(!route::routed("pullRequests.list"));
    assert!(!route::routed("pullRequests.reviewGuide"));
    assert!(!route::routed("vcs.status"));
}

/// Two machines that may both change things, on a clock the test moves. "far" runs on this
/// computer, so a change is offered to it first.
#[derive(Default)]
struct Slow {
    now: Cell<i64>,
    asked: RefCell<Vec<(String, Call, Say)>>,
}

impl Machines for Slow {
    fn known(&self) -> Vec<String> {
        vec!["origin".to_owned(), "far".to_owned()]
    }

    fn permission(&self, _: &str) -> Permission {
        Permission::ReadWrite
    }

    fn connected(&self, _: &str) -> bool {
        true
    }

    fn local(&self, machine: &str) -> bool {
        machine == "far"
    }

    fn checks(&self, _: &str) -> bool {
        true
    }

    fn now(&self) -> i64 {
        self.now.get()
    }

    fn ask(&self, machine: &str, call: Call) -> Heard {
        let (say, heard) = question();
        self.asked
            .borrow_mut()
            .push((machine.to_owned(), call, say));
        heard
    }
}

fn comment() -> Call {
    let payload = json!({"projectId": "p", "repository": "a/b", "number": 1, "body": "Once."});
    Call::change("pullRequests.comment", payload)
}

/// Sends `call`, letting `takes` pass before each question is answered. Returns what came of it,
/// and each question as (machine, method, whether it would be asked again after a reconnect).
fn sent_slowly(call: Call, takes: i64) -> (Said, Vec<(String, &'static str, bool)>) {
    let machines = Rc::new(Slow::default());
    machines.now.set(1_000_000);
    let memory = Rc::new(RefCell::new(Memory::default()));
    let mut router = std::pin::pin!(route::send(
        machines.clone(),
        memory,
        "origin".to_owned(),
        call
    ));
    let mut context = Context::from_waker(Waker::noop());
    let mut asked = Vec::new();
    loop {
        if let Poll::Ready(said) = router.as_mut().poll(&mut context) {
            return (said, asked);
        }
        let questions = std::mem::take(&mut *machines.asked.borrow_mut());
        assert!(!questions.is_empty(), "nothing to answer");
        for (machine, call, say) in questions {
            asked.push((machine, call.method, call.asks_again()));
            machines.now.set(machines.now.get() + takes);
            say.answer(Ok(json!({"host": "github.com", "accountId": "account",
                "provider": "github", "projectTitle": "t", "workspaceRoot": "/w"})));
        }
    }
}

fn comments<'a>(asked: &'a [(String, &'static str, bool)]) -> Vec<(&'a str, bool)> {
    { asked.iter() }
        .filter(|one| one.1 == "pullRequests.comment")
        .map(|one| (one.0.as_str(), one.2))
        .collect()
}

#[test]
fn a_change_asks_each_question_once_and_leaves_in_time_or_not_at_all() {
    // In time: one question to each, neither asked again, and one send.
    let (said, asked) = sent_slowly(comment(), 100);
    assert!(said.answer.is_ok(), "{said:?}");
    assert_eq!(comments(&asked), [("far", false)]);
    let probes: Vec<_> = { asked.iter() }
        .filter(|one| one.1.starts_with("pullRequests.routing"))
        .collect();
    assert_eq!(probes.len(), 2, "{asked:?}");
    assert!(probes.iter().all(|one| !one.2), "{probes:?}");

    // The computer slept while the questions were out.
    let (said, asked) = sent_slowly(comment(), 3_600_000);
    let refusal = said.answer.expect_err("nothing sent");
    assert!(refusal.never_sent(), "{refusal:?}");
    assert_eq!(comments(&asked), []);

    // Pressed long before: something else was asked first.
    let (said, asked) = sent_slowly(comment().since(1_000_000 - route::SEND_WITHIN), 100);
    assert!(said.answer.expect_err("nothing sent").never_sent());
    assert_eq!(comments(&asked), []);
}

/// A read waits no longer than the caller gave it, and no longer than the router's own limit.
#[test]
fn a_read_keeps_the_shorter_limit() {
    let payload = json!({"projectId": "p", "repository": "a/b", "number": 1});
    for (caller, sent) in [(15, 15), (120, 30)] {
        let machines = Rc::new(Slow::default());
        let memory = Rc::new(RefCell::new(Memory::default()));
        let call = Call::change("pullRequests.detail", payload.clone())
            .within(Duration::from_secs(caller));
        let mut router = std::pin::pin!(route::send(
            machines.clone(),
            memory,
            "origin".to_owned(),
            call
        ));
        let mut context = Context::from_waker(Waker::noop());
        // The questions, then the read itself.
        let read = loop {
            assert!(router.as_mut().poll(&mut context).is_pending());
            let mut questions = std::mem::take(&mut *machines.asked.borrow_mut());
            let (_, call, say) = questions.pop().expect("a question");
            if call.method == "pullRequests.detail" {
                break call;
            }
            say.answer(Ok(json!({"host": "github.com", "accountId": "account",
                "provider": "github"})));
        };
        assert_eq!(read.waits(), Duration::from_secs(sent));
    }
}
