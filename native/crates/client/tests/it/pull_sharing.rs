//! Where a pull request call goes, against what the web app's own router did on the same machines
//! (`tests/upstream/pull_routing.mjs`): the same calls, to the same machines, with the same inputs,
//! given the same answers.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use serde_json::Value;
use talia_native_client::client::{Call, NOT_REACHED};
use talia_native_client::pull_sharing::route::{self, Heard, Machines, Memory, Said, question};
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
            connection_key: connection_key(id, url).expect("an address"),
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
        permission_of(&self.trusted.borrow(), machine, url)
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
