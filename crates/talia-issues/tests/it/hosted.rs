//! The issues of projects on `GitCafe` and TanStack Source, as
//! `tests/upstream/hosted.mjs` recorded them from upstream: each step must
//! answer the same bytes, having sent the requests upstream sent, with the same
//! tokens, and run the CLIs as upstream ran them. Two differences are meant:
//! `cafe` is run without an inherited `CAFE_TOKEN`, and a moved issue keeps the
//! key and address that were asked for.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::SecretReference;
use talia_issues::{
    Call, Failure, HostSettings, Http, HttpRequest, HttpResponse, IssueService, Output, Tools,
    Unreachable, hosted_trackers,
};
use talia_kernel::SecretReader;
use talia_prims::ManualClock;
use talia_provider::Secret;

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
        let mut env: serde_json::Map<String, Value> = call
            .env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), json!(value)))
            .collect();
        // Upstream lets `cafe` inherit it, and hand it to the other host.
        if call.program == "cafe" {
            assert_eq!(env.shift_remove("CAFE_TOKEN"), Some(json!("")));
        }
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
    let mut moved = Vec::new();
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
        let mut meant = step["answer"].clone();
        if method == "detail" && keep_what_was_asked(&step["input"], &mut meant) {
            moved.push(index);
        }
        let (said, meant) = (written(said), written(meant));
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
    assert_eq!(moved.len(), 1, "one recorded issue has moved");
    Ok(())
}

/// Upstream answers a moved issue with its new number under the repository that
/// was asked, which names another issue there. Here the answer keeps what was
/// asked; whether `answer` was such a one.
fn keep_what_was_asked(asked: &Value, answer: &mut Value) -> bool {
    let (Some(key), Some(issue)) = (asked["key"].as_str(), answer.get_mut("ok")) else {
        return false;
    };
    let Some(new) = issue["key"].as_str().filter(|new| *new != key) else {
        return false;
    };
    let url = issue["url"].as_str().unwrap().strip_suffix(new).unwrap();
    issue["url"] = json!(format!("{url}{key}"));
    issue["displayKey"] = json!(format!("#{key}"));
    issue["key"] = json!(key);
    true
}

#[tokio::test]
async fn a_write_on_a_moved_issue_goes_to_the_number_that_was_asked() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let moved = recorded["steps"].as_array().unwrap().iter().find(|step| {
        step["method"] == "detail"
            && keep_what_was_asked(&step["input"], &mut step["answer"].clone())
    });
    let step = moved.unwrap();
    let at = Arc::new(Step {
        recorded: step.clone(),
        asked: Mutex::default(),
        ran: Mutex::default(),
    });
    let service = service(&at, &recorded)?;
    let read = answer(&service, "detail", step["input"].clone()).await;
    let issue = &read["ok"];
    assert_eq!(issue["title"], "Issue 7", "the moved issue is read");
    let comment = json!({
        "projectId": issue["projectId"], "tracker": issue["tracker"], "host": issue["host"],
        "scope": issue["scope"], "key": issue["key"], "body": "Said",
    });
    at.asked.lock().unwrap().clear();
    answer(&service, "comment", comment).await;
    let asked = at.asked.lock().unwrap();
    let wrote = "POST https://source.tanstack.com/api/v1/repos/acme/app/issues/9/comments ";
    assert!(
        asked.iter().any(|line| line.starts_with(wrote)),
        "{asked:?}"
    );
    Ok(())
}

fn service<T: Http + Tools + HostSettings>(at: &Arc<T>, recorded: &Value) -> Result<IssueService> {
    let clock = Arc::new(ManualClock::at(1_800_000_000_000));
    let cwd = "/work/server".to_owned();
    let trackers = hosted_trackers(at.clone(), at.clone(), at.clone(), clock.clone(), cwd);
    Ok(IssueService::new(
        Arc::new(projects(recorded)?),
        trackers,
        clock,
    ))
}

/// Hosts, CLIs and Settings for what upstream's recording does not have.
struct Made {
    /// `sourceControlHosts.tanstack-source`.
    settings: Value,
    /// What TanStack Source answers to a method.
    reply: fn(&str) -> (u16, String),
    /// Whether the CLI says nothing until it is given up on.
    hangs: bool,
    asked: Mutex<Vec<String>>,
    ran: Mutex<Vec<String>>,
}

impl Made {
    fn new(settings: Value, reply: fn(&str) -> (u16, String)) -> Self {
        Self {
            settings,
            reply,
            hangs: false,
            asked: Mutex::default(),
            ran: Mutex::default(),
        }
    }
}

