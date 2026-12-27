//! Every case of `reads.mjs` and `writes.mjs`: the same projects and the same
//! answers of GitHub, and upstream's service must have answered what we answer
//! and asked what we ask. `record.sh` writes `expected/`.

use std::path::Path;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_issues::{IssueError, IssueService, github_issues};
use talia_pull_requests::GitHubClient;
use talia_pull_requests::github::{Endpoints, GhProcess, GitHub, GitHubConfig, NoSettings};

use crate::fake::{Answer, Fake, Seen};
use crate::projects::Projects;

pub struct Client(GitHub);

impl GitHubClient for Client {
    fn github(&self) -> &GitHub {
        &self.0
    }
}

/// A client whose requests have the paths they would have at GitHub.
pub fn client(fake: &Fake) -> Client {
    let base = fake.base.clone();
    Client(GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: fake.dir.path().join("gh").into(),
            env: fake.env(),
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(fake.clock.clone()),
        settings: Arc::new(NoSettings),
        endpoints: Arc::new(move |host| {
            let company = !host.eq_ignore_ascii_case("github.com");
            let (rest, graphql) = match company {
                true => ("/api/v3", "/api/graphql"),
                false => ("", "/graphql"),
            };
            Endpoints {
                rest: format!("{base}{rest}"),
                graphql: format!("{base}{graphql}"),
            }
        }),
    }))
}

fn asked(seen: &Seen) -> Value {
    json!({ "method": seen.method, "path": seen.path, "body": seen.body })
}

fn input<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("an input")
}

async fn call(service: &IssueService, method: &str, value: &Value) -> Result<Value, IssueError> {
    match method {
        "list" => service.list(input(value)).await,
        "detail" => service.detail(input(value)).await,
        "comments" => service.comments(input(value)).await,
        "summaries" => service.summaries(input(value)).await,
        "templates" => service.templates(input(value)).await,
        "candidates" => service.candidates(input(value)).await,
        "create" => service.create(input(value)).await,
        "comment" => service.comment(input(value)).await,
        "update" => service.update(input(value)).await,
        "setState" => service.set_state(input(value)).await,
        "react" => service.react(input(value)).await,
        "projectScope" => {
            let (project, select) = (value[0].as_str().unwrap(), &value[1]);
            service
                .project_scope(project, select["scope"].as_str(), select["key"].as_str())
                .await
        }
        "linkMetadata" => {
            let of = &value[0];
            let text = |name: &str| of[name].as_str().unwrap();
            service
                .link_metadata(
                    text("projectId"),
                    text("tracker"),
                    text("host"),
                    text("scope"),
                    text("key"),
                )
                .await
        }
        "resolveUrl" => {
            let url = value[0].as_str().unwrap();
            service.resolve_url(url, value[1].as_str()).await
        }
        other => panic!("no method {other}"),
    }
}

async fn check(case: &Value) -> Vec<String> {
    let fake = Fake::start().await.expect("a fake GitHub");
    let exchanges = case["exchanges"].as_array().expect("exchanges").clone();
    let script = exchanges.clone();
    fake.server.handle(move |seen| {
        let asked = asked(seen);
        let found = script.iter().find(|x| same(&x["request"], &asked))?;
        let reply = &found["reply"];
        let headers = reply["headers"].as_object().into_iter().flatten();
        Some(Answer {
            status: reply["status"].as_u64().unwrap_or(200) as u16,
            headers: headers
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                .collect(),
            body: reply["body"].to_string(),
        })
    });
    let projects = Projects {
        listed: input(&case["projects"]),
        ..Projects::default()
    };
    let service = IssueService::new(
        Arc::new(projects),
        vec![github_issues(Arc::new(client(&fake)))],
        Arc::new(fake.clock.clone()),
    );
    let name = case["name"].as_str().unwrap_or_default();
    let mut failures = Vec::new();
    for step in case["steps"].as_array().expect("steps") {
        let method = step["method"].as_str().expect("a method");
        let ours = match call(&service, method, &step["input"]).await {
            Ok(value) => json!({ "ok": value }),
            Err(error) => json!({ "error": error.to_value() }),
        };
        // Compared as written: upstream's order of keys is part of the answer.
        let (ours, theirs) = (
            talia_json::stringify(&ours),
            talia_json::stringify(&step["answer"]),
        );
        if ours != theirs {
            failures.push(format!(
                "{name}: {method}\n   ours {ours}\n theirs {theirs}"
            ));
        }
    }
    let seen: Vec<Value> = fake.server.seen().iter().map(asked).collect();
    for asked in &seen {
        if !exchanges.iter().any(|x| same(&x["request"], asked)) {
            failures.push(format!("{name}: upstream never asks {asked}"));
        }
    }
    for exchange in &exchanges {
        let wanted = &exchange["request"];
        if !seen.iter().any(|asked| same(wanted, asked)) {
            failures.push(format!("{name}: we never ask {wanted}"));
        }
    }
    failures
}

fn same(recorded: &Value, asked: &Value) -> bool {
    recorded["method"] == asked["method"]
        && recorded["path"] == asked["path"]
        && recorded["body"] == asked["body"]
}

async fn replay(file: &str, at_least: usize) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/expected");
    let text = std::fs::read(folder.join(format!("{file}.json"))).unwrap();
    let cases: Vec<Value> = serde_json::from_slice(&text).unwrap();
    assert!(cases.len() >= at_least, "the recorded cases are missing");
    let mut failures = Vec::new();
    for case in &cases {
        failures.extend(check(case).await);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[tokio::test]
async fn listings_are_upstreams() {
    replay("list", 10).await;
}

#[tokio::test]
async fn an_issue_reads_as_upstream_reads_it() {
    replay("detail", 9).await;
}

#[tokio::test]
async fn older_comments_read_as_upstream_reads_them() {
    replay("comments", 2).await;
}

#[tokio::test]
async fn templates_and_forms_are_upstreams() {
    replay("templates", 6).await;
}

#[tokio::test]
async fn candidates_are_upstreams() {
    replay("candidates", 2).await;
}

#[tokio::test]
async fn writes_ask_github_what_upstream_asks() {
    replay("writes", 20).await;
}

#[tokio::test]
async fn the_agents_references_resolve_as_upstream_resolves_them() {
    replay("agent", 3).await;
}
