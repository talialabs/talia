//! A checkout's own `GitCafe` pull requests: looked up, opened, checked out,
//! and where the repository is cloned from, against what upstream asked and
//! answered (the `forge` cases of `upstream/gitcafe.mjs`). A stand-in takes
//! the host's place, and a bare repository on disk its git.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{PublishedHead, PullRequestCheckout as _, PullRequestCreation as _};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_pull_requests::{
    Api, BranchLookup, Call, Failure, Http, HttpRequest, HttpResponse, LoginSettings, Logins,
    Output, Repositories, Tools, Unreachable,
};

use crate::fake::Fake;

const BODY: &str = "Why it is changed.\n";

/// The method and address, without what talia asks for in other amounts than
/// upstream's one test did.
fn key(method: &str, url: &str) -> String {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let kept = |pair: &&str| !pair.starts_with("limit=") && !pair.starts_with("state=");
    let query: Vec<&str> = query.split('&').filter(kept).collect();
    format!("{method} {path}?{}", query.join("&"))
}

/// The host and the CLI that is not there: each request is answered with what
/// upstream was answered.
#[derive(Default)]
struct Stand {
    replies: Mutex<HashMap<String, (u16, String)>>,
    asked: Mutex<Vec<(String, Option<Value>)>>,
}

impl Stand {
    fn recorded(cases: &[Value]) -> Arc<Self> {
        let stand = Self::default();
        for one in cases.iter().flat_map(|case| case["asked"].as_array()) {
            for asked in one {
                let text = |value: &Value| value.as_str().unwrap().to_owned();
                let status = asked["reply"]["status"].as_u64().unwrap();
                stand.answers(
                    &text(&asked["method"]),
                    &text(&asked["url"]),
                    u16::try_from(status).unwrap(),
                    &text(&asked["reply"]["body"]),
                );
            }
        }
        Arc::new(stand)
    }

    fn answers(&self, method: &str, url: &str, status: u16, body: &str) {
        let mut replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        replies.insert(key(method, url), (status, body.to_owned()));
    }