fn empty(_: &str) -> (u16, String) {
    (200, r#"{"items":[],"next":null}"#.to_owned())
}

#[async_trait]
impl Http for Made {
    async fn send(&self, sent: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let line = format!("{} {}", sent.method, sent.url);
        self.asked.lock().unwrap().push(line);
        let (status, body) = (self.reply)(sent.method);
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

#[async_trait]
impl Tools for Made {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        self.ran.lock().unwrap().push(call.args.join(" "));
        // Whoever asks meanwhile has to wait.
        tokio::task::yield_now().await;
        if self.hangs {
            return Err(Failure::TimedOut);
        }
        let stdout = match call.program {
            "cafe" => "password=made-token\n",
            _ => "made-token\n",
        };
        Ok(Output {
            stdout: stdout.to_owned(),
            truncated: false,
        })
    }

    fn env(&self, _: &str) -> Option<String> {
        None
    }
}

impl HostSettings for Made {
    fn host(&self, kind: &str) -> (Value, Value) {
        let saved = match kind {
            "tanstack-source" => self.settings.clone(),
            _ => Value::Null,
        };
        (saved, Value::Null)
    }
}

#[tokio::test]
async fn a_host_in_settings_is_found_however_its_name_is_written() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let list = json!({ "projectId": "src", "state": "open" });
    let off = json!({ "hosts": { "Source.TanStack.com": { "enabled": false } } });
    let at = Arc::new(Made::new(off, empty));
    let said = answer(&service(&at, &recorded)?, "list", list.clone()).await;
    assert!(said.to_string().contains("is turned off"), "{said}");
    assert!(at.ran.lock().unwrap().is_empty() && at.asked.lock().unwrap().is_empty());

    let chosen = json!({ "hosts": { " SOURCE.tanstack.com": { "account": " work " } } });
    let at = Arc::new(Made::new(chosen, empty));
    answer(&service(&at, &recorded)?, "list", list).await;
    let ran = at.ran.lock().unwrap();
    assert_eq!(
        *ran,
        ["auth token --hostname source.tanstack.com --user work"]
    );
    Ok(())
}

#[tokio::test]
async fn a_token_the_host_repeats_across_the_cut_is_not_shown_in_part() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let refused = |_: &str| {
        let error = format!("{}made-token", "x".repeat(295));
        (403, json!({ "error": error }).to_string())
    };
    let at = Arc::new(Made::new(Value::Null, refused));
    let list = json!({ "projectId": "src", "state": "open" });
    let said = answer(&service(&at, &recorded)?, "list", list)
        .await
        .to_string();
    assert!(said.contains("x[reda"), "{said}");
    assert!(!said.contains("made"), "{said}");
    Ok(())
}

