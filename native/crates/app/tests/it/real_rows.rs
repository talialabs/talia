//! Rows that were only tried with scripted answers, once each against a real server. Its `gh` is
//! a program of the test that answers for the made-up `Acme/App`.

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, scripted_gh};
use crate::pull_review::{reach, typed};
use crate::pulls::says;
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::window::main_of;
use crate::{FRAME, enter, settle};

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
            &[
                "a comment",
                "an approval",
                "a title and body",
                "branch updated by rebase",
                "auto-merge on one that still waits",
            ],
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
                "who may review",
                "reviewers asked",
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

const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// `src/a.rs` on one side: twenty lines, the tenth of which was changed.
fn text_of(tenth: &str) -> String {
    let line = |one: usize| match one {
        10 => format!("{tenth}\n"),
        _ => format!("line {one}\n"),
    };
    (1..=20).map(line).collect()
}

/// What the Code tab reads: the patch, the two sides of it, and the two texts.
fn code_says(name: &str) -> Option<Value> {
    let head = "1".repeat(40);
    if name == "DIFF /repos/Acme/App/pulls/7" {
        return Some(json!(
            "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n\
             +++ b/src/a.rs\n@@ -7,7 +7,7 @@\n line 7\n line 8\n line 9\n-before\n+after\n line 11\n\
             \u{20}line 12\n line 13\n"
        ));
    }
    if name == "GET /repos/Acme/App/pulls/7" {
        return Some(json!({"base": {"sha": BASE}, "head": {"sha": head}}));
    }
    if name.starts_with("GET /repos/Acme/App/compare/") {
        return Some(json!({"merge_base_commit": {"sha": BASE}}));
    }
    let read = name.strip_prefix("GET /repos/Acme/App/contents/src/a.rs?ref=")?;
    Some(json!(text_of(if read == BASE {
        "before"
    } else {
        "after"
    })))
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
    if let Some(answer) = code_says(&name) {
        return Some(answer);
    }
    if name == "AddReaction" || name == "RemoveReaction" {
        return Some(json!({"data": {"rateLimit": {"cost": 1}}}));
    }
    if name == "PullRequestFilesViewed" {
        return Some(
            json!({"data": {"rateLimit": {"cost": 1}, "repository": {"pullRequest":
            {"files": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes":
                [{"path": "src/a.rs", "viewerViewedState": "UNVIEWED"}]}}}}}),
        );
    }
    let mut answer = recorded(&name)?;
    if name == "PullRequestCore" || name == "PullRequestActionState" {
        let pull = &mut answer["data"]["repository"]["pullRequest"];
        if all(asked, "UpdatePullRequestBranch").next().is_some() {
            pull["baseRef"]["compare"]["behindBy"] = json!(0);
        }
        if all(asked, "EnablePullRequestAutoMerge").next().is_some() {
            pull["autoMergeRequest"] = json!({"mergeMethod": "SQUASH"});
        }
    }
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

/// What the test's `gh` answers, by the name of what it was asked and all asked so far.
type Says = fn(&str, &[(String, Value)]) -> Option<Value>;

/// A real server with the project and one thread, and the app paired to it.
pub(crate) struct Real {
    tokio: tokio::runtime::Runtime,
    home: Home,
    pub(crate) github: GitHub,
    server: Server,
    pub(crate) runtime: Runtime<App>,
}

impl Real {
    pub(crate) fn start() -> Self {
        Self::start_with(github_says)
    }

    /// [`Real::start`] with a `gh` that answers as `says` has it.
    pub(crate) fn start_with(says: Says) -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let home = Home::new();
        let github = scripted_gh(&home, says);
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

    pub(crate) fn sees(&mut self, key: &str) {
        until(&mut self.runtime, key, |runtime| {
            runtime.find(key).is_some()
        });
    }

    pub(crate) fn reads(&mut self, words: &str) {
        until(&mut self.runtime, words, |runtime| says(runtime, words));
    }

