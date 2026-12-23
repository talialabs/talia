//! Pull requests on TanStack Source: the pages and the answers, against what
//! upstream asked and answered for the same scripted replies
//! (`upstream/tanstack.mjs`). The requests are answered here, in place of the
//! host; no program is run and no host reached.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::{FutureExt, StreamExt};
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{PullRequestCheckout, SettlementPullRequests as _};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{
    Api, BranchLookup, Call, Failure, Http, HttpRequest, HttpResponse, Listing, LoginSettings,
    Logins, Output, Settlement, Summaries, Tools, Unreachable,
};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;
use crate::summary::Folders;

const TOKEN: &str = "test-token";
const HOST: &str = "source.tanstack.com";

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/tanstack.json");
    Ok(serde_json::from_str(text)?)
}

/// `SRC_TOKEN`, or nothing; there is no `src`.
struct Environment(bool);

#[async_trait]
impl Tools for Environment {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        (self.0 && name == "SRC_TOKEN").then(|| TOKEN.to_owned())
    }
}

struct Saved(bool);

impl LoginSettings for Saved {
    fn host(&self, _: &str) -> (Value, Value) {
        let saved = match self.0 {
            true => json!({ "hosts": { HOST: { "enabled": false } } }),
            false => Value::Null,
        };
        (saved, Value::Null)
    }
}

/// A request as it is compared: the method, the address and what was sent.
type Asked = (String, String, Option<Value>);

/// Answers each request with what upstream was answered for it.
struct Replay {
    replies: HashMap<Asked, Value>,
    /// The requests, each with its `Authorization`.
    seen: Mutex<Vec<(Asked, String)>>,
    /// Done once, while the next request is being answered.
    during: Mutex<Option<During>>,
}

type During = Box<dyn FnOnce() + Send>;

#[async_trait]
impl Http for Replay {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let asked = (request.method.to_owned(), request.url, request.body);
        let authorization = request.authorization.expose().to_owned();
        let reply = self.replies.get(&asked).cloned();
        let mut seen = self.seen.lock().map_err(|_| Unreachable)?;
        seen.push((asked, authorization));
        if let Some(during) = self.during.lock().map_err(|_| Unreachable)?.take() {
            during();
        }
        let reply = reply.ok_or(Unreachable)?;
        let headers = reply["headers"].as_object().into_iter().flatten();
        Ok(HttpResponse {
            status: u16::try_from(reply["status"].as_u64().unwrap_or(200)).unwrap_or(200),
            headers: headers
                .filter_map(|(name, value)| Some((name.to_lowercase(), value.as_str()?.to_owned())))
                .collect(),
            body: reply["body"].as_str().unwrap_or_default().into(),
        })
    }
}

fn asked(one: &Value) -> Asked {
    let text = |key: &str| one[key].as_str().unwrap_or_default().to_owned();
    let sent = one.get("sent").cloned();
    (text("method"), text("url"), sent)
}

fn replay(cases: &[Value]) -> Arc<Replay> {
    let all = cases.iter().flat_map(|case| case["asked"].as_array());
    let replies = all
        .flatten()
        .map(|one| (asked(one), one["reply"].clone()))
        .collect();
    Arc::new(Replay {
        replies,
        seen: Mutex::default(),
        during: Mutex::default(),
    })
}