    fn take(&self) -> Vec<(String, Option<Value>)> {
        std::mem::take(&mut *self.asked.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[async_trait]
impl Http for Stand {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, Unreachable> {
        assert_eq!(request.authorization.expose(), "Bearer test-token");
        let key = key(request.method, &request.url);
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.push((key.clone(), request.body));
        let replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        let (status, body) = replies.get(&key).cloned().ok_or(Unreachable)?;
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

#[async_trait]
impl Tools for Stand {
    async fn run(&self, _: Call) -> Result<Output, Failure> {
        Err(Failure::Missing)
    }

    fn env(&self, name: &str) -> Option<String> {
        (name == "CAFE_TOKEN").then(|| "test-token".to_owned())
    }
}

impl LoginSettings for Stand {
    fn host(&self, _: &str) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

fn recorded() -> Vec<Value> {
    let text = include_str!("../upstream/expected/gitcafe.json");
    let all: Value = serde_json::from_str(text).unwrap();
    all["forge"].as_array().unwrap().clone()
}

fn case<'a>(cases: &'a [Value], name: &str) -> &'a Value {
    cases.iter().find(|case| case["name"] == name).unwrap()
}

/// The requests upstream made for a case, as the stand-in writes them.
fn theirs(case: &Value) -> Vec<(String, Option<Value>)> {
    let asked = case["asked"].as_array().unwrap().iter();
    asked
        .map(|one| {
            let sent = one["sent"].as_str();
            let sent = sent.map(|text| serde_json::from_str(text).unwrap());
            let method = one["method"].as_str().unwrap();
            (key(method, one["url"].as_str().unwrap()), sent)
        })
        .collect()
}

/// A temporary `HOME` with a checkout of `acme/web`, and what answers as its
/// host. git reaches the host over an `ssh` that reads the disk; nothing else
/// is allowed to leave.
struct Home {
    fake: Fake,
    folder: PathBuf,
    env: HashMap<String, String>,
    stand: Arc<Stand>,
}

fn run(folder: &Path, env: &HashMap<String, String>, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env_clear()
        .envs(env)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

impl Home {
    async fn new(origin: &str, stand: Arc<Stand>) -> Self {
        let fake = Fake::start().await.unwrap();
        let home = fake.dir.path().to_owned();
        let ssh = home.join("ssh");
        let script = format!(
            "#!/bin/sh\nfor last; do :; done\neval \"set -- $last\"\n\
             exec \"$1\" \"{}/hosted/$2\"\n",
            home.display()
        );
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env: HashMap<String, String> = [
            ("PATH", "/usr/bin:/bin".to_owned()),
            ("HOME", home.display().to_string()),
            ("GIT_CONFIG_GLOBAL", "/dev/null".to_owned()),
            ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
            ("GIT_ALLOW_PROTOCOL", "ssh:file".to_owned()),
            ("GIT_SSH_COMMAND", ssh.display().to_string()),
            ("GIT_SSH_VARIANT", "simple".to_owned()),
            ("GIT_AUTHOR_NAME", "Test".to_owned()),
            ("GIT_AUTHOR_EMAIL", "test@example.com".to_owned()),
            ("GIT_COMMITTER_NAME", "Test".to_owned()),
            ("GIT_COMMITTER_EMAIL", "test@example.com".to_owned()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        let folder = home.join("checkout");
        std::fs::create_dir(&folder).unwrap();
        run(&folder, &env, &["init", "-q", "-b", "main"]);
        run(
            &folder,
            &env,
            &["commit", "-q", "--allow-empty", "-m", "one"],
        );
        run(&folder, &env, &["remote", "add", "origin", origin]);
        for (repository, branch) in [("acme", "feature/4"), ("fork-owner", "feature/3")] {
            let bare = home.join(format!("hosted/{repository}/web.git"));
            std::fs::create_dir_all(&bare).unwrap();
            run(&bare, &env, &["init", "-q", "--bare"]);
            let to = bare.display().to_string();
            let branch = format!("main:refs/heads/{branch}");
            run(&folder, &env, &["push", "-q", &to, &branch]);
        }
        Self {
            fake,
            folder,
            env,
            stand,
        }
    }

    fn git(&self) -> GitDriver {
        let settings = self
            .env
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)));
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(SystemClock::new()));
        GitDriver::new(GitSettings::new(settings.collect()), Arc::new(uuids))
    }

    fn api(&self) -> Arc<Api> {
        let logins = Logins::new(
            Arc::clone(&self.stand) as Arc<dyn Tools>,
            Arc::clone(&self.stand) as Arc<dyn LoginSettings>,
            Arc::new(SystemClock::new()),
            "/work".to_owned(),
        );
        Arc::new(Api {
            http: Arc::clone(&self.stand) as Arc<dyn Http>,
            logins,
        })
    }

    fn lookup(&self) -> BranchLookup {
        BranchLookup::new(self.git(), self.fake.github(), self.env.clone()).with_hosted(self.api())
    }

    fn cwd(&self) -> String {
        self.folder.display().to_string()
    }

    fn read(&self, args: &[&str]) -> String {
        run(&self.folder, &self.env, args)
    }
}

const HTTPS: &str = "https://git.cafe/acme/web.git";
const SSH: &str = "ssh@git.cafe:acme/web.git";

fn head(branch: &str, owner: &str) -> PublishedHead {
    let cross = owner != "acme";
    // As `published_head` names them: a fork's by its owner and by itself.
    let mut selectors = vec![branch.to_owned()];
    if cross {
        selectors.insert(0, format!("{owner}:{branch}"));
    }
    PublishedHead {
        local_branch: branch.to_owned(),
        head_branch: branch.to_owned(),
        selectors,
        remote_name: Some("origin".to_owned()),
        repository: Some(format!("{owner}/web")),
        owner: Some(owner.to_owned()),
        cross_repository: cross,
    }
}

#[tokio::test]
async fn a_pull_request_somebody_names_is_read_as_upstream_reads_it() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    let lookup = home.lookup();
    for name in ["one by number", "one by address"] {
        let case = case(&cases, name);
        let reference = case["input"]["reference"].as_str().unwrap();
        let found = lookup.pull_request(&home.cwd(), reference).await.unwrap();
        let theirs_is = &case["answer"]["ok"];
        for (ours, key) in [
            (json!(found.number), "number"),
            (json!(found.title), "title"),
            (json!(found.url), "url"),
            (json!(found.base), "baseRefName"),
            (json!(found.head), "headRefName"),
            (json!(found.state), "state"),
            (json!(found.head_sha), "headSha"),
            (json!(found.cross_repository), "isCrossRepository"),
            (json!(found.head_repository), "headRepositoryNameWithOwner"),
            (json!(found.head_owner), "headRepositoryOwnerLogin"),
        ] {
            assert_eq!(ours, theirs_is[key], "{name}: {key}");
        }
        assert_eq!(home.stand.take(), theirs(case), "{name}");
    }
    let case = case(&cases, "one that is no reference");
    let refused = lookup.pull_request(&home.cwd(), "latest").await;
    let detail = refused.unwrap_err().detail;
    assert_eq!(json!(detail), case["answer"]["error"]["detail"]);
    assert_eq!(home.stand.take(), []);
}

#[tokio::test]
async fn a_branchs_open_pull_request_is_found_a_forks_by_its_owner() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    let lookup = home.lookup();
    for (name, head) in [
        ("the open ones of a branch", head("feature/4", "acme")),
        ("all of a branch of a fork", head("feature/3", "fork-owner")),
    ] {
        let case = case(&cases, name);
        let found = lookup.open_pull_request(&home.cwd(), &head, None).await;
        let found = found.unwrap().expect(name);
        let listed = &case["answer"]["ok"][0];
        assert_eq!(json!(found.number), listed["number"], "{name}");
        assert_eq!(json!(found.url), listed["url"], "{name}");
        assert_eq!(json!(found.base), listed["baseRefName"], "{name}");
        assert_eq!(home.stand.take(), theirs(case), "{name}");
    }
    // Another owner's branch of the same name is not this one's.
    let other = head("feature/3", "somebody");
    let found = lookup.open_pull_request(&home.cwd(), &other, None).await;
    assert!(found.unwrap().is_none());
}

#[tokio::test]
async fn a_pull_request_is_opened_with_what_upstream_sends() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    let lookup = home.lookup();
    let default = lookup.default_branch(&home.cwd()).await.unwrap();
    let of_default = case(&cases, "the default branch");
    assert_eq!(json!(default), of_default["answer"]["ok"]);
    assert_eq!(home.stand.take(), theirs(of_default));
    for (name, head, base) in [
        ("open one", head("feature/4", "acme"), "main"),
        (
            "open one from a fork",
            head("feature/3", "fork-owner"),
            "release",
        ),
    ] {
        let case = case(&cases, name);
        let done = lookup
            .create_pull_request(&home.cwd(), &head, base, "Say more", BODY)
            .await;
        done.expect(name);
        assert_eq!(home.stand.take(), theirs(case), "{name}");
    }
}

