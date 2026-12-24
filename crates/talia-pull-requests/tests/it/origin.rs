//! Pull requests on Cursor Origin: the pages, the badge of a branch, a thread
//! from a pull request and a new one, against what upstream asked and answered
//! for the same scripted replies (`upstream/origin.mjs`). A local server is
//! Origin's API, and a script is its program.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};
use std::time::Duration;

use futures_util::{FutureExt, StreamExt};
use serde_json::{Value, json};
use talia_app::Want;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    BranchHead, BranchPullRequests as _, ForgeFailure, PublishedHead, PullRequestCheckout as _,
    PullRequestCreation as _, SettlementPullRequests as _,
};
use talia_prims::{Clock, SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{BranchLookup, Listing, OriginHost, Settlement, Summaries};
use talia_shell::ProjectShells;

use crate::fake::{Answer, Fake, NOW, Seen};
use crate::forgejo::program;
use crate::list::Projects;
use crate::summary::Folders;

const TOKEN: &str = "test-token";

/// Notes its arguments, a line each, and answers from the files beside it. They
/// are written at once: two may run at the same time.
const ORIGIN: &str = r#"#!/bin/sh
here=$(dirname "$0")
# In one line: two of these can run at once, and a Mac's sh writes each line by itself.
said=$(printf '%s\036' "$@")
printf '%s\n' "$said" >> "$here/ran"
case "$*" in
  "auth token")
    [ -f "$here/signed-out" ] && { echo 'Error: not authenticated' >&2; exit 1; }
    cat "$here/token" ;;
  "auth status --json")
    [ -f "$here/signed-out" ] && { echo '{"authenticated":false}'; exit 0; }
    [ -f "$here/nameless" ] && { echo 'Error: the keychain is locked' >&2; exit 1; }
    echo '{"authenticated":true,"tokenValid":true,"account":{"email":"octo@example.test"}}' ;;
  "pr list "*) cat "$here/list" ;;
  "pr view "*) cat "$here/view" ;;
  "pr checkout "*)
    [ -f "$here/fails" ] && { printf 'Error: local changes\nmore\n' >&2; exit 1; }
    exit 0 ;;
  *) exit 9 ;;
esac
"#;

fn recorded() -> anyhow::Result<Value> {
    let text = include_str!("../upstream/expected/origin.json");
    Ok(serde_json::from_str(text)?)
}

fn cases(recorded: &Value, group: &str) -> Vec<Value> {
    recorded[group].as_array().unwrap().clone()
}

/// How many of the pages' cases come before the failures.
fn shared(cases: &[Value]) -> usize {
    let first = |case: &Value| case["name"] == "a refused token, the list";
    cases.iter().position(first).unwrap()
}

/// A checkout of `acme/web`, the program `origin`, and the API.
struct Origin {
    fake: Fake,
    home: PathBuf,
    folder: PathBuf,
    env: HashMap<String, String>,
}

impl Origin {
    async fn new() -> anyhow::Result<Self> {
        let fake = Fake::start().await?;
        let home = fake.dir.path().join("home");
        let folder = home.join("app");
        std::fs::create_dir_all(&folder)?;
        git(&folder, &["init", "-q", "-b", "main"]);
        git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let remote = "https://origin.cursor.com/acme/web.git";
        git(&folder, &["remote", "add", "origin", remote]);
        // `program` writes `gt`.
        program(&home, ORIGIN)?;
        std::fs::rename(home.join("gt"), home.join("origin"))?;
        std::fs::write(home.join("token"), format!("{TOKEN}\n"))?;
        let picture = |name: &str| {
            let url = format!("https://example.test/{name}.png");
            json!({ "id": format!("id-{name}"), "avatarUrl": url })
        };
        let list = json!([{ "author": picture("author-one") }, { "author": picture("robot") }]);
        let view = json!({
            "author": picture("author-one"),
            "comments": [{ "author": picture("author-two") }],
        });
        std::fs::write(home.join("list"), list.to_string())?;
        std::fs::write(home.join("view"), view.to_string())?;
        // Its own folder first: an `origin` of this machine must not run.
        let path = format!("{}:/usr/bin:/bin", home.display());
        let env = HashMap::from([
            ("PATH".to_owned(), path),
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ]);
        Ok(Self {
            fake,
            home,
            folder,
            env,
        })
    }

    fn cwd(&self) -> &str {
        self.folder.to_str().unwrap()
    }