    /// Closes, by its cross, a message that lies over what is to be pressed, as a person does: the
    /// message takes a press there itself.
    fn uncovers(&mut self, key: &str) {
        loop {
            let (x, y) = self.runtime.find(key).expect("just seen");
            let all: Vec<_> = self.runtime.elements().into_iter().collect();
            let over = all.iter().find(|one| {
                let [left, top, wide, high] = one.rect;
                one.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("notice-"))
                    && !one.exiting
                    && (left..left + wide).contains(&x)
                    && (top..top + high).contains(&y)
            });
            let Some(over) = over else { return };
            // One that only peeks out from under another has no cross: that one goes first.
            let cross = { all.iter() }
                .filter(|one| one.key.as_deref() == Some("close") && !one.exiting)
                .filter(|one| one.path.starts_with("#0/notices/"))
                .max_by_key(|one| one.path.starts_with(&over.path));
            let cross = cross.expect("a cross on the message in front");
            let ([left, top, wide, high], cross) = (cross.rect, cross.path.clone());
            // Its time may just run out. With the pointer on it the time stands still, so what is
            // there after this stays until it is closed.
            self.runtime
                .pointer_move(left + wide / 2.0, top + high / 2.0);
            settle(&mut self.runtime);
            let stands = |runtime: &Runtime<App>| {
                { runtime.elements().into_iter() }.any(|one| one.path == cross && !one.exiting)
            };
            if !stands(&self.runtime) {
                continue;
            }
            self.runtime.click(&cross);
            settle(&mut self.runtime);
            assert!(!stands(&self.runtime), "{cross} closes it");
            // Its place takes a press for a moment longer.
            until(&mut self.runtime, "its place free", |runtime| {
                runtime.find("message-gone").is_none()
            });
        }
    }

    pub(crate) fn press(&mut self, key: &str) {
        self.sees(key);
        self.uncovers(key);
        reach(&mut self.runtime, key);
    }

    fn write(&mut self, key: &str, words: &str) {
        self.sees(key);
        typed(&mut self.runtime, key, words);
    }

    /// What the server's `gh` sent last under this name.
    pub(crate) fn sent(&mut self, name: &str) -> Value {
        let github = &self.github;
        until(&mut self.runtime, name, |_| github.sent(name).is_some());
        github.sent(name).expect("just seen")
    }

    /// Lets the moment a double click takes pass, for the question and for the pointer.
    pub(crate) fn a_moment(&mut self) {
        let asked = std::time::Instant::now();
        until(&mut self.runtime, "a moment", |_| {
            asked.elapsed() > std::time::Duration::from_millis(800)
        });
        wait_out_a_double_click(&mut self.runtime);
    }

    /// A press that asks, and after the moment a double click takes, the one that means it.
    pub(crate) fn twice(&mut self, key: &str) {
        self.press(key);
        self.a_moment();
        self.press(key);
    }

    pub(crate) fn opens_the_pull_request(&mut self) {
        self.press("open-pulls");
        self.press("pull:github.com:Acme/App#7");
        self.sees("pull-page");
        self.reads("Add the thing");
    }

    /// Presses what is called this, where it has no key of its own.
    fn press_named(&mut self, words: &str) {
        self.reads(words);
        let mut elements = self.runtime.elements().into_iter();
        let found = elements.find(|one| {
            one.accessible_name
                .as_deref()
                .is_some_and(|name| name.contains(words))
        });
        let [left, top, wide, high] = found.expect("just seen").rect;
        let (x, y) = (left + wide / 2.0, top + high / 2.0);
        self.runtime.pointer_move(x, y);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
    }

    pub(crate) fn end(self) {
        drop(self.runtime);
        self.tokio.block_on(self.server.kill());
        drop(self.home);
    }
}

#[test]
fn a_pull_request_is_reviewed_on_a_real_server() {
    let mut real = Real::start();
    real.opens_the_pull_request();

    // The detail and the conversation.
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
    // Resolved, it leaves the conversation, as in the web app; asked for, it is in the folded end.
    until(&mut real.runtime, "the thread left out", |runtime| {
        runtime.find("pull-reply:T_1").is_none()
    });
    real.press("pull-talk-filter");
    real.press("pull-talk-resolved");
    real.runtime.key(KeyEvent::from(Key::Escape));
    real.press("pull-talk-fold");
    real.reads("Show 3 comments");

    real.press("pull-labels");
    real.press("pick-label:bug");
    real.press("pull-labels");
    let sent = real.sent("POST /repos/Acme/App/issues/7/labels");
    assert_eq!(sent, json!({"labels": ["bug"]}));

    // The title is in the whole header, which is there at the top of the page.
    real.runtime.wheel(1100.0, 450.0, 4_000.0);
    settle(&mut real.runtime);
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

#[test]
fn a_branch_is_updated_and_set_to_merge_by_itself_on_a_real_server() {
    let mut real = Real::start();
    real.opens_the_pull_request();

    real.reads("2 commits behind");
    real.press("pull-conflicts");
    real.twice("pull-update:rebase");
    let sent = real.sent("UpdatePullRequestBranch");
    assert_eq!(sent["variables"]["updateMethod"], "REBASE", "{sent}");
    assert_eq!(
        sent["variables"]["expectedHeadOid"],
        "1".repeat(40),
        "{sent}"
    );
    until(&mut real.runtime, "the branch up to date", |runtime| {
        runtime.find("pull-behind").is_none()
    });

    if real.runtime.find("pull-auto").is_none() {
        real.press("pull-more-actions");
    }
    real.twice("pull-auto");
    let sent = real.sent("EnablePullRequestAutoMerge");
    assert_eq!(
        sent["variables"]["input"],
        json!({"mergeMethod": "SQUASH", "pullRequestId": "PR_7",
            "expectedHeadOid": "1".repeat(40)})
    );
    real.press("pull-more-actions");
    real.sees("pull-auto-off");
    real.end();
}

#[test]
fn lines_are_opened_a_question_asked_and_reviewers_named_on_a_real_server() {
    let mut real = Real::start();
    real.opens_the_pull_request();

    real.press("pull-tab-code");
    real.press_named("Expand src/a.rs");
    real.reads("after");
    assert!(!says(&real.runtime, "line 3"));
    real.press_named("6 hidden lines");
    real.reads("line 3");

    real.press("pull-tab-summary");
    real.press("reaction::heart");
    let github = &real.github;
    let reaction = || {
        github
            .sent("AddReaction")
            .or_else(|| github.sent("RemoveReaction"))
    };
    until(&mut real.runtime, "the reaction sent", |_| {
        reaction().is_some()
    });
    assert_eq!(
        reaction().expect("just seen")["variables"],
        json!({"subjectId": "PR_7", "content": "HEART"})
    );

    real.press("pull-reviews");
    real.press("pull-reviewers");
    real.press("pick-person:user:toucher");
    real.press("pick-send");
    let sent = real.sent("POST /repos/Acme/App/pulls/7/requested_reviewers");
    assert_eq!(sent["reviewers"], json!(["toucher"]), "{sent}");

    real.press("pull-more-actions");
    real.press("pull-ask-question");
    until(&mut real.runtime, "the question in a thread", |runtime| {
        let words = main_of(runtime).draft_words();
        words.contains("pull-request-context") && words.contains("#7")
    });
    real.end();
}