#[tokio::test]
async fn an_opening_without_a_clear_answer_says_it_may_be_done_and_is_sent_once() {
    let cases = recorded();
    let url = "https://git.cafe/api/repos/acme/web/pulls";
    for (status, body, unsure) in [
        (502, "{}", true),
        (201, "[]", true),
        (201, "{}", true),
        (409, r#"{"title":"Already open"}"#, false),
    ] {
        let stand = Stand::recorded(&cases);
        stand.answers("POST", url, status, body);
        let home = Home::new(HTTPS, stand).await;
        let done = home
            .lookup()
            .create_pull_request(&home.cwd(), &head("feature/4", "acme"), "main", "T", "")
            .await;
        let detail = done.unwrap_err().detail;
        assert_eq!(
            detail.contains("may have been"),
            unsure,
            "{status}: {detail}"
        );
        let posts = home.stand.take();
        let posts = posts.iter().filter(|(key, _)| key.starts_with("POST"));
        assert_eq!(posts.count(), 1, "{status}");
    }
}

#[tokio::test]
async fn where_to_clone_from_is_asked_and_a_missing_repository_named() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    let (cwd, lookup) = (home.cwd(), home.lookup());
    let wanted = case(&cases, "the addresses to clone");
    let found = lookup.clone_urls(&cwd, "git.cafe", "acme/web").await;
    let found = found.unwrap();
    assert_eq!(json!(found.https), wanted["answer"]["ok"]["url"]);
    assert_eq!(json!(found.ssh), wanted["answer"]["ok"]["sshUrl"]);
    assert_eq!(home.stand.take(), theirs(wanted));
    let missing = case(&cases, "no such repository");
    let refused = lookup.clone_urls(&cwd, "git.cafe", "acme/none").await;
    let refused = refused.unwrap_err();
    assert_eq!(json!(refused.detail), missing["answer"]["error"]["detail"]);
    let cause = refused.cause.map(|(_, message)| message);
    assert_eq!(json!(cause), missing["answer"]["error"]["cause"]);
    assert_eq!(home.stand.take(), theirs(missing));
    // One pull request is asked for under one name, whatever wanted it.
    let gone = case(&cases, "a checkout of none");
    let refused = lookup.check_out(&cwd, "99").await.unwrap_err();
    assert_eq!(
        json!(refused.operation),
        gone["answer"]["error"]["operation"]
    );
    assert_eq!(json!(refused.detail), gone["answer"]["error"]["detail"]);
    let cause = refused.cause.map(|(_, message)| message);
    assert_eq!(json!(cause), gone["answer"]["error"]["cause"]);
    assert_eq!(home.stand.take(), theirs(gone));

    // The Add-project dialog, which is told of a repository that is not there.
    let folder = home.folder.clone();
    let repositories = Repositories::new(
        home.git(),
        home.fake.github(),
        folder.clone(),
        folder.clone(),
        None,
    )
    .with_hosted(home.api());
    let asked = |name: &str| json!({ "provider": "gitcafe", "repository": name });
    let found = repositories.lookup(&asked("acme/web")).await.unwrap();
    assert_eq!(found["nameWithOwner"], "acme/web");
    assert_eq!(found["sshUrl"], wanted["answer"]["ok"]["sshUrl"]);
    let refused = repositories.lookup(&asked("acme/none")).await;
    let refused = format!("{:?}", refused.unwrap_err());
    assert!(
        refused.contains("Repository acme/none was not found"),
        "{refused}"
    );

    // Signed out: the sentence for every other failure.
    let url = wanted["asked"][0]["url"].as_str().unwrap();
    home.stand.answers("GET", url, 401, "{}");
    let refused = repositories.lookup(&asked("acme/web")).await.unwrap_err();
    assert_eq!(
        refused["detail"],
        "The source control operation could not be completed."
    );
}