    fn sign_out(&self) {
        std::fs::write(self.home.join("signed-out"), "").unwrap();
    }

    fn host(&self) -> OriginHost {
        self.host_on(Arc::new(SystemClock::new()))
    }

    fn host_on(&self, clock: Arc<dyn Clock>) -> OriginHost {
        OriginHost::at(self.fake.base.clone(), self.env.clone(), clock)
    }

    fn driver(&self) -> GitDriver {
        let env = self.env.iter();
        let env = env.map(|(name, value)| (name.into(), value.into()));
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
        GitDriver::new(GitSettings::new(env.collect()), Arc::new(uuids))
    }

    fn listing(&self) -> anyhow::Result<Arc<Listing>> {
        self.listing_on(Arc::new(SystemClock::new()))
    }

    fn listing_on(&self, clock: Arc<dyn Clock>) -> anyhow::Result<Arc<Listing>> {
        let project = serde_json::from_value(json!({
            "id": "app",
            "title": "app",
            "workspaceRoot": self.cwd(),
            "repositoryIdentity": {
                "canonicalKey": "origin.cursor.com/acme/web",
                "locator": {
                    "source": "git-remote",
                    "remoteName": "origin",
                    "remoteUrl": "https://origin.cursor.com/acme/web.git",
                },
                "provider": "cursor-origin",
                "owner": "acme",
                "name": "web",
                "displayName": "acme/web",
            },
            "defaultModelSelection": null,
            "scripts": [],
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-01T00:00:00.000Z",
        }))?;
        let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project]));
        let listing = Listing::new(
            self.fake.github(),
            self.driver(),
            Want::ready(shells),
            Arc::clone(&clock),
        );
        Ok(Arc::new(listing.with_origin(self.host_on(clock))))
    }

    fn lookup(&self) -> BranchLookup {
        BranchLookup::new(self.driver(), self.fake.github(), self.env.clone())
            .with_origin(self.host())
    }

    /// Answers each request with what upstream was answered for it, the last
    /// time it asked.
    fn replay(&self, cases: &[Value]) {
        self.answer(cases, |_| ());
    }

    /// The same, and does `also` before each answer.
    fn answer(&self, cases: &[Value], also: impl Fn(&Seen) + Send + 'static) {
        let mut replies = HashMap::new();
        for one in cases.iter().flat_map(|case| case["asked"].as_array()) {
            for one in one {
                let asked = (text(&one["method"]), text(&one["path"]));
                replies.insert(asked, Answer::recorded(&one["reply"]));
            }
        }
        self.fake.server.handle(move |seen| {
            also(seen);
            let asked = (seen.method.clone(), seen.path.clone());
            replies.get(&asked).cloned()
        });
    }

    /// The arguments of every run of the program since the last call.
    fn ran(&self) -> Vec<Vec<String>> {
        let log = self.home.join("ran");
        let runs = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(log);
        let runs = runs.split_terminator("\u{1e}\n");
        runs.map(|run| run.split(['\u{1e}', '\n']).map(str::to_owned).collect())
            .collect()
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap().to_owned()
}

fn git(folder: &Path, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "A")
        .env("GIT_AUTHOR_EMAIL", "a@example.test")
        .env("GIT_COMMITTER_NAME", "A")
        .env("GIT_COMMITTER_EMAIL", "a@example.test")
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

/// Without what differs from one run to the next.
fn comparable(method: &str, mut answer: Value) -> Value {
    let listed = match method {
        "list" if answer["ok"].is_object() => Some(&mut answer["ok"]),
        "list" => answer.pointer_mut("/error/listResult"),
        _ => None,
    };
    if let Some(listed) = listed {
        for entry in listed["entries"].as_array_mut().into_iter().flatten() {
            entry["observedAt"] = json!(0);
        }
    }
    if let Some(Value::Object(error)) = answer.get_mut("error") {
        error.shift_remove("cause");
    }
    if matches!(method, "checks" | "detail") && answer["ok"].is_object() {
        answer["ok"]["observedAt"] = json!(0);
    }
    if let Some(root) = answer.pointer_mut("/ok/workspaceRoot") {
        *root = json!("/work/app");
    }
    answer
}

