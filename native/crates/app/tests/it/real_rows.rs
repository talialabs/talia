//! Rows that were only tried with scripted answers, once each against a real server. Its `gh` is
//! a program of the test that answers for the made-up `Acme/App`.

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, scripted_gh};
use crate::pull_review::{reach, typed};
use crate::pulls::says;
use crate::server::{now, until};
use crate::window::main_of;
use crate::{FRAME, enter};

/// What GitHub was asked, by its name: a GraphQL operation, or method and path.
pub(crate) fn name_of(name: &str, body: &Value) -> String {
    if name != "POST /graphql" {
        return name.to_owned();
    }
    let query = body["query"].as_str().unwrap_or_default();
    let words = query.split(['(', '{']).next().unwrap_or_default();
    words.split_whitespace().nth(1).unwrap_or(name).to_owned()
}

/// GitHub's answer in what the server's own tests recorded of upstream.
fn recorded(name: &str) -> Option<Value> {
    const RECORDINGS: [(&str, &[&str]); 4] = [
        (
            include_str!(
                "../../../../../crates/talia-pull-requests/tests/upstream/expected/detail.json"
            ),
            &["an open one with checks, reviewers and labels"],
        ),
        (
            include_str!(
                "../../../../../crates/talia-pull-requests/tests/upstream/expected/activity.json"
            ),
            &["a conversation"],
        ),
        (
            include_str!(
                "../../../../../crates/talia-pull-requests/tests/upstream/expected/act.json"
            ),
            &["a comment", "an approval", "a title and body"],
        ),
        (
            include_str!(
                "../../../../../crates/talia-pull-requests/tests/upstream/expected/talk.json"
            ),
            &[
                "a reply",
                "a thread resolved",
                "the labels to choose from",
                "labels added",
            ],
        ),
    ];
    for (file, cases) in RECORDINGS {
        let file: Value = serde_json::from_str(file).expect("a recording");
        let kept = file.as_array()?.iter();
        let kept = kept.filter(|case| cases.iter().any(|one| case["name"] == *one));
        for exchange in kept.flat_map(|case| case["exchanges"].as_array().into_iter().flatten()) {
            let request = &exchange["request"];
            let method = request["method"].as_str().unwrap_or_default();
            let path = request["path"].as_str().unwrap_or_default();
            let asked = name_of(&format!("{method} {path}"), &request["body"]);
            if asked == name {
                return Some(exchange["reply"]["body"].clone());
            }
        }
    }
    None
}

/// Each request of this name, the oldest first.
fn all<'a>(asked: &'a [(String, Value)], name: &'a str) -> impl Iterator<Item = &'a Value> {
    let found = asked
        .iter()
        .filter(move |(one, body)| name_of(one, body) == name);
    found.map(|(_, body)| body)
}

fn push(list: &mut Value, one: Value) {
    if let Some(list) = list.as_array_mut() {
        list.push(one);
    }
}

fn me() -> Value {
    json!({"__typename": "User", "login": "octo", "name": "Octo", "avatarUrl": ""})
}

/// The recorded answer, with what was written since.
pub(crate) fn github_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    let body = &asked.last()?.1;
    let name = name_of(name, body);
    if name == "PullRequestSearchWithStacks" {
        const LIST: &str = include_str!("../upstream/pulls.json");
        let list: Value = serde_json::from_str(LIST).ok()?;
        let mut list = list[&name].clone();
        let nodes = list["data"]["search"]["nodes"].as_array_mut()?;
        nodes.retain(|one| one["number"] != 7);
        let first = nodes.first_mut()?;
        first["number"] = json!(7);
        first["id"] = json!("PR_7");
        first["url"] = json!("https://github.com/Acme/App/pull/7");
        return Some(list);
    }
    let mut answer = recorded(&name)?;
    if name == "PullRequestCore" {
        let pull = &mut answer["data"]["repository"]["pullRequest"];
        if let Some(sent) = all(asked, "UpdatePullRequest")
            .filter_map(|one| one["variables"]["title"].as_str())
            .last()
        {
            pull["title"] = json!(sent);
        }
        if let Some(sent) = all(asked, "UpdatePullRequest")
            .filter_map(|one| one["variables"]["body"].as_str())
            .last()
        {
            pull["body"] = json!(sent);
        }
        for sent in all(asked, "POST /repos/Acme/App/issues/7/labels") {
            for label in sent["labels"].as_array().into_iter().flatten() {
                push(
                    &mut pull["labels"]["nodes"],
                    json!({"name": label, "color": "d73a4a", "description": null}),
                );
            }
        }
    }
    if name == "PullRequestActivity" {
        let pull = &mut answer["data"]["repository"]["pullRequest"];
        for sent in all(asked, "AddComment") {
            push(
                &mut pull["comments"]["nodes"],
                json!({"id": "IC_said", "body": sent["variables"]["body"], "author": me(),
                    "createdAt": "2026-01-20T00:00:00Z", "lastEditedAt": null, "isMinimized": false,
                    "url": "https://github.com/Acme/App/pull/7#issuecomment-IC_said"}),
            );
        }
        for _ in all(asked, "POST /repos/Acme/App/pulls/7/reviews") {
            push(
                &mut pull["reviews"]["nodes"],
                json!({"id": "R_said", "body": "", "author": me(), "state": "APPROVED",
                    "submittedAt": "2026-01-21T00:00:00Z", "lastEditedAt": null,
                    "isMinimized": false,
                    "url": "https://github.com/Acme/App/pull/7#pullrequestreview-R_said"}),
            );
        }
    }
    if name == "ReviewThreads" {
        let thread = &mut answer["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0];
        for sent in all(asked, "AddReviewThreadReply") {
            push(
                &mut thread["comments"]["nodes"],
                json!({"id": "said", "body": sent["variables"]["body"], "author": me(),
                    "createdAt": "2026-01-22T00:00:00Z", "lastEditedAt": null, "isMinimized": false,
                    "url": "https://github.com/Acme/App/pull/7#discussion_rsaid",
                    "pullRequestReview": null, "reactionGroups": []}),
            );
        }
        if all(asked, "ResolveReviewThread").next().is_some() {
            thread["isResolved"] = json!(true);
        }
    }
    Some(answer)
}