#[tokio::test]
async fn a_checkout_fetches_the_branch_and_tracks_it() {
    let cases = recorded();
    let home = Home::new(SSH, Stand::recorded(&cases)).await;
    let lookup = home.lookup();
    lookup.check_out(&home.cwd(), "4").await.unwrap();
    assert_eq!(home.read(&["branch", "--show-current"]), "feature/4");
    let upstream = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    assert_eq!(home.read(&upstream), "origin/feature/4");
    assert_eq!(home.stand.take(), theirs(case(&cases, "a checkout")));
    // Held already: fetched and switched to again.
    home.read(&["switch", "-q", "main"]);
    lookup.check_out(&home.cwd(), "4").await.unwrap();
    assert_eq!(home.read(&["branch", "--show-current"]), "feature/4");
    home.stand.take();

    lookup.check_out(&home.cwd(), "3").await.unwrap();
    assert_eq!(home.read(&["branch", "--show-current"]), "pr-3/feature/3");
    assert_eq!(home.read(&upstream), "gitcafe/feature/3");
    let fork = home.read(&["config", "--get", "remote.gitcafe.url"]);
    assert_eq!(fork, "ssh@git.cafe:fork-owner/web.git");
    assert_eq!(
        home.stand.take(),
        theirs(case(&cases, "a checkout of a fork"))
    );
}