fn listing(fake: &Fake, http: Arc<Replay>, case: &Value) -> anyhow::Result<Arc<Listing>> {
    let project = serde_json::from_value(json!({
        "id": "app",
        "title": "app",
        "workspaceRoot": "/work/app",
        "repositoryIdentity": {
            "canonicalKey": format!("{HOST}/acme/app"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": format!("https://{HOST}/@acme/app.git"),
            },
            "provider": "tanstack-source",
            "owner": "acme",
            "name": "app",
            "displayName": "acme/app",
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))?;
    let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
    let env = [("PATH".into(), "/usr/bin:/bin".into())];
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(GitSettings::new(env.into()), Arc::new(uuids));
    let credentialed = case["credentialed"] != Value::Bool(false);
    let logins = Logins::new(
        Arc::new(Environment(credentialed)),
        Arc::new(Saved(case["turnedOff"] == Value::Bool(true))),
        Arc::new(SystemClock::new()),
        "/work".to_owned(),
    );
    let listing = Listing::new(
        fake.github(),
        git,
        Want::ready(shells),
        Arc::new(SystemClock::new()),
    )
    .with_hosted(Arc::new(Api { http, logins }));
    Ok(Arc::new(listing))
}

const WRITES: [&str; 10] = [
    "comment",
    "replyToThread",
    "setThreadResolution",
    "submitReview",
    "runAction",
    "update",
    "updateComment",
    "requestReviewers",
    "setLabels",
    "setReaction",
];

async fn ask(listing: &Arc<Listing>, method: &str, input: &Value) -> Value {
    let said = match method {
        "list" => listing.list(input).await,
        "detail" => listing.detail(input).await,
        "activity" => listing.activity(input).await,
        "checks" => listing.checks(input).await,
        "preview" => listing.preview(input).await,
        "changeBreakdown" => listing.change_breakdown(input).await,
        "stack" => listing.fresh_stack(input).await,
        "diff" => listing.diff(input).await,
        "diffFileContents" => listing.diff_file_contents(input).await,
        "summary" => match listing.linked_summary(input).await {
            Some(read) => read.map_err(|error| error.wire()),
            None => Err(json!("not this host")),
        },
        "reviewerCandidates" | "labelCandidates" => listing.choices(method, input).await,
        "checkLogs" => match listing.tanstack_check_logs(input).await {
            Some(read) => read,
            None => Err(json!("not this host")),
        },
        "rerunChecks" => match listing.tanstack_rerun_checks(input).await {
            Some(read) => read,
            None => Err(json!("not this host")),
        },
        _ if WRITES.contains(&method) => listing.act(method, input).await.map(|_| Value::Null),
        _ => Err(json!("not a method of this test")),
    };
    match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// What differs from one run to the next.
fn comparable(method: &str, mut answer: Value) -> Value {
    // Why it failed stays in the log.
    if let Some(error) = answer["error"].as_object_mut() {
        error.shift_remove("cause");
    }
    let listed = match method {
        "list" if answer["ok"].is_object() => Some(&mut answer["ok"]),
        "list" => answer["error"].get_mut("listResult"),
        _ => None,
    };
    if let Some(listed) = listed {
        for entry in listed["entries"].as_array_mut().into_iter().flatten() {
            entry["observedAt"] = json!(0);
        }
    }
    if let Some(found) = answer["ok"].as_object_mut()
        && found.contains_key("observedAt")
    {
        found.insert("observedAt".to_owned(), json!(0));
    }
    answer
}

const UNCLEAR: &str = "TanStack Source gave no clear answer. It may have been done; look there \
                       before trying again.";

fn asked_of(case: &Value) -> impl Iterator<Item = &Value> {
    case["asked"].as_array().into_iter().flatten()
}

fn failed_on_the_host(one: &Value) -> bool {
    one["reply"]["status"]
        .as_u64()
        .is_some_and(|status| status >= 500)
}

/// The first place two answers differ.
fn difference(ours: &Value, theirs: &Value) -> String {
    match (ours, theirs) {
        (Value::Object(ours), Value::Object(theirs)) => {
            let keys: BTreeSet<&String> = ours.keys().chain(theirs.keys()).collect();
            let differs = keys
                .into_iter()
                .find(|key| ours.get(*key) != theirs.get(*key));
            differs.map_or_else(String::new, |key| {
                let none = Value::String("(absent)".to_owned());
                let (ours, theirs) = (
                    ours.get(key).unwrap_or(&none),
                    theirs.get(key).unwrap_or(&none),
                );
                format!(".{key}{}", difference(ours, theirs))
            })
        }
        (Value::Array(ours), Value::Array(theirs)) if ours.len() == theirs.len() => {
            let at = ours.iter().zip(theirs).position(|(a, b)| a != b);
            at.map_or_else(String::new, |at| {
                format!("[{at}]{}", difference(&ours[at], &theirs[at]))
            })
        }
        _ => format!(": ours {ours} theirs {theirs}"),
    }
}

#[tokio::test]
async fn the_pages_and_answers_are_upstreams() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let pages = recorded["pages"].as_array().map_or(&[][..], Vec::as_slice);
    // The first ran against one server with one memory, as the paged ones did;
    // each failure and each write had its own.
    let shared = pages
        .iter()
        .position(|case| case["name"] == "a refused token, the list");
    let shared = shared.unwrap_or(pages.len());
    let alone = |key: &str| {
        let cases = recorded[key].as_array().map_or(&[][..], Vec::as_slice);
        cases.iter().map(std::slice::from_ref)
    };
    let groups = std::iter::once(&pages[..shared])
        .chain(pages[shared..].iter().map(std::slice::from_ref))
        .chain(recorded["paged"].as_array().map(Vec::as_slice))
        .chain(alone("answers"))
        .chain(alone("acting"))
        .chain(alone("runs"));

    let fake = Fake::start().await?;
    let mut wrong = Vec::new();
    let without = backwards_taken_out(&recorded)?;
    for group in groups {
        let group = match group[0]["name"] == without["name"] {
            true => std::slice::from_ref(&without),
            false => group,
        };
        let http = replay(group);
        let one = listing(&fake, Arc::clone(&http), &group[0])?;
        for case in group {
            let name = case["name"].as_str().unwrap_or_default();
            let method = case["method"].as_str().unwrap_or_default();
            let said = ask(&one, method, &case["input"]).await;
            assert!(!said.to_string().contains(TOKEN), "{name}");

            let seen = std::mem::take(&mut *http.seen.lock().map_err(|_| anyhow::anyhow!("lock"))?);
            for ((_, url, _), authorization) in &seen {
                assert!(
                    url.starts_with(&format!("https://{HOST}/api/v1/")),
                    "{name}: {url}"
                );
                assert_eq!(authorization, &format!("Bearer {TOKEN}"), "{name}");
            }
            let ours: Vec<Asked> = seen.into_iter().map(|(asked, _)| asked).collect();
            let theirs = case["asked"].as_array().into_iter().flatten().map(asked);
            let theirs: Vec<Asked> = theirs.collect();
            let writes = |all: &[Asked]| {
                let all = all.iter().filter(|(method, ..)| method != "GET");
                all.cloned().collect::<Vec<_>>()
            };
            if writes(&ours) != writes(&theirs) {
                wrong.push(format!("{name}: wrote {:?}", writes(&ours)));
            }
            // What upstream held from an earlier case of the group may be
            // asked again here.
            let known: BTreeSet<String> = group
                .iter()
                .flat_map(|case| case["asked"].as_array())
                .flatten()
                .map(|one| asked(one).1)
                .collect();
            for (_, url, _) in &ours {
                if !known.contains(url) && !url.ends_with("/user") {
                    wrong.push(format!("{name}: asked {url}"));
                }
            }

            if method == "summary" {
                let theirs = &case["answer"];
                let ignored = ["observedAt", "projectId", "repository", "headSha"];
                if theirs["error"].is_object() {
                    for key in ["reason", "detail", "operation"] {
                        if said["error"][key] != theirs["error"][key] {
                            wrong.push(format!("{name}: {key} {said}"));
                        }
                    }
                } else {
                    for (key, value) in theirs["ok"].as_object().into_iter().flatten() {
                        if !ignored.contains(&key.as_str()) && said["ok"].get(key) != Some(value) {
                            wrong.push(format!("{name}: {key} {} != {value}", said["ok"][key]));
                        }
                    }
                }
                continue;
            }
            let mut theirs = case["answer"].clone();
            // A write that a 5xx answered may have been done: talia says so
            // instead of the host's text, which upstream repeats.
            if asked_of(case).any(|one| one["method"] != "GET" && failed_on_the_host(one)) {
                theirs["error"]["detail"] = json!(UNCLEAR);
            }
            let (ours, theirs) = (comparable(method, said), comparable(method, theirs));
            if ours != theirs {
                wrong.push(format!("{name}: {}", difference(&ours, &theirs)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The recorded case of `group` named `name`.
fn case<'a>(recorded: &'a Value, group: &str, name: &str) -> anyhow::Result<&'a Value> {
    let cases = recorded[group].as_array().into_iter().flatten();
    let mut named = cases.filter(|case| case["name"] == name);
    named
        .next()
        .ok_or_else(|| anyhow::anyhow!("no case {name}"))
}

/// What was asked of the host since the last time, the viewer apart.
fn taken(http: &Replay) -> anyhow::Result<BTreeSet<String>> {
    let seen = std::mem::take(&mut *http.seen.lock().map_err(|_| anyhow::anyhow!("lock"))?);
    let urls = seen.into_iter().map(|((_, url, _), _)| url);
    Ok(urls.filter(|url| !url.ends_with("/user")).collect())
}

/// Every page of the recorded server that ran with one memory.
fn server(recorded: &Value) -> &[Value] {
    let pages = recorded["pages"].as_array().map_or(&[][..], Vec::as_slice);
    let shared = pages
        .iter()
        .position(|case| case["name"] == "a refused token, the list");
    &pages[..shared.unwrap_or(pages.len())]
}

#[tokio::test]
async fn a_read_that_a_change_overtook_is_not_held() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    for (method, name) in [
        ("detail", "one pull request"),
        ("activity", "its conversation"),
        ("checks", "its checks"),
        ("preview", "the preview of one that was read"),
        ("changeBreakdown", "its lines by kind"),
        ("stack", "its stack"),
    ] {
        let case = case(&recorded, "pages", name)?;
        for overtaken in [false, true] {
            let http = replay(server(&recorded));
            let one = listing(&fake, Arc::clone(&http), case)?;
            if overtaken {
                let changed = Arc::downgrade(&one);
                *http.during.lock().map_err(|_| anyhow::anyhow!("lock"))? =
                    Some(Box::new(move || {
                        if let Some(one) = changed.upgrade() {
                            one.invalidate();
                        }
                    }));
            }
            let mut asked = Vec::new();
            for _ in 0..2 {
                let answered = match method {
                    "stack" => one.stack(&case["input"]).await.is_ok(),
                    _ => ask(&one, method, &case["input"]).await.get("ok").is_some(),
                };
                assert!(answered, "{method}");
                asked.push(taken(&http)?);
            }
            assert_eq!(asked[0] == asked[1], overtaken, "{method}: {asked:?}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_head_the_host_does_not_name_is_left_out() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let one_pull = case(&recorded, "pages", "one pull request")?;
    let mut served = server(&recorded).to_vec();
    for asked in served
        .iter_mut()
        .flat_map(|case| case["asked"].as_array_mut())
    {
        for one in asked {
            let pull = one["url"]
                .as_str()
                .unwrap_or_default()
                .ends_with("/pulls/4");
            if let (true, Some(body)) = (pull, one["reply"]["body"].as_str()) {
                let mut body: Value = serde_json::from_str(body)?;
                body["headSha"] = Value::Null;
                body["mergeCommitSha"] = json!("");
                one["reply"]["body"] = json!(body.to_string());
            }
        }
    }
    for method in ["detail", "summary"] {
        let one = listing(&fake, replay(&served), one_pull)?;
        let said = match method {
            "summary" => {
                let read = one.linked_summary(&one_pull["input"]).await;
                read.and_then(Result::ok)
            }
            _ => {
                let said = ask(&one, method, &one_pull["input"]).await;
                assert!(said["error"].is_null(), "{said}");
                Some(said["ok"].clone())
            }
        };
        let said = said.ok_or_else(|| anyhow::anyhow!("{method} failed"))?;
        assert_eq!(said["number"], 4, "{method}: {said}");
        assert_eq!(said.get("headSha"), None, "{method}");
        assert_eq!(said.get("mergeCommitSha"), None, "{method}");
    }
    Ok(())
}

#[tokio::test]
async fn a_write_without_a_clear_answer_says_it_may_be_done() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let comment = case(&recorded, "answers", "a comment")?;
    let text = r#"{"error":"internal"}"#;
    for (status, unclear) in [(Some(500), true), (None, true), (Some(422), false)] {
        let mut case = comment.clone();
        let asked = case["asked"].as_array_mut().into_iter().flatten();
        for one in asked.filter(|one| one["method"] == "POST") {
            match status {
                Some(status) => {
                    one["reply"] = json!({ "status": status, "headers": {}, "body": text });
                }
                // Asked for something else: no answer.
                None => one["url"] = json!(""),
            }
        }
        let http = replay(std::slice::from_ref(&case));
        let one = listing(&fake, Arc::clone(&http), &case)?;
        let said = ask(&one, "comment", &case["input"]).await;
        let detail = said["error"]["detail"].as_str().unwrap_or_default();
        assert_eq!(
            detail.contains("may have been done"),
            unclear,
            "{status:?}: {said}"
        );
        let seen = http.seen.lock().map_err(|_| anyhow::anyhow!("lock"))?;
        let sent = seen.iter().filter(|((method, ..), _)| method == "POST");
        assert_eq!(sent.count(), 1, "{status:?}");
    }
    Ok(())
}

#[tokio::test]
async fn an_address_of_the_host_is_not_asked_of_the_checkouts_gitlab() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let clone = case(&recorded, "branches", "where to clone from")?;
    let fake = Fake::start().await?;
    let folder = fake.dir.path().join("gitlab");
    std::fs::create_dir(&folder)?;
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "git@gitlab.com:acme/app.git"],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(&folder)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()?;
        assert!(done.status.success(), "{done:?}");
    }
    let env: HashMap<String, String> = [
        ("PATH", "/usr/bin:/bin".to_owned()),
        ("HOME", fake.dir.path().to_string_lossy().into_owned()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    let logins = Logins::new(
        Arc::new(Environment(true)),
        Arc::new(Saved(false)),
        Arc::new(SystemClock::new()),
        "/work".to_owned(),
    );
    let http = replay(std::slice::from_ref(clone));
    let settings = env.iter().map(|(name, value)| (name.into(), value.into()));
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(GitSettings::new(settings.collect()), Arc::new(uuids));
    let lookup = BranchLookup::new(git, fake.github(), env).with_hosted(Arc::new(Api {
        http: Arc::clone(&http) as Arc<dyn Http>,
        logins,
    }));
    let cwd = folder.to_string_lossy();
    let urls = lookup.clone_urls(&cwd, HOST, "acme/app").await;
    let urls = urls.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    assert!(
        urls.https.starts_with(&format!("https://{HOST}/")),
        "{}",
        urls.https
    );
    assert_eq!(taken(&http)?.len(), 1);
    Ok(())
}

/// The review with line comments, without the range upstream shortens that the
/// host cannot hold.
fn backwards_taken_out(recorded: &Value) -> anyhow::Result<Value> {
    let mut one = case(recorded, "acting", "comments on lines")?.clone();
    let kept = |comment: &Value| comment["body"] != BACKWARDS;
    if let Some(comments) = one["input"]["comments"].as_array_mut() {
        comments.retain(kept);
    }
    for asked in one["asked"].as_array_mut().into_iter().flatten() {
        // Indexing to change would give a request a body it did not have.
        let sent = asked
            .get_mut("sent")
            .and_then(|sent| sent.get_mut("comments"));
        if let Some(comments) = sent.and_then(Value::as_array_mut) {
            comments.retain(kept);
        }
    }
    Ok(one)
}

const BACKWARDS: &str = "a range backwards";

#[tokio::test]
async fn a_range_that_runs_backwards_is_refused_and_named() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let all = case(&recorded, "acting", "comments on lines")?;
    let mut one_range = all.clone();
    if let Some(comments) = one_range["input"]["comments"].as_array_mut() {
        comments.retain(|comment| comment["body"] == BACKWARDS);
        assert_eq!(comments.len(), 1);
    }
    let comment = &one_range["input"]["comments"][0];
    let http = replay(std::slice::from_ref(all));
    let listing = listing(&fake, Arc::clone(&http), all)?;
    let said = ask(&listing, "submitReview", &one_range["input"]).await;
    let detail = said["error"]["detail"].as_str().unwrap_or_default();
    let path = comment["path"].as_str().unwrap_or_default();
    assert!(detail.contains(&format!("on {path} from line ")), "{said}");
    assert!(detail.contains("Nothing was sent."), "{said}");
    let seen = http.seen.lock().map_err(|_| anyhow::anyhow!("lock"))?;
    assert!(seen.iter().all(|((method, ..), _)| method == "GET"));
    Ok(())
}

/// The case with each request to an address ending in `end` answered `status`.
fn answering(case: &Value, end: &str, status: u16) -> Value {
    let mut case = case.clone();
    for asked in case["asked"].as_array_mut().into_iter().flatten() {
        if asked["url"].as_str().is_some_and(|url| url.ends_with(end)) {
            asked["reply"] = json!({ "status": status, "body": "" });
        }
    }
    case
}

#[tokio::test]
async fn a_half_done_removal_of_labels_names_the_ones_that_stayed() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let taken = case(&recorded, "acting", "labels taken off")?;
    let said = async |case: Value| -> anyhow::Result<Value> {
        let http = replay(std::slice::from_ref(&case));
        let listing = listing(&fake, http, &case)?;
        Ok(ask(&listing, "setLabels", &case["input"]).await)
    };

    // Already off.
    let gone = said(answering(taken, "/needs%20docs", 404)).await?;
    assert_eq!(gone, json!({ "ok": null }));

    let half = said(answering(taken, "/needs%20docs", 500)).await?;
    let detail = half["error"]["detail"].as_str().unwrap_or_default();
    assert!(
        detail.ends_with("Not confirmed taken off: needs docs."),
        "{half}"
    );

    let none = answering(&answering(taken, "/needs%20docs", 500), "/a%2Fb", 500);
    let none = said(none).await?;
    assert_eq!(none["error"]["detail"], UNCLEAR);
    Ok(())
}

#[tokio::test]
async fn a_rerun_that_fails_after_another_started_says_which_did() -> anyhow::Result<()> {
    const CHECKS: &str = "/check-runs?sha=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SECOND: &str = "44444444-dddd";
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let mut two = case(&recorded, "runs", "what failed runs again")?.clone();
    let mut reruns = Vec::new();
    for asked in two["asked"].as_array_mut().into_iter().flatten() {
        let url = asked["url"].as_str().unwrap_or_default().to_owned();
        if url.ends_with(CHECKS) {
            let body = asked["reply"]["body"].as_str().unwrap_or_default();
            let mut checks: Vec<Value> = serde_json::from_str(body)?;
            checks.push(json!({
                "name": "e2e",
                "status": "completed",
                "conclusion": "failure",
                "url": format!("https://{HOST}/@acme/app/ci/{SECOND}?job=e2e"),
            }));
            asked["reply"]["body"] = json!(serde_json::to_string(&checks)?);
        }
        if url.ends_with("/rerun") {
            let mut second = asked.clone();
            second["url"] = json!(url.replace("11111111-aaaa", SECOND));
            second["reply"] = json!({ "status": 429, "body": "" });
            reruns.push(second);
        }
    }
    if let Some(asked) = two["asked"].as_array_mut() {
        asked.extend(reruns);
    }
    let said = async |case: Value| -> anyhow::Result<Value> {
        let http = replay(std::slice::from_ref(&case));
        let listing = listing(&fake, http, &case)?;
        Ok(ask(&listing, "rerunChecks", &case["input"]).await)
    };
    let rerun = |answer: &Value, name: &str| {
        let checks = answer["ok"].as_array().into_iter().flatten();
        let found = checks.into_iter().find(|check| check["name"] == name);
        found.map(|check| check["rerun"].clone())
    };

    let half = said(two.clone()).await?;
    assert_eq!(rerun(&half, "CI/test"), Some(json!(true)), "{half}");
    assert_eq!(rerun(&half, "e2e"), Some(json!(false)), "{half}");

    // Nothing started: the call fails.
    let none = said(answering(&two, "11111111-aaaa/rerun", 429)).await?;
    assert!(none["error"].is_object(), "{none}");
    Ok(())
}

/// The threads that a merge settles are told of one on TanStack Source.
#[tokio::test]
async fn a_merge_on_tanstack_is_published() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let fake = Fake::start().await?;
    let merged = case(&recorded, "pages", "the summary of 5")?;
    let http = replay(std::slice::from_ref(merged));
    let listing = listing(&fake, http, merged)?;
    let env = [("PATH".into(), "/usr/bin:/bin".into())];
    let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
    let git = GitDriver::new(GitSettings::new(env.into()), Arc::new(uuids));
    let clock = Arc::new(SystemClock::new());
    let summaries = Summaries::new(
        git.clone(),
        fake.github(),
        Want::ready(Arc::new(Folders("/work/app".to_owned()))),
        clock.clone(),
    );
    let lookup = BranchLookup::new(git.clone(), fake.github(), HashMap::new());
    let settlement = Settlement::new(Arc::new(summaries), Arc::new(lookup), git, clock);
    let mut merges = settlement.merges();

    settlement
        .confirm_merge_on(&listing, &merged["input"])
        .await;
    let merge = merges.next().now_or_never().flatten();
    let merge = merge.ok_or_else(|| anyhow::anyhow!("nothing was published"))?;
    assert_eq!((merge.repository.as_str(), merge.number), ("acme/app", 5));
    assert_eq!(merge.merged_at, "2026-01-09T12:00:00.000Z");
    Ok(())
}

/// A checkout of `acme/app` whose pull request 8 is in the private companion.
/// `git` is a script that runs `at-git` first, if there is one.
struct Private {
    fake: Fake,
    env: HashMap<String, String>,
    lookup: BranchLookup,
    git: GitDriver,
    cwd: String,
    reference: String,
}

impl Private {
    async fn start() -> anyhow::Result<Self> {
        let recorded = recorded()?;
        let detail = case(&recorded, "pages", "a private one")?;
        let fake = Fake::start().await?;
        let root = fake.dir.path().to_string_lossy().into_owned();
        let path = format!("{root}/bin:/usr/bin:/bin");
        let env: HashMap<String, String> = [
            ("PATH", path.as_str()),
            ("HOME", root.as_str()),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            // Both repositories are folders here; the network is never asked.
            ("GIT_ALLOW_PROTOCOL", "file"),
            ("GIT_AUTHOR_NAME", "t"),
            ("GIT_AUTHOR_EMAIL", "t@t"),
            ("GIT_COMMITTER_NAME", "t"),
            ("GIT_COMMITTER_EMAIL", "t@t"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
        let logins = Logins::new(
            Arc::new(Environment(true)),
            Arc::new(Saved(false)),
            Arc::new(SystemClock::new()),
            "/work".to_owned(),
        );
        let settings = env.iter().map(|(name, value)| (name.into(), value.into()));
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
        let git = GitDriver::new(GitSettings::new(settings.collect()), Arc::new(uuids));
        let lookup = BranchLookup::new(git.clone(), fake.github(), env.clone());
        let lookup = lookup.with_hosted(Arc::new(Api {
            http: replay(std::slice::from_ref(detail)),
            logins,
        }));
        let this = Self {
            fake,
            env,
            lookup,
            git,
            cwd: format!("{root}/app"),
            reference: format!("https://{HOST}/@acme/app/pull/8"),
        };
        this.sh(r#"mkdir bin && cat > bin/git <<'END'
#!/bin/sh
if [ -f "$HOME/at-git" ]; then . "$HOME/at-git"; fi
exec /usr/bin/git "$@"
END
chmod +x bin/git
git init -q --bare public.git && git init -q --bare private.git
git init -q -b main app && cd app
git config url.../public.git.insteadOf https://source.tanstack.com/@acme/app.git
git config url.../private.git.insteadOf https://source.tanstack.com/@acme/app.private.git
git remote add origin https://source.tanstack.com/@acme/app.git
git commit -q --allow-empty -m Start && git push -qu origin main
git switch -qc feature/8 && git commit -q --allow-empty -m Private
git push -q https://source.tanstack.com/@acme/app.private.git feature/8
git switch -q main && git branch -qD feature/8"#)?;
        Ok(this)
    }

    fn sh(&self, script: &str) -> anyhow::Result<String> {
        let done = std::process::Command::new("sh")
            .args(["-ec", script])
            .current_dir(self.fake.dir.path())
            .env_clear()
            .envs(&self.env)
            .output()?;
        assert!(done.status.success(), "{done:?}");
        Ok(String::from_utf8(done.stdout)?.trim().to_owned())
    }

    /// Runs `script` before every git command from here on whose words match
    /// `words`, a pattern of `case`.
    fn before(&self, words: &str, script: &str) -> anyhow::Result<()> {
        let at = format!("case \" $* \" in {words}) {script} ;; esac\n");
        std::fs::write(self.fake.dir.path().join("at-git"), at)?;
        Ok(())
    }

    async fn check_out(&self) -> Result<(), String> {
        let done = self.lookup.check_out(&self.cwd, &self.reference).await;
        done.map_err(|error| format!("{error:?}"))
    }

    fn note(&self) -> anyhow::Result<String> {
        self.sh("git -C app config --get branch.feature/8.talia-private || true")
    }

    fn pushed_to(&self) -> anyhow::Result<String> {
        self.sh("git -C app config --get branch.feature/8.pushRemote || true")
    }

    fn branches(&self) -> anyhow::Result<String> {
        self.sh("git -C app for-each-ref --format='%(refname:short)' refs/heads")
    }
}

const FETCH: &str = r#"*" fetch "*"#;

/// The private repository may be a remote of this checkout only, so the branch
/// says itself that it is private.
#[tokio::test]
async fn the_branch_of_a_private_pull_request_is_noted() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.check_out().await.map_err(anyhow::Error::msg)?;
    assert_eq!(app.sh("git -C app branch --show-current")?, "feature/8");
    assert_eq!(app.note()?, "acme/app.private");
    let followed = app.sh("git -C app rev-parse --abbrev-ref '@{upstream}'")?;
    assert_eq!(followed, "acme/feature/8");
    let pushed = app.sh("git -C app config --get branch.feature/8.pushRemote")?;
    assert_eq!(pushed, "acme");
    Ok(())
}

/// What a checkout that is stopped at the fetch leaves: the note, and no branch
/// with the commits and without it.
#[tokio::test]
async fn the_note_is_there_before_the_commits_are() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.before(
        FETCH,
        r#"git config --get branch.feature/8.talia-private > "$HOME/seen" || true
git for-each-ref --format='%(refname:short)' refs/heads >> "$HOME/seen""#,
    )?;
    app.check_out().await.map_err(anyhow::Error::msg)?;
    assert_eq!(app.sh("cat seen")?, "acme/app.private\nmain");
    Ok(())
}

#[tokio::test]
async fn a_private_branch_that_cannot_be_noted_is_not_fetched() -> anyhow::Result<()> {
    let app = Private::start().await?;
    let write = r#"*" config branch.feature/8.talia-private "*"#;
    app.before(
        &format!(r#"{write}) exit 1 ;; {FETCH}"#),
        r#": > "$HOME/fetched""#,
    )?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.sh("ls fetched || true")?, "");
    assert_eq!(app.branches()?, "main");
    Ok(())
}

/// A fetch that fails leaves the settings as they were.
#[tokio::test]
async fn a_failed_fetch_takes_its_own_note_and_no_older_one() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.before(FETCH, "exit 1")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.note()?, "");
    // Also of a branch that was here before.
    app.sh("git -C app branch feature/8 main")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.note()?, "");

    app.sh("git -C app config branch.feature/8.talia-private acme/old.private")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.note()?, "acme/old.private");
    app.sh("git -C app branch -qD feature/8 && git -C app config branch.feature/8.talia-private acme/old.private")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.note()?, "acme/old.private");
    assert_eq!(app.branches()?, "main");
    Ok(())
}