/// A real server with the project and one thread, and the app paired to it.
struct Real {
    tokio: tokio::runtime::Runtime,
    home: Home,
    github: GitHub,
    server: Server,
    runtime: Runtime<App>,
}

impl Real {
    fn start() -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let home = Home::new();
        let github = scripted_gh(&home, github_says);
        let (server, link) = tokio.block_on(async {
            let server = Server::start(&home, 0).await;
            let session = server.pair().await;
            server.create_project(&home, &session).await;
            server.create_thread(&session, "one", "First thread").await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        });
        let store = Store::in_home(&home.path().join("home"));
        let host = host_with(store, now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime.click("link");
        enter(&mut runtime, &link);
        until(
            &mut runtime,
            "opening the thread",
            |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
        );
        Self {
            tokio,
            home,
            github,
            server,
            runtime,
        }
    }

    fn sees(&mut self, key: &str) {
        until(&mut self.runtime, key, |runtime| {
            runtime.find(key).is_some()
        });
    }

    fn reads(&mut self, words: &str) {
        until(&mut self.runtime, words, |runtime| says(runtime, words));
    }

    fn press(&mut self, key: &str) {
        self.sees(key);
        reach(&mut self.runtime, key);
    }

    fn write(&mut self, key: &str, words: &str) {
        self.sees(key);
        typed(&mut self.runtime, key, words);
    }

    /// What the server's `gh` sent last under this name.
    fn sent(&mut self, name: &str) -> Value {
        let github = &self.github;
        until(&mut self.runtime, name, |_| github.sent(name).is_some());
        github.sent(name).expect("just seen")
    }

    fn end(self) {
        drop(self.runtime);
        self.tokio.block_on(self.server.kill());
        drop(self.home);
    }
}

#[test]
fn a_pull_request_is_reviewed_on_a_real_server() {
    let mut real = Real::start();
    real.press("open-pulls");
    real.press("pull:github.com:Acme/App#7");
    real.sees("pull-page");

    // The detail and the conversation.
    real.reads("Add the thing");
    real.reads("Remark IC_1");
    real.reads("Line 2");

    real.write("pull-draft", "Looks good to me.");
    real.press("pull-send");
    let sent = real.sent("AddComment");
    assert_eq!(
        sent["variables"],
        json!({"subjectId": "PR_7", "body": "Looks good to me."})
    );
    real.reads("Looks good to me.");

    real.press("pull-mode:approve");
    real.press("pull-send");
    let sent = real.sent("POST /repos/Acme/App/pulls/7/reviews");
    assert_eq!(sent["event"], "APPROVE", "{sent}");
    real.reads("octo approved");

    real.press("pull-reply:T_1");
    real.write("pull-reply", "Done.");
    real.press("pull-reply-send");
    let sent = real.sent("AddReviewThreadReply");
    assert_eq!(
        sent["variables"],
        json!({"threadId": "T_1", "body": "Done."})
    );
    real.reads("Done.");
    real.press("pull-resolve:T_1");
    let sent = real.sent("ResolveReviewThread");
    assert_eq!(sent["variables"], json!({"threadId": "T_1"}));
    // Resolved, it folds.
    real.reads("Show 3 comments");

    real.press("pull-labels");
    real.press("pick-label:bug");
    real.press("pull-labels");
    let sent = real.sent("POST /repos/Acme/App/issues/7/labels");
    assert_eq!(sent, json!({"labels": ["bug"]}));

    real.press("pull-title-edit");
    real.write("pull-title-field", " again");
    real.press("pull-title-save");
    let sent = real.sent("UpdatePullRequest");
    assert_eq!(sent["variables"]["title"], "Add the thing again", "{sent}");
    real.reads("Add the thing again");
    real.press("pull-body-edit");
    real.write("pull-body-field", " More.");
    real.press("pull-body-save");
    until(&mut real.runtime, "the text saved", |runtime| {
        runtime.find("pull-body-field").is_none()
    });
    let sent = real.sent("UpdatePullRequest");
    assert!(
        sent["variables"]["body"].to_string().contains("More."),
        "{sent}"
    );

    real.press("pull-tab-timeline");
    real.sees("pull-timeline");
    until(&mut real.runtime, "its rows", |runtime| {
        let rows = main_of(runtime).pull_timeline_rows().unwrap_or_default();
        let keys: Vec<_> = rows.iter().map(|row| row.key()).collect();
        ["review:R_said", "opened:"]
            .iter()
            .all(|start| keys.iter().any(|key| key.starts_with(start)))
    });
    real.end();
}
