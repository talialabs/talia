//! The issues of projects on GitLab, as `tests/upstream/gitlab.mjs` recorded
//! them from upstream: each step must answer the same bytes, having run `glab`
//! as upstream runs it, the login of the default host withheld from others.
//! Then the server's own runner of such programs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_issues::{Call, Failure, IssueService, Output, Processes, Tools, host_trackers};
use talia_prims::ManualClock;

use crate::projects::Projects;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/gitlab.json")).unwrap()
}

/// `glab` as it was recorded: each call gets the reply upstream's got.
struct Recorded {
    steps: Value,
    token: String,
    missing: AtomicBool,
    calls: Mutex<Vec<String>>,
}

/// What a run is told apart by, and what the script recorded of it.
fn request(args: &Value, stdin: &Value, cwd: &Value, env: &Value) -> String {
    json!([args, stdin, cwd, env]).to_string()
}

#[async_trait]
impl Tools for Recorded {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        assert_eq!(call.program, "glab");
        if self.missing.load(Ordering::Relaxed) {
            return Err(Failure::Missing);
        }
        let set = |name: &str| {
            let mut given = call.env.iter();
            let given = given.find(|(found, _)| *found == name);
            given.map(|(_, value)| value.clone())
        };
        let env = json!({
            "GITLAB_HOST": set("GITLAB_HOST"),
            "GITLAB_TOKEN": set("GITLAB_TOKEN").or_else(|| self.env("GITLAB_TOKEN")),
        });
        let cwd = call.cwd.rsplit('/').next().unwrap();
        let seen = request(&json!(call.args), &json!(call.stdin), &json!(cwd), &env);
        self.calls.lock().unwrap().push(seen.clone());
        let steps = self.steps.as_array().unwrap().iter();
        let reply = steps
            .flat_map(|step| step["calls"].as_array().unwrap())
            .find(|each| request(&each["args"], &each["stdin"], &each["cwd"], &each["env"]) == seen)
            .map(|each| &each["reply"]);
        let Some(reply) = reply else {
            return Err(Failure::Broken);
        };
        if reply["big"] == true {
            return Ok(Output {
                stdout: String::new(),
                truncated: true,
            });
        }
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

    fn env(&self, name: &str) -> Option<String> {
        (name == "GITLAB_TOKEN").then(|| self.token.clone())
    }
}

pub(crate) fn projects(recorded: &Value) -> Projects {
    let listed = recorded["projects"].as_array().unwrap().iter();
    let listed = listed.map(|project| {
        let id = project["id"].as_str().unwrap();
        let shell = json!({
            "id": id,
            "title": format!("Project {id}"),
            "workspaceRoot": format!("/work/{id}"),
            "repositoryIdentity": project["repositoryIdentity"],
            "defaultModelSelection": null,
            "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        serde_json::from_value(shell).unwrap()
    });
    Projects {
        listed: listed.collect(),
        looked_up: Vec::new(),
    }
}

pub(crate) async fn answer(service: &IssueService, method: &str, input: Value) -> Value {
    macro_rules! call {
        ($name:ident) => {
            service
                .$name(serde_json::from_value(input).unwrap())
                .await
                .map_err(|error| error.to_value())
        };
        ($name:ident, nothing) => {
            call!($name).map(|_| Value::Null)
        };
    }
    let answer: Result<Value, Value> = match method {
        "list" => call!(list),
        "detail" => call!(detail),
        "comments" => call!(comments),
        "summaries" => call!(summaries),
        "templates" => call!(templates),
        "candidates" => call!(candidates),
        "create" => call!(create),
        "comment" => call!(comment, nothing),
        "update" => call!(update, nothing),
        "setState" => call!(set_state, nothing),
        "react" => call!(react, nothing),
        "projectScope" => {
            let select = &input[1];
            let (scope, key) = (select["scope"].as_str(), select["key"].as_str());
            let asked = service.project_scope(input[0].as_str().unwrap(), scope, key);
            asked.await.map_err(|error| error.to_value())
        }
        "resolveUrl" => {
            let asked = service.resolve_url(input[0].as_str().unwrap(), input[1].as_str());
            asked.await.map_err(|error| error.to_value())
        }
        "linkMetadata" => {
            let of = &input[0];
            let text = |name: &str| of[name].as_str().unwrap();
            let (project, tracker) = (text("projectId"), text("tracker"));
            let asked =
                service.link_metadata(project, tracker, text("host"), text("scope"), text("key"));
            asked.await.map_err(|error| error.to_value())
        }
        other => panic!("no such call: {other}"),
    };
    match answer {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error }),
    }
}