async fn ask(listing: &Arc<Listing>, method: &str, input: &Value) -> Value {
    let said = match method {
        "list" => listing.list(input).await,
        "detail" => listing.detail(input).await,
        "activity" => listing.activity(input).await,
        "checks" => listing.checks(input).await,
        "preview" => listing.preview(input).await,
        "changeBreakdown" => listing.change_breakdown(input).await,
        "diffFileContents" => listing.diff_file_contents(input).await,
        "filesViewed" => listing.files_viewed(input).await,
        "summary" => {
            let read = listing.linked_summary(input).await.unwrap();
            read.map_err(|error| error.wire())
        }
        "diff" => listing.diff(input).await,
        "reviewerCandidates" | "labelCandidates" => listing.choices(method, input).await,
        _ => listing.act(method, input).await.map(|_| Value::Null),
    };
    match said {
        Ok(found) => json!({ "ok": found }),
        Err(error) => json!({ "error": error }),
    }
}

/// Every request carries the token in its header and nowhere else.
fn carried(seen: &[Seen], name: &str) {
    for one in seen {
        let bearer = format!("Bearer {TOKEN}");
        assert_eq!(one.header("authorization"), Some(&*bearer), "{name}");
        assert!(!one.path.contains(TOKEN), "{name}");
        assert!(!one.body.to_string().contains(TOKEN), "{name}");
    }
}

/// The changes we asked for are upstream's, in its order.
fn same_writes(seen: &[Seen], asked: &Value, name: &str) {
    let ours = seen.iter().filter(|one| one.method != "GET");
    let ours: Vec<_> = ours
        .map(|one| {
            let kind = one.header("content-type").map(str::to_owned);
            (
                one.method.clone(),
                one.path.clone(),
                one.body.clone(),
                kind.unwrap(),
            )
        })
        .collect();
    let theirs = asked.as_array().unwrap().iter();
    let theirs: Vec<_> = theirs
        .filter(|one| one["method"] != "GET")
        .map(|one| {
            let body = serde_json::from_str(one["sent"].as_str().unwrap()).unwrap();
            let (method, path) = (text(&one["method"]), text(&one["path"]));
            (method, path, body, text(&one["contentType"]))
        })
        .collect();
    assert_eq!(ours, theirs, "{name}");
}

#[tokio::test]
async fn the_pages_of_an_origin_project_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = cases(&recorded, "pages");
    // The first ran against one server with one memory; each failure after
    // them had its own.
    let shared = shared(&cases);
    let groups =
        std::iter::once(&cases[..shared]).chain(cases[shared..].iter().map(std::slice::from_ref));
    for group in groups {
        let origin = Origin::new().await?;
        origin.replay(group);
        if group[0]["signedOut"] == true {
            origin.sign_out();
        }
        if group[0]["nameless"] == true {
            std::fs::write(origin.home.join("nameless"), "")?;
        }
        let listing = origin.listing()?;
        for case in group {
            let name = case["name"].as_str().unwrap();
            let method = case["method"].as_str().unwrap();
            let said = ask(&listing, method, &case["input"]).await;

            assert!(!said.to_string().contains(TOKEN), "{name}");
            let seen = origin.fake.server.take_seen();
            carried(&seen, name);
            let ours: BTreeSet<_> = seen.iter().map(|one| one.path.clone()).collect();
            let theirs = case["asked"].as_array().unwrap().iter();
            let theirs: BTreeSet<_> = theirs.map(|one| text(&one["path"])).collect();
            assert!(ours.is_subset(&theirs), "{name}: {ours:#?} {theirs:#?}");
            let ran = json!(origin.ran());
            assert!(!ran.to_string().contains(TOKEN), "{name}");
            for run in ran.as_array().unwrap() {
                let theirs = case["programs"].as_array().unwrap();
                // Who reads is asked beside the reads that fail.
                let beside = said["error"].is_object() && *run == json!(WHO);
                assert!(beside || theirs.contains(run), "{name}: {run} {theirs:?}");
            }
            if method == "summary" {
                // Upstream answers from a detail it still holds; the read of a
                // summary alone does not say how the pull request merges.
                let mut theirs = case["answer"].clone();
                if let Some(Value::Object(summary)) = theirs.get_mut("ok") {
                    summary.shift_remove("mergeability");
                }
                crate::sync::same_summary(&said, &theirs);
                continue;
            }
            assert_eq!(
                comparable(method, said),
                comparable(method, case["answer"].clone()),
                "{name}"
            );
        }
    }
    Ok(())
}

const WHO: [&str; 3] = ["auth", "status", "--json"];