#[tokio::test]
async fn a_gitcafe_scope_cannot_leave_its_repository() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let at = Arc::new(Made::new(Value::Null, empty));
    let service = service(&at, &recorded)?;
    for scope in ["../..", "../auth", "acme/."] {
        let detail = json!({
            "projectId": "cafe", "tracker": "gitcafe", "host": "git.cafe",
            "scope": scope, "key": "7",
        });
        let said = answer(&service, "detail", detail).await;
        assert!(said["error"].is_object(), "{said}");
    }
    assert_eq!(*at.asked.lock().unwrap(), Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn an_issue_filed_without_its_labels_is_named_in_the_error() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    for (reply, labels, assignees, meant) in [
        (
            (|method: &str| match method {
                "POST" => (201, r#"{"number":41}"#.to_owned()),
                _ => (403, r#"{"error":"Not yours."}"#.to_owned()),
            }) as fn(&str) -> (u16, String),
            vec!["bug"],
            vec![],
            "#41 was filed, but its labels were not set: Not yours.",
        ),
        (
            |method| match method {
                "POST" => (201, r#"{"number":41}"#.to_owned()),
                _ => (401, "{}".to_owned()),
            },
            vec![],
            vec!["ada"],
            "#41 was filed, but its assignees were not set: TanStack Source answered HTTP 401.",
        ),
    ] {
        let at = Arc::new(Made::new(Value::Null, reply));
        let issue = json!({
            "projectId": "src", "tracker": "tanstack-source", "host": "source.tanstack.com",
            "scope": "acme/app", "title": "New", "body": "Words",
            "labels": labels, "assignees": assignees,
        });
        let said = answer(&service(&at, &recorded)?, "create", issue).await;
        assert_eq!(said["error"]["detail"], meant, "{said}");
    }
    Ok(())
}

#[tokio::test]
async fn a_cli_that_hangs_is_waited_for_once_by_all_who_ask() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let mut made = Made::new(Value::Null, empty);
    made.hangs = true;
    let at = Arc::new(made);
    let service = service(&at, &recorded)?;
    // An issue and who is signed in are read side by side.
    let detail = json!({
        "projectId": "src", "tracker": "tanstack-source", "host": "source.tanstack.com",
        "scope": "acme/app", "key": "7",
    });
    answer(&service, "detail", detail.clone()).await;
    assert_eq!(at.ran.lock().unwrap().len(), 1);
    // The failure is not kept: who asks later runs the CLI again.
    answer(&service, "detail", detail).await;
    assert_eq!(at.ran.lock().unwrap().len(), 2);
    Ok(())
}

/// A secret provider that holds one token, at `item/token`.
struct Vault;

#[async_trait]
impl SecretReader for Vault {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = |one: &SecretReference| one.reference.as_ref() == "item/token";
        let secret = |one| held(one).then(|| Secret::new("vault-token"));
        references.iter().map(secret).collect()
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

/// A host that refuses, repeating the token it was sent, and Settings that
/// name a secret for it.
struct Saved {
    reference: &'static str,
    sent: Mutex<Vec<String>>,
}

#[async_trait]
impl Http for Saved {
    async fn send(&self, sent: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let authorization = sent.authorization.expose().to_owned();
        let body = json!({ "error": format!("Refused: {authorization}") });
        self.sent.lock().unwrap().push(authorization);
        Ok(HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: body.to_string().into_bytes(),
        })
    }
}

#[async_trait]
impl Tools for Saved {
    async fn run(&self, call: Call) -> Result<Output, Failure> {
        panic!("{} is not run for a saved token", call.program)
    }

    fn env(&self, _: &str) -> Option<String> {
        Some("from-the-environment".to_owned())
    }
}

impl HostSettings for Saved {
    fn host(&self, kind: &str) -> (Value, Value) {
        let token = json!({ "provider": "vault", "reference": self.reference });
        let saved = match kind {
            "tanstack-source" => json!({ "tokens": { "source.tanstack.com": token } }),
            _ => Value::Null,
        };
        (saved, json!({ "vault": { "label": "The vault" } }))
    }

    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        Some(Arc::new(Vault))
    }
}

#[tokio::test]
async fn a_saved_token_that_names_a_secret_is_read_and_stays_out_of_errors() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    // The list says why a project could not be read.
    let asked = json!({ "projectId": "src", "state": "open" });
    for (reference, sent, message) in [
        (
            "item/token",
            Some("Bearer vault-token"),
            "Refused: Bearer [redacted]",
        ),
        (
            "item/gone",
            None,
            "Could not read the credential from the secret provider \"The vault\".",
        ),
    ] {
        let at = Arc::new(Saved {
            reference,
            sent: Mutex::default(),
        });
        let clock = Arc::new(ManualClock::at(1_800_000_000_000));
        let cwd = "/work/server".to_owned();
        let trackers = hosted_trackers(at.clone(), at.clone(), at.clone(), clock.clone(), cwd);
        let service = IssueService::new(Arc::new(projects(&recorded)?), trackers, clock);
        let said = answer(&service, "list", asked.clone()).await.to_string();
        assert!(said.contains(&message.replace('"', "\\\"")), "{said}");
        assert!(!said.contains("vault-token"), "{said}");
        let made = at.sent.lock().unwrap();
        assert_eq!(made.first().map(String::as_str), sent);
    }
    Ok(())
}

#[tokio::test]
async fn a_moved_gitcafe_issue_keeps_the_key_that_was_asked() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/expected/hosted.json"))?;
    let moved = |_: &str| {
        let issue = json!({
            "number": 9, "title": "Moved", "description": null, "stateType": "started",
            "author": { "kind": "unavailable", "actorId": "x" },
            "createdAt": "2026-03-01T01:00:00Z", "updatedAt": "2026-03-01T01:00:00Z",
            "closedAt": null, "labels": [], "assignees": [],
        });
        (200, issue.to_string())
    };
    let at = Arc::new(Made::new(Value::Null, moved));
    let detail = json!({
        "projectId": "cafe", "tracker": "gitcafe", "host": "git.cafe",
        "scope": "acme/app", "key": "7",
    });
    let said = answer(&service(&at, &recorded)?, "detail", detail).await;
    assert_eq!(said["ok"]["key"], "7", "{said}");
    assert_eq!(said["ok"]["url"], "https://git.cafe/acme/app/issues/7");
    Ok(())
}