/// Upstream fills `nextCursors` as the scopes answer.
pub(crate) fn written(mut answer: Value) -> String {
    let cursors = answer.pointer_mut("/ok/nextCursors");
    if let Some(cursors) = cursors.and_then(Value::as_object_mut) {
        cursors.sort_keys();
    }
    talia_json::stringify(&answer)
}

#[tokio::test]
async fn each_step_on_gitlab_answers_and_runs_glab_as_upstream() -> Result<()> {
    let recorded = recorded();
    let tools = Arc::new(Recorded {
        steps: recorded["steps"].clone(),
        token: recorded["token"].as_str().unwrap().to_owned(),
        missing: AtomicBool::new(false),
        calls: Mutex::default(),
    });
    let service = IssueService::new(
        Arc::new(projects(&recorded)),
        host_trackers(&(tools.clone() as Arc<dyn Tools>)),
        Arc::new(ManualClock::at(1_800_000_000_000)),
    );
    let mut wrong = Vec::new();
    for (index, step) in recorded["steps"].as_array().unwrap().iter().enumerate() {
        let method = step["method"].as_str().unwrap();
        tools
            .missing
            .store(step["missing"] == true, Ordering::Relaxed);
        let said = answer(&service, method, step["input"].clone()).await;
        let (said, meant) = (written(said), written(step["answer"].clone()));
        if said != meant {
            wrong.push(format!(
                "step {index} {method}\n  talia    {said}\n  upstream {meant}"
            ));
        }
        let mut made = std::mem::take(&mut *tools.calls.lock().unwrap());
        let mut meant: Vec<String> = step["calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|each| request(&each["args"], &each["stdin"], &each["cwd"], &each["env"]))
            .collect();
        made.sort();
        meant.sort();
        // Of the reads side by side, how many start before one has failed is
        // a matter of timing.
        let same = match step["answer"]["error"].is_object() {
            true => {
                made.iter().all(|call| meant.contains(call)) && made.is_empty() == meant.is_empty()
            }
            false => made == meant,
        };
        if !same {
            let made: Vec<_> = made.iter().filter(|call| !meant.contains(call)).collect();
            let meant: Vec<_> = meant.iter().filter(|call| !made.contains(call)).collect();
            wrong.push(format!(
                "step {index} {method} ran\n  talia    {made:#?}\n  upstream {meant:#?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // What another host is run with holds no login of the default one.
    let token = recorded["token"].as_str().unwrap();
    let steps = recorded["steps"].as_array().unwrap().iter();
    let elsewhere: Vec<_> = steps
        .flat_map(|step| step["calls"].as_array().unwrap())
        .filter(|call| call["env"]["GITLAB_HOST"] != "gitlab.com")
        .collect();
    assert!(!elsewhere.is_empty());
    assert!(
        elsewhere
            .iter()
            .all(|call| call["env"]["GITLAB_TOKEN"] != token)
    );
    Ok(())
}

fn shell(script: &str) -> Call {
    Call {
        program: "sh",
        args: vec!["-c".into(), script.into()],
        cwd: "/".into(),
        env: vec![("TALIA_GIVEN", "given".into())],
        stdin: Some("sent".into()),
        timeout: Duration::from_secs(60),
        max_output: 12,
    }
}

#[tokio::test]
async fn a_tool_gets_its_input_and_its_output_is_cut() {
    let ran = Processes.run(shell("cat; echo \" $TALIA_GIVEN\"")).await;
    let ran = ran.ok().unwrap();
    assert_eq!(
        (ran.stdout.as_str(), ran.truncated),
        ("sent given\n", false)
    );
    let ran = Processes.run(shell("echo 0123456789abcdef")).await;
    let ran = ran.ok().unwrap();
    assert_eq!((ran.stdout.as_str(), ran.truncated), ("0123456789ab", true));
    let failed = Processes.run(shell("echo why >&2; exit 3")).await;
    assert!(matches!(failed, Err(Failure::Exit { stderr }) if stderr == "why\n"));
    let missing = Processes
        .run(Call {
            program: "talia-no-such-tool",
            ..shell("")
        })
        .await;
    assert!(matches!(missing, Err(Failure::Missing)));
}