const UNCLEAR: &str =
    " It may have been done all the same; look at the pull request before trying again.";

/// What talia sends otherwise than upstream, on purpose: a change cannot be
/// taken back, and Origin can be held to what the person saw. Upstream's
/// answer and requests of `case` become ours.
fn on_purpose(case: &mut Value) {
    let name = text(&case["name"]);
    let input = case["input"].clone();
    let refused = |detail: &str| {
        let operation = &case["method"];
        json!({ "error": {
            "_tag": "PullRequestOperationError", "operation": operation, "detail": detail,
        }})
    };
    // Upstream asks for these.
    let instead = match name.as_str() {
        "opening one that is open" => Some("This pull request is open already."),
        "opening one that is merged" => Some("This pull request is merged already."),
        "a closed one is ready" => Some("This pull request is closed. Reopen it first."),
        "a review of lines on both sides" => {
            Some("A comment on several lines has to begin and end on the same side of the change.")
        }
        "a review while somebody pushes" => Some(
            "Cursor Origin is still taking in a push. Read the changes again and send the review \
             then.",
        ),
        _ => None,
    };
    if let Some(detail) = instead {
        case["answer"] = refused(detail);
        case["asked"] = json!([]);
        return;
    }
    match name.as_str() {
        // Upstream calls a change that was made a failure when it cannot
        // read what is answered to it.
        "a comment that is not read" => case["answer"] = json!({ "ok": null }),
        // Upstream does not say that it may be there.
        "a comment that fails" | "a review and no clear answer" | "merging and no clear answer" => {
            let detail = text(&case["answer"]["error"]["detail"]);
            case["answer"]["error"]["detail"] = json!(format!("{detail}{UNCLEAR}"));
        }
        "merging while somebody pushes" => {
            case["answer"]["error"]["detail"] = json!(
                "The head has moved, so nothing was merged. Review the new commits first. \
                 Cursor Origin says: Head moved"
            );
        }
        _ => {}
    }
    for asked in case["asked"].as_array_mut().unwrap() {
        let Some(sent) = asked["sent"].as_str() else {
            continue;
        };
        let mut sent: Value = serde_json::from_str(sent).unwrap();
        if input["action"] == "merge" {
            sent["expectedHeadSha"] = json!("b".repeat(40));
            if input["mergeMethod"].is_null() {
                sent.as_object_mut().unwrap().shift_remove("mergeMethod");
            }
        }
        if name == "opening a draft again" {
            sent["draft"] = json!(true);
        }
        if sent["verdict"].is_string() && input["expectedHeadSha"].is_string() {
            sent["versionNumber"] = json!("2");
        }
        if name == "a review of several lines" {
            assert_eq!(sent["comments"][0]["inline"]["startLine"], 5);
            sent["comments"][0]["inline"]["startLine"] = json!(2);
        }
        asked["sent"] = json!(sent.to_string());
    }
}

#[tokio::test]
async fn the_pages_write_to_origin_what_upstream_writes() -> anyhow::Result<()> {
    let recorded = recorded()?;
    for mut case in cases(&recorded, "writes") {
        let origin = Origin::new().await?;
        let read = case["pull"].is_object();
        let pull = read.then(|| json!({ "asked": [case["pull"]] }));
        let served: Vec<_> = pull.into_iter().chain([case.clone()]).collect();
        origin.replay(&served);
        on_purpose(&mut case);
        let name = case["name"].as_str().unwrap();
        let listing = origin.listing()?;
        let method = case["method"].as_str().unwrap();

        let said = ask(&listing, method, &case["input"]).await;

        assert_eq!(comparable(method, said), case["answer"], "{name}");
        let seen = origin.fake.server.seen();
        carried(&seen, name);
        same_writes(&seen, &case["asked"], name);
    }
    Ok(())
}