#[tokio::test]
async fn a_forks_remote_is_https_where_the_checkouts_is() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    // The test allows no https, so the fetch after it fails.
    let refused = home.lookup().check_out(&home.cwd(), "3").await;
    let detail = refused.unwrap_err().detail;
    assert_eq!(detail, "Could not check out the GitCafe pull request.");
    let fork = home.read(&["config", "--get", "remote.gitcafe.url"]);
    let ran = &case(&cases, "a checkout of a fork")["ran"];
    assert_eq!(json!(fork), ran[0][1]["url"]);
}

#[tokio::test]
async fn a_branch_of_the_persons_own_is_only_moved_forward_and_keeps_its_upstream() {
    let cases = recorded();
    let home = Home::new(SSH, Stand::recorded(&cases)).await;
    let lookup = home.lookup();
    home.read(&["branch", "-q", "--track", "feature/4", "main"]);
    // A commit on the pull request's branch that is not here yet.
    let moved = |message: &str| {
        let commit = home.read(&["commit-tree", "-p", "main", "-m", message, "main^{tree}"]);
        let bare = home.fake.dir.path().join("hosted/acme/web.git");
        let to = format!("{commit}:refs/heads/feature/4");
        home.read(&["push", "-q", "-f", &bare.display().to_string(), &to]);
        commit
    };
    let theirs = moved("theirs");
    lookup.check_out(&home.cwd(), "4").await.unwrap();
    assert_eq!(home.read(&["rev-parse", "HEAD"]), theirs);
    let upstream = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    assert_eq!(home.read(&upstream), "main");

    home.read(&["commit", "-q", "--allow-empty", "-m", "mine"]);
    let mine = home.read(&["rev-parse", "HEAD"]);
    home.read(&["switch", "-q", "main"]);
    moved("theirs again");
    let refused = lookup.check_out(&home.cwd(), "4").await;
    assert!(refused.is_err());
    assert_eq!(home.read(&["rev-parse", "feature/4"]), mine);
    assert_eq!(home.read(&upstream), "main");
}

/// `origin` is on GitHub, the branch on a `GitCafe` remote.
#[tokio::test]
async fn a_branch_on_a_gitcafe_remote_is_looked_up_there() {
    let cases = recorded();
    let home = Home::new("https://github.com/acme/web.git", Stand::recorded(&cases)).await;
    home.read(&["remote", "add", "cafe", HTTPS]);
    let mut head = head("feature/4", "acme");
    head.remote_name = Some("cafe".to_owned());
    let (cwd, lookup) = (home.cwd(), home.lookup());
    let found = lookup.open_pull_request(&cwd, &head, None).await;
    let found = found.unwrap().expect("the recorded one");
    assert!(found.url.starts_with("https://git.cafe/acme/web/pull"));
}

#[tokio::test]
async fn an_address_in_a_github_checkout_is_fetched_over_https() {
    let cases = recorded();
    let home = Home::new("git@github.com:acme/web.git", Stand::recorded(&cases)).await;
    // The test allows no https, so the fetch after it fails.
    let address = "https://git.cafe/acme/web/pull/4";
    let refused = home.lookup().check_out(&home.cwd(), address).await;
    assert!(refused.is_err());
    let added = home.read(&["config", "--get", "remote.gitcafe.url"]);
    assert_eq!(added, HTTPS);
}

#[tokio::test]
async fn a_page_of_an_unknown_host_is_refused_and_nobody_is_asked() {
    let cases = recorded();
    let home = Home::new(HTTPS, Stand::recorded(&cases)).await;
    let address = "https://example.com/a/b/pull/3";
    let refused = home.lookup().pull_request(&home.cwd(), address).await;
    assert_eq!(
        refused.unwrap_err().detail,
        "A GitCafe pull request is a number or a git.cafe pull request URL."
    );
    assert_eq!(home.stand.take(), []);
}
