//! The work items of projects on Azure DevOps, as `tests/upstream/azure.mjs`
//! recorded them from upstream: each step must answer the same bytes, having
//! run `az` as upstream runs it, with the same request bodies.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_issues::{Call, Failure, IssueService, Output, Tools, azure_issues};
use talia_prims::ManualClock;

use crate::gitlab::{answer, projects, written};

/// `az` as it was recorded: each call gets the reply upstream's got.
struct Recorded {
    steps: Value,
    missing: AtomicBool,
    calls: Mutex<Vec<String>>,
}

/// What a run is told apart by.
fn request(args: &Value, stdin: &Value, body: &Value, cwd: &Value) -> String {
    json!([args, stdin, body, cwd]).to_string()
}

fn recorded_request(call: &Value) -> String {
    request(&call["args"], &call["stdin"], &call["body"], &call["cwd"])
}

#[async_trait]
impl Tools for Recorded {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        assert_eq!(call.program, "az");
        assert!(call.env.is_empty());
        if self.missing.load(Ordering::Relaxed) {
            return Err(Failure::Missing);
        }
        // The body's file has a new name each time.
        let (mut args, mut body) = (call.args.clone(), Value::Null);
        if let Some(at) = args.iter().position(|arg| arg == "--in-file") {
            let written = std::fs::read_to_string(&args[at + 1]).unwrap();
            body = serde_json::from_str(&written).unwrap();
            "<body>".clone_into(&mut args[at + 1]);
        }
        let cwd = call.cwd.rsplit('/').next().unwrap();
        let seen = request(&json!(args), &json!(call.stdin), &body, &json!(cwd));
        self.calls.lock().unwrap().push(seen.clone());
        let steps = self.steps.as_array().unwrap().iter();
        let reply = steps
            .flat_map(|step| step["calls"].as_array().unwrap())
            .find(|each| recorded_request(each) == seen)
            .map(|each| &each["reply"]);
        let Some(reply) = reply else {
            return Err(Failure::Broken);
        };
        let text = |key: &str| reply[key].as_str().unwrap().to_owned();
        match reply["code"] == 0 {
            true => Ok(Output {
                stdout: text("stdout"),
                truncated: false,
            }),
            false => Err(Failure::Exit {
                stderr: text("stderr"),
            }),
        }
    }

    fn env(&self, _name: &str) -> Option<String> {
        None
    }
}

fn recorded() -> (Value, Arc<Recorded>) {
    let recorded: Value =
        serde_json::from_str(include_str!("../upstream/expected/azure.json")).unwrap();
    let tools = Arc::new(Recorded {
        steps: recorded["steps"].clone(),
        missing: AtomicBool::new(false),
        calls: Mutex::default(),
    });
    (recorded, tools)
}

#[tokio::test]
async fn a_project_s_finished_states_are_kept_for_ten_minutes() {
    let (recorded, tools) = recorded();
    let clock = Arc::new(ManualClock::at(1_800_000_000_000));
    let tracker = azure_issues(tools.clone(), clock.clone());
    let service = IssueService::new(Arc::new(projects(&recorded)), vec![tracker], clock.clone());
    // How often the types were read by a listing made `after` seconds more.
    let types_read = async |after| {
        clock.advance(Duration::from_secs(after)).await;
        let listing = json!({ "projectId": "p1", "state": "open", "query": "none" });
        let listed = answer(&service, "list", listing).await;
        assert_eq!(listed["ok"]["errors"], json!([]), "{listed}");
        let calls = std::mem::take(&mut *tools.calls.lock().unwrap());
        let of_types = calls
            .iter()
            .filter(|call| call.contains("\"workitemtypes\""));
        of_types.count()
    };
    assert_eq!(types_read(0).await, 1);
    assert_eq!(types_read(9 * 60).await, 0);
    assert_eq!(types_read(61).await, 1);
}

#[tokio::test]
async fn each_step_on_azure_devops_answers_and_runs_az_as_upstream() -> Result<()> {
    let (recorded, tools) = recorded();
    let clock = Arc::new(ManualClock::at(1_800_000_000_000));
    let tracker = azure_issues(tools.clone(), clock.clone());
    let service = IssueService::new(Arc::new(projects(&recorded)), vec![tracker], clock);
    let mut wrong = Vec::new();
    for (index, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        tools
            .missing
            .store(step["missing"] == true, Ordering::Relaxed);
        let said = match method {
            "resolveUrl" => {
                let url = step["input"]["url"].as_str().unwrap();
                match service.resolve_url(url, None).await {
                    Ok(value) => json!({ "ok": value }),
                    Err(error) => json!({ "error": error.to_value() }),
                }
            }
            _ => answer(&service, method, step["input"].clone()).await,
        };
        let (said, meant) = (written(said), written(step["answer"].clone()));
        if said != meant {
            wrong.push(format!(
                "step {index} {method}\n  talia    {said}\n  upstream {meant}"
            ));
        }
        let mut made = std::mem::take(&mut *tools.calls.lock().unwrap());
        let calls = step["calls"].as_array().unwrap().iter();
        let mut meant: Vec<String> = calls.map(recorded_request).collect();
        made.sort();
        meant.sort();
        // Of the reads side by side, how many start before one has failed is
        // a matter of timing.
        let same = match step["answer"]["error"].is_object() {
            true => made.iter().all(|call| meant.contains(call)),
            false => made == meant,
        };
        if !same {
            let extra: Vec<_> = made.iter().filter(|call| !meant.contains(call)).collect();
            let lacking: Vec<_> = meant.iter().filter(|call| !made.contains(call)).collect();
            wrong.push(format!(
                "step {index} {method} ran\n  talia    {extra:#?}\n  upstream {lacking:#?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