/// After a write both are read again, and the list row does not know whether the
/// request merges. Answered after the page, it must not pass for newer: the
/// client would say over the page that it is still being checked.
#[tokio::test]
async fn a_list_of_origin_answered_after_the_detail_is_no_newer() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let pages = cases(&recorded, "pages");
    let pages = &pages[..shared(&pages)];
    let writes = cases(&recorded, "writes");
    let comment = writes.iter().find(|case| case["name"] == "a comment");
    let comment = comment.unwrap().clone();
    let input = |name: &str| {
        let case = pages.iter().find(|case| case["name"] == name);
        case.unwrap()["input"].clone()
    };
    let origin = Origin::new().await?;
    let served: Vec<_> = pages.iter().chain([&comment]).cloned().collect();
    origin.replay(&served);
    let clock = &origin.fake.clock;
    let listing = origin.listing_on(Arc::new(clock.clone()))?;
    let said = ask(&listing, "comment", &comment["input"]).await;
    assert!(said["error"].is_null(), "{said}");

    let mut rows = origin.fake.server.hold(|seen| {
        let path = seen.path.split('?').next().unwrap();
        seen.method == "GET" && path.ends_with("/pulls")
    });
    let (asking, open) = (Arc::clone(&listing), input("the open ones"));
    let list = tokio::spawn(async move { ask(&asking, "list", &open).await });
    (&mut rows.arrived).await?;
    let one = input("one pull request");
    let detail = ask(&listing, "detail", &one).await["ok"].clone();
    clock.advance(Duration::from_millis(100)).await;
    rows.release();
    let list = list.await?;

    let entries = list["ok"]["entries"].as_array().unwrap();
    let row = entries.iter().find(|row| row["number"] == one["number"]);
    let row = row.unwrap();
    assert_eq!(row["mergeability"], "unknown");
    assert_eq!(detail["mergeability"], "mergeable");
    // The client takes the detail on a tie.
    assert_eq!(row["observedAt"], NOW);
    assert_eq!(detail["observedAt"], NOW);

    // What is held is as old as its read, whenever it is asked for.
    let again = ask(&listing, "detail", &one).await;
    assert_eq!(again["ok"]["observedAt"], NOW);
    Ok(())
}