/// A branch of the name that somebody else makes while the fetch runs is not
/// moved and not removed. It stays noted, as it may have what was fetched.
#[tokio::test]
async fn a_branch_made_by_somebody_else_in_between_is_left_as_it_is() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.before(FETCH, "/usr/bin/git branch -q feature/8 main")?;
    assert!(app.check_out().await.is_err());
    let theirs = app.sh("git -C app rev-parse feature/8")?;
    assert_eq!(theirs, app.sh("git -C app rev-parse main")?);
    assert_eq!(app.note()?, "acme/app.private");
    // Their own `git push` does not go to the private repository.
    assert_eq!(app.pushed_to()?, "");
    Ok(())
}

#[tokio::test]
async fn a_checkout_that_fails_puts_push_remote_back() -> anyhow::Result<()> {
    let app = Private::start().await?;
    // A branch `feature` is in the way of `feature/8`.
    app.sh("git -C app branch feature main")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(
        (app.note()?, app.pushed_to()?),
        (String::new(), String::new())
    );
    app.sh("git -C app config branch.feature/8.pushRemote origin")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.pushed_to()?, "origin");

    // A branch that was here, and a failure after the fetch.
    app.sh("git -C app branch -qD feature && git -C app branch feature/8 main")?;
    app.sh("git -C app config --unset branch.feature/8.pushRemote")?;
    app.before(r#"*" --set-upstream-to "*"#, "exit 1")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.pushed_to()?, "");
    app.sh("git -C app config branch.feature/8.pushRemote origin")?;
    assert!(app.check_out().await.is_err());
    assert_eq!(app.pushed_to()?, "origin");
    Ok(())
}

