//! The issues of projects on `GitCafe` and TanStack Source, as
//! `tests/upstream/hosted.mjs` recorded them from upstream: each step must
//! answer the same bytes, having sent the requests upstream sent, with the same
//! tokens, and run the CLIs as upstream ran them.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_issues::{
    Call, Failure, HostSettings, Http, HttpRequest, HttpResponse, IssueService, Output, Tools,
    Unreachable, hosted_trackers,
};
use talia_prims::ManualClock;

use crate::gitlab::{answer, written};
use crate::projects::Projects;

/// One recorded step, standing for the hosts, the CLIs and Settings.
struct Step {
    recorded: Value,
    asked: Mutex<Vec<String>>,
    ran: Mutex<Vec<String>>,
}

/// A request as one line. The order of the fields of a body does not matter to
/// a host.
fn request(method: &str, url: &str, authorization: &str, body: &Value) -> String {
    format!("{method} {url} [{authorization}] {body}")
}

#[async_trait]
impl Http for Step {
    async fn send(&self, sent: HttpRequest) -> Result<HttpResponse, Unreachable> {
        assert!(!sent.follow, "redirects are chosen here");
        assert_eq!(sent.agent, Some("talia"));
        let body = sent.body.clone().unwrap_or(Value::Null);
        let authorization = sent.authorization.expose();
        let line = request(sent.method, &sent.url, authorization, &body);
        self.asked.lock().unwrap().push(line);
        // No host answers at once: the requests side by side are all sent
        // before the first answer is read.
        tokio::task::yield_now().await;
        let mut known = self.recorded["asked"].as_array().into_iter().flatten();
        let reply = known
            .find(|one| one["method"] == sent.method && one["url"] == sent.url.as_str())
            .map(|one| &one["reply"])
            .ok_or(Unreachable)?;
        let headers = reply["headers"].as_object().into_iter().flatten();
        Ok(HttpResponse {
            status: u16::try_from(reply["status"].as_u64().unwrap()).unwrap(),
            headers: headers
                .map(|(name, value)| (name.clone(), value.as_str().unwrap().to_owned()))
                .collect(),
            body: reply["body"].as_str().unwrap().as_bytes().to_vec(),
        })
    }
}

#[async_trait]
impl Tools for Step {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        let env: serde_json::Map<String, Value> = call
            .env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect();
        let line = json!([call.program, call.args, env, call.stdin]).to_string();
        self.ran.lock().unwrap().push(line);
        assert_eq!(call.cwd, "/work/server");
        let mut known = self.recorded["ran"].as_array().into_iter().flatten();
        let reply = known
            .find(|one| one["program"] == call.program && one["args"] == json!(call.args))
            .map(|one| &one["reply"])
            .ok_or(Failure::Missing)?;
        if reply["missing"] == true {
            return Err(Failure::Missing);
        }
        if !reply["exit"].is_null() {
            return Err(Failure::Exit {
                stderr: String::new(),
            });
        }
        if reply["late"] == true {
            return Err(Failure::TimedOut);
        }
        if reply["broken"] == true {
            return Err(Failure::Broken);
        }
        Ok(Output {
            stdout: reply["stdout"].as_str().unwrap().to_owned(),
            truncated: false,
        })
    }

    fn env(&self, name: &str) -> Option<String> {
        self.recorded["env"][name].as_str().map(str::to_owned)
    }
}

impl HostSettings for Step {
    fn host(&self, kind: &str) -> (Value, Value) {
        let settings = &self.recorded["settings"];
        (
            settings["sourceControlHosts"][kind].clone(),
            settings["secretProviders"].clone(),
        )
    }
}

fn projects(recorded: &Value) -> Result<Projects> {
    let mut listed = Vec::new();
    for shell in recorded["projects"].as_array().unwrap() {
        listed.push(serde_json::from_value(shell.clone())?);
    }
    Ok(Projects {
        listed,
        looked_up: Vec::new(),
    })
}

fn sorted(lines: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut lines: Vec<String> = lines.into_iter().collect();
    lines.sort();
    lines
}

#[tokio::test]
async fn each_step_on_gitcafe_and_tanstack_source_answers_and_asks_as_upstream() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let mut wrong = Vec::new();
    for (index, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        let at = Arc::new(Step {
            recorded: step.clone(),
            asked: Mutex::default(),
            ran: Mutex::default(),
        });
        // Where upstream says when to try again, its clock is this one.
        let retry = step["answer"]["error"]["retryAt"].as_i64();
        let clock = Arc::new(ManualClock::at(
            retry.map_or(1_800_000_000_000, |retry| retry - 30_000),
        ));
        let trackers = hosted_trackers(
            at.clone(),
            at.clone(),
            at.clone(),
            clock.clone(),
            "/work/server".to_owned(),
        );
        let service = IssueService::new(Arc::new(projects(&recorded)?), trackers, clock);
        let said = answer(&service, method, step["input"].clone()).await;
        let (said, meant) = (written(said), written(step["answer"].clone()));
        if said != meant {
            wrong.push(format!(
                "step {index} {method}\n  talia    {said}\n  upstream {meant}"
            ));
        }
        let asked = step["asked"].as_array().unwrap().iter().map(|one| {
            request(
                one["method"].as_str().unwrap(),
                one["url"].as_str().unwrap(),
                one["authorization"].as_str().unwrap(),
                &one["body"],
            )
        });
        let ran =
            step["ran"].as_array().unwrap().iter().map(|one| {
                json!([one["program"], one["args"], one["env"], one["stdin"]]).to_string()
            });
        let made = sorted(std::mem::take(&mut *at.asked.lock().unwrap()));
        let asked = sorted(asked);
        // Of the reads side by side, how many start before one has failed is a
        // matter of timing. What is written is not.
        let failed = step["answer"]["error"].is_object();
        if made != asked && !(failed && made.iter().all(|one| one.starts_with("GET "))) {
            wrong.push(format!(
                "step {index} {method} asked\n  talia    {made:#?}\n  upstream {asked:#?}"
            ));
        }
        let made = sorted(std::mem::take(&mut *at.ran.lock().unwrap()));
        let ran = sorted(ran);
        if made != ran {
            wrong.push(format!(
                "step {index} {method} ran\n  talia    {made:#?}\n  upstream {ran:#?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