/// What was written while a page was read may be missing in it, so the next
/// reader is not given it.
#[tokio::test]
async fn a_page_of_origin_read_over_a_write_is_not_held() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = cases(&recorded, "pages");
    let cases = &cases[..shared(&cases)];
    let page = cases.iter().find(|case| case["name"] == "one pull request");
    let input = &page.unwrap()["input"];
    for (method, part) in [
        ("activity", "/comments"),
        ("checks", "/check-runs"),
        ("preview", "/pulls/4"),
        ("summary", "/pulls/4"),
    ] {
        let origin = Origin::new().await?;
        let listing = origin.listing()?;
        let (writes, written) = (Arc::clone(&listing), Once::new());
        origin.answer(cases, move |seen| {
            if seen.path.split('?').next().unwrap().ends_with(part) {
                written.call_once(|| writes.invalidate());
            }
        });
        for (reads, again) in [(1, true), (2, true), (3, false)] {
            let said = ask(&listing, method, input).await;
            assert!(said["ok"].is_object(), "{method}: {said}");
            let asked = !origin.fake.server.take_seen().is_empty();
            assert_eq!(asked, again, "{method}, read {reads}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_limit_of_origin_pauses_the_pages() -> anyhow::Result<()> {
    let recorded = recorded()?;
    for case in cases(&recorded, "limited") {
        let steps = case["steps"].as_array().unwrap();
        let origin = Origin::new().await?;
        origin.replay(steps);
        let listing = origin.listing()?;
        for (at, step) in steps.iter().enumerate() {
            // Who waits is told apart by the call; the detail is one's.
            let (method, waited) = match step["waited"] == true {
                true => ("detail", true),
                false => (step["method"].as_str().unwrap(), false),
            };
            let said = ask(&listing, method, &step["input"]).await;
            let sent = !origin.fake.server.take_seen().is_empty();
            let theirs = !step["asked"].as_array().unwrap().is_empty();
            assert_eq!(sent, theirs, "{at}: {said}");
            if waited {
                continue;
            }
            // The time to come back at is each run's own.
            let detail = |answer: &Value| {
                let detail = answer["error"]["detail"].as_str().map(str::to_owned);
                detail.map(|detail| detail.split(" Retry at").next().unwrap().to_owned())
            };
            assert_eq!(detail(&said), detail(&step["answer"]), "{at}: {said}");
        }
    }
    Ok(())
}

fn head_of(selector: &str) -> PublishedHead {
    let (owner, branch) = match selector.split_once(':') {
        Some((owner, branch)) => (Some(owner.to_owned()), branch),
        None => (None, selector),
    };
    PublishedHead {
        local_branch: branch.to_owned(),
        head_branch: branch.to_owned(),
        selectors: vec![selector.to_owned()],
        remote_name: None,
        repository: owner.as_ref().map(|owner| format!("{owner}/web")),
        cross_repository: owner.is_some(),
        owner,
    }
}

fn same_failure(failed: &ForgeFailure, theirs: &Value, name: &str) {
    assert_eq!(json!(failed.operation), theirs["operation"], "{name}");
    assert_eq!(json!(failed.reference), theirs["reference"], "{name}");
    assert_eq!(json!(failed.reason), theirs["reason"], "{name}");
    let detail = failed.detail.strip_suffix(UNCLEAR);
    let unclear = name == "opening one and no clear answer";
    assert_eq!(detail.is_some(), unclear, "{name}: {}", failed.detail);
    let detail = detail.unwrap_or(&failed.detail);
    assert_eq!(json!(detail), theirs["detail"], "{name}");
    let cause = failed.cause.as_ref().map(|(tag, _)| *tag);
    assert_eq!(json!(cause), theirs["cause"], "{name}");
    assert!(!format!("{failed:?}").contains(TOKEN), "{name}");
}

#[tokio::test]
async fn a_checkout_of_origin_is_worked_with_as_upstream_does() -> anyhow::Result<()> {
    let recorded = recorded()?;
    for case in cases(&recorded, "branches") {
        let name = case["name"].as_str().unwrap();
        let origin = Origin::new().await?;
        origin.replay(std::slice::from_ref(&case));
        match case["programs"].as_str() {
            Some("signed out") => origin.sign_out(),
            Some(_) => std::fs::write(origin.home.join("fails"), "")?,
            None => {}
        }
        let lookup = origin.lookup();
        let (cwd, input) = (origin.cwd(), &case["input"]);
        let ok = &case["answer"]["ok"];
        let failed = match case["method"].as_str().unwrap() {
            "getChangeRequest" => {
                let reference = input["reference"].as_str().unwrap();
                match lookup.pull_request(cwd, reference).await {
                    Ok(said) => {
                        assert_eq!(json!(said.number), ok["number"], "{name}");
                        assert_eq!(json!(said.title), ok["title"], "{name}");
                        assert_eq!(json!(said.url), ok["url"], "{name}");
                        assert_eq!(json!(said.base), ok["baseRefName"], "{name}");
                        assert_eq!(json!(said.head), ok["headRefName"], "{name}");
                        assert_eq!(json!(said.state), ok["state"], "{name}");
                        assert_eq!(json!(said.head_sha), ok["headSha"], "{name}");
                        None
                    }
                    Err(failed) => Some(failed),
                }
            }
            "checkoutChangeRequest" => {
                let reference = input["reference"].as_str().unwrap();
                lookup.check_out(cwd, reference).await.err()
            }
            "getDefaultBranch" => match lookup.default_branch(cwd).await {
                Ok(found) => {
                    assert_eq!(json!(found), *ok, "{name}");
                    None
                }
                Err(failed) => Some(failed),
            },
            "createChangeRequest" => {
                let head = head_of(input["headSelector"].as_str().unwrap());
                let base = input["baseRefName"].as_str().unwrap();
                let title = input["title"].as_str().unwrap();
                let body = recorded["body"].as_str().unwrap();
                let done = match input["draft"] == true {
                    true => {
                        lookup
                            .create_draft_pull_request(cwd, &head, base, title, body)
                            .await
                    }
                    false => {
                        lookup
                            .create_pull_request(cwd, &head, base, title, body)
                            .await
                    }
                };
                done.err()
            }
            _ if input["state"] == "all" => continue, // The badge's, below.
            _ => {
                let head = head_of(input["headSelector"].as_str().unwrap());
                match lookup.open_pull_request(cwd, &head, None).await {
                    Ok(found) => {
                        let theirs = ok[0]["number"].as_i64();
                        assert_eq!(found.map(|found| found.number), theirs, "{name}");
                        None
                    }
                    Err(failed) => Some(failed),
                }
            }
        };
        match (failed, case["answer"].get("error")) {
            (Some(failed), Some(theirs)) => same_failure(&failed, theirs, name),
            (None, None) => {}
            (ours, _) => panic!("{name}: {ours:?}"),
        }
        let seen = origin.fake.server.seen();
        carried(&seen, name);
        same_writes(&seen, &case["asked"], name);
        let ours: Vec<_> = seen.iter().map(|one| one.path.clone()).collect();
        let theirs = case["asked"].as_array().unwrap().iter();
        let theirs: Vec<_> = theirs.map(|one| text(&one["path"])).collect();
        assert_eq!(ours, theirs, "{name}");
        assert_eq!(json!(origin.ran()), case["ran"], "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn a_branch_shows_its_pull_request_on_origin() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = cases(&recorded, "branches");
    let case = cases.iter().find(|case| case["name"] == "any of a branch");
    let case = case.unwrap();
    let origin = Origin::new().await?;
    origin.replay(&cases);
    git(&origin.folder, &["switch", "-q", "-c", "feature/5"]);
    let head = BranchHead {
        cwd: origin.cwd(),
        branch: "feature/5",
        upstream_ref: None,
        default_branch: Some("main"),
        is_default_branch: false,
    };
    let found = origin.lookup().branch_pull_request(head, false).await;
    assert!(!found.failed);
    let theirs = &case["answer"]["ok"][0];
    let pr = found.pr.expect("the pull request");
    assert_eq!(pr["number"], theirs["number"]);
    assert_eq!(pr["url"], theirs["url"]);
    assert_eq!(pr["state"], theirs["state"]);
    let seen = origin.fake.server.seen();
    let asked = text(&case["asked"][0]["path"]);
    assert!(seen.iter().any(|one| one.path == asked), "{seen:#?}");
    Ok(())
}

/// No redirect is followed, neither to the API itself nor elsewhere, and a
/// change is asked for once whatever answers it.
#[tokio::test]
async fn a_token_of_origin_goes_to_the_api_alone_and_a_change_once() -> anyhow::Result<()> {
    let elsewhere = Fake::start().await?;
    let away = format!("{}/away", elsewhere.base);
    let input = json!({
        "provider": "cursor-origin", "host": "origin.cursor.com", "projectId": "app",
        "repository": "acme/web", "number": 4, "body": "x",
    });
    for (status, location) in [
        (302, Some("/again".to_owned())),
        (307, Some(away.clone())),
        (308, Some(away)),
        (500, None),
        (503, None),
        (408, None),
    ] {
        let origin = Origin::new().await?;
        let headers: Vec<_> = location
            .iter()
            .map(|location| ("location".to_owned(), location.clone()))
            .collect();
        origin.fake.server.handle(move |_| {
            Some(Answer {
                status,
                headers: headers.clone(),
                body: format!("{{\"message\":\"no {TOKEN}\"}}"),
            })
        });
        let listing = origin.listing()?;
        let read = ask(&listing, "detail", &input).await;
        assert!(read["error"].is_object(), "{status}: {read}");
        let reads = origin.fake.server.take_seen();
        assert!(reads.iter().all(|one| !one.path.contains("again")));

        for (method, more, verb) in [
            ("comment", json!({}), "POST"),
            ("runAction", json!({ "action": "close" }), "PATCH"),
            (
                "submitReview",
                json!({ "verdict": "approve", "comments": [] }),
                "POST",
            ),
            ("update", json!({ "title": "A" }), "PATCH"),
        ] {
            let mut input = input.clone();
            let more = more.as_object().unwrap().clone();
            input.as_object_mut().unwrap().extend(more);
            let said = ask(&listing, method, &input).await;

            let detail = said["error"]["detail"].as_str().unwrap();
            assert_eq!(detail.contains(UNCLEAR), status >= 400, "{detail}");
            assert!(!format!("{read}{said}").contains(TOKEN), "{status}: {said}");
            let seen = origin.fake.server.take_seen();
            assert_eq!(seen.len(), 1, "{status}: {seen:#?}");
            assert_eq!(seen[0].method, verb);
        }
        let config = std::fs::read_to_string(origin.folder.join(".git/config"))?;
        assert!(!config.contains(TOKEN));
    }
    assert!(elsewhere.server.seen().is_empty());
    Ok(())
}

/// A thread's name that would name another address of the API is not sent.
#[tokio::test]
async fn a_name_stays_one_part_of_an_origin_address() -> anyhow::Result<()> {
    let origin = Origin::new().await?;
    let listing = origin.listing()?;
    let resolve = |thread: &str| {
        json!({
            "provider": "cursor-origin", "host": "origin.cursor.com", "projectId": "app",
            "repository": "acme/web", "number": 4, "threadId": thread, "resolved": true,
        })
    };
    for thread in ["..", ".", " "] {
        let said = ask(&listing, "setThreadResolution", &resolve(thread)).await;
        assert!(said["error"].is_object(), "{thread}: {said}");
        let mut comment = resolve("t");
        comment["commentId"] = json!(thread);
        comment["body"] = json!("x");
        let said = ask(&listing, "updateComment", &comment).await;
        assert!(said["error"].is_object(), "{thread}: {said}");
    }
    assert!(origin.fake.server.seen().is_empty());

    origin.fake.server.handle(|_| Some(Answer::ok(&json!({}))));
    ask(&listing, "setThreadResolution", &resolve("../../x?y#z")).await;
    let seen = origin.fake.server.seen();
    let path = "/v1/origin/repos/acme/web/pulls/threads/..%2F..%2Fx%3Fy%23z";
    assert_eq!(seen[0].path, path);
    Ok(())
}

/// A page read a moment ago does not vouch for the head that is merged, and
/// after the merge other pull requests are compared with the new base.
#[tokio::test]
async fn a_push_right_after_a_page_was_read_stops_the_merge() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = cases(&recorded, "pages");
    let cases = &cases[..shared(&cases)];
    let page = cases.iter().find(|case| case["name"] == "one pull request");
    let input = page.unwrap()["input"].clone();
    let origin = Origin::new().await?;
    origin.replay(cases);
    let listing = origin.listing()?;
    let read = ask(&listing, "detail", &input).await;
    let head = text(&read["ok"]["headSha"]);
    origin.fake.server.take_seen();

    let pushed = "c".repeat(40);
    let raw = json!({
        "number": 4, "title": "Change 4", "state": "open",
        "head": { "ref": "feature/4", "sha": pushed }, "base": { "ref": "main" },
        "webUrl": "https://cursor.com/codebase/acme/web/pull/4",
    });
    origin.fake.server.handle(move |_| Some(Answer::ok(&raw)));
    let mut merge = input.clone();
    merge["action"] = json!("merge");
    merge["expectedHeadSha"] = json!(head);
    let said = ask(&listing, "runAction", &merge).await;

    let detail = text(&said["error"]["detail"]);
    assert!(detail.starts_with(&format!("The head is now {pushed}, not {head}.")));
    let seen = origin.fake.server.take_seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "GET");

    // Named short, or not at all: Origin is held to the whole of it.
    merge["expectedHeadSha"] = json!(&pushed[..7]);
    let said = ask(&listing, "runAction", &merge).await;
    assert!(said["error"].is_null(), "{said}");
    let sent = origin.fake.server.take_seen().pop().unwrap();
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.body, json!({ "expectedHeadSha": pushed }));
    origin.replay(cases);
    origin.fake.server.take_seen();
    let mut other = input;
    other["number"] = json!(7);
    ask(&listing, "detail", &other).await;
    let seen = origin.fake.server.seen();
    let base = seen.iter().any(|one| one.path.ends_with("heads%2Fmain"));
    assert!(base, "{seen:#?}");
    Ok(())
}

/// The threads that a merge settles are told of one on Origin as well, once
/// Origin says that it is merged.
#[tokio::test]
async fn a_merge_on_origin_is_published() -> anyhow::Result<()> {
    let recorded = recorded()?;
    let cases = cases(&recorded, "pages");
    let cases = &cases[..shared(&cases)];
    let origin = Origin::new().await?;
    origin.replay(cases);
    let listing = origin.listing()?;
    let clock = Arc::new(SystemClock::new());
    let summaries = Summaries::new(
        origin.driver(),
        origin.fake.github(),
        Want::ready(Arc::new(Folders(origin.cwd().to_owned()))),
        clock.clone(),
    );
    let lookup = Arc::new(origin.lookup());
    let settlement = Settlement::new(Arc::new(summaries), lookup, origin.driver(), clock);
    let mut merges = settlement.merges();
    let page = cases.iter().find(|case| case["name"] == "one pull request");
    let mut input = page.unwrap()["input"].clone();

    settlement.confirm_merge_on(&listing, &input).await;
    assert!(merges.next().now_or_never().is_none());

    input["number"] = json!(5);
    settlement.confirm_merge_on(&listing, &input).await;
    let merge = merges.next().now_or_never().flatten().unwrap();
    assert_eq!((merge.repository.as_str(), merge.number), ("acme/web", 5));
    assert_eq!(merge.merged_at, "2026-01-03T00:00:00Z");
    Ok(())
}