/// A call beside this one that failed takes back the note and `pushRemote`
/// while there is no branch yet. Both are written again once there is one.
#[tokio::test]
async fn the_note_is_written_again_once_the_branch_is_there() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.before(
        r#"*" branch --no-track "*"#,
        "/usr/bin/git config --unset branch.feature/8.talia-private; \
         /usr/bin/git config --unset branch.feature/8.pushRemote",
    )?;
    app.check_out().await.map_err(anyhow::Error::msg)?;
    assert_eq!(app.note()?, "acme/app.private");
    assert_eq!(app.pushed_to()?, "acme");
    Ok(())
}

/// With the note, the settings and the fetched ref gone, the branch's log
/// still says where its commits are from.
#[tokio::test]
async fn the_log_of_the_branch_says_it_is_private() -> anyhow::Result<()> {
    let app = Private::start().await?;
    app.check_out().await.map_err(anyhow::Error::msg)?;
    app.sh(
        "cd app && for it in talia-private pushRemote remote merge; do \
         git config --unset branch.feature/8.$it; done
         git update-ref -d refs/remotes/acme/feature/8",
    )?;
    let cwd = std::path::Path::new(&app.cwd);
    let of = app
        .git
        .private_repository_of(
            cwd,
            "refs/heads/feature/8",
            Some("feature/8"),
            Some("origin"),
        )
        .await?;
    assert_eq!(of.as_deref(), Some("acme/app.private"));
    Ok(())
}
