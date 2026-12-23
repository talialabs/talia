//! Pull requests on TanStack Source: the pages and the answers, against what
//! upstream asked and answered for the same scripted replies
//! (`upstream/tanstack.mjs`). The requests are answered here, in place of the
//! host; no program is run and no host reached.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{
    Api, Call, Failure, Http, HttpRequest, HttpResponse, Listing, LoginSettings, Logins, Output,
    Tools, Unreachable,
};
use talia_shell::ProjectShells;

use crate::fake::Fake;
use crate::list::Projects;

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
}

#[async_trait]
impl Http for Replay {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        let asked = (request.method.to_owned(), request.url, request.body);
        let authorization = request.authorization.expose().to_owned();
        let reply = self.replies.get(&asked).cloned();
        let mut seen = self.seen.lock().map_err(|_| Unreachable)?;
        seen.push((asked, authorization));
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

/// The methods of acting on a pull request are not built yet.
const ANSWERS: [&str; 3] = ["comment", "replyToThread", "setThreadResolution"];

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
        _ if ANSWERS.contains(&method) => listing.act(method, input).await.map(|_| Value::Null),
        _ => Err(json!("not a method of this test")),
    };
    match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// What differs from one run to the next, or comes with acting.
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
        for provider in listed["providers"].as_array_mut().into_iter().flatten() {
            provider["actions"] = json!([]);
        }
    }
    if let Some(found) = answer["ok"].as_object_mut() {
        if found.contains_key("observedAt") {
            found.insert("observedAt".to_owned(), json!(0));
        }
        for name in ["capabilities", "viewerPermissions", "actions"] {
            found.shift_remove(name);
        }
    }
    answer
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
        .chain(alone("answers"));

    let fake = Fake::start().await?;
    let mut wrong = Vec::new();
    for group in groups {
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
            let (ours, theirs) = (
                comparable(method, said),
                comparable(method, case["answer"].clone()),
            );
            if ours != theirs {
                wrong.push(format!("{name}: {}", difference(&ours, &theirs)));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
