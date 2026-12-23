//! Against the requests upstream's own fetch made
//! (`tests/upstream/media-gitlab.mjs`): where it went, which of them carried
//! the token, and what came back. No host and no login is real.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::{FutureExt as _, StreamExt as _};
use hyper::header::{AUTHORIZATION, HeaderMap};
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_kernel::{Cause, HostMediaAnswer, HostMediaRequest, cause};
use talia_prims::ManualClock;
use url::Url;

use super::super::glab::Tokens;
use super::super::{Account, Fetcher, Hop, Login, claimed};
use super::{Logins, media_url};

const RECORDED: &str = include_str!("../../tests/upstream/expected/media-gitlab.json");

/// The hosts and the login of one case, and what was asked of them.
#[derive(Default)]
struct World {
    token: Option<String>,
    routes: Value,
    answered: Mutex<HashMap<String, usize>>,
    requests: Mutex<Vec<Value>>,
    asked: Mutex<Vec<String>>,
    forgotten: Mutex<Vec<String>>,
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[async_trait]
impl Hop for World {
    async fn get(&self, url: &Url, headers: HeaderMap) -> Result<HostMediaAnswer, Cause> {
        let authorization = headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        let others: BTreeMap<&str, &str> = headers
            .iter()
            .filter(|(name, _)| **name != AUTHORIZATION)
            .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
            .collect();
        locked(&self.requests).push(json!({
            "url": url.as_str(),
            "authorization": authorization,
            "headers": others,
        }));
        let mut answered = locked(&self.answered);
        let count = answered.entry(url.to_string()).or_default();
        let answers = self.routes[url.as_str()].as_array();
        let answer =
            answers.and_then(|answers| answers.get(*count).or_else(|| answers.last()).cloned());
        *count += 1;
        let answer = answer.ok_or_else(|| cause(format!("nobody answers {url}")))?;
        let headers = answer["headers"].as_object().into_iter().flatten();
        Ok(HostMediaAnswer {
            status: u16::try_from(answer["status"].as_u64().unwrap_or(0)).unwrap_or(0),
            headers: headers
                .map(|(name, value)| (name.clone(), text(value)))
                .collect(),
            body: futures_util::stream::iter([Ok(b"x".to_vec())]).boxed(),
        })
    }
}

/// No GitHub login: nothing here is GitHub's.
#[async_trait]
impl Account for World {
    async fn login(&self, _: Option<&str>) -> Option<Login> {
        None
    }

    async fn render(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

#[async_trait]
impl Logins for World {
    async fn token(&self, host: &str) -> Option<Arc<str>> {
        locked(&self.asked).push(host.to_owned());
        self.token.as_deref().map(Arc::from)
    }

    async fn forget(&self, host: &str) {
        locked(&self.forgotten).push(host.to_owned());
    }
}

#[tokio::test]
async fn asks_gitlab_as_upstream_does() {
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording");
    let cases = recorded["cases"].as_array().expect("cases");
    assert!(cases.len() >= 15);
    for case in cases {
        let name = text(&case["name"]);
        let world = Arc::new(World {
            token: case["token"].as_str().map(str::to_owned),
            routes: case["routes"].clone(),
            ..World::default()
        });
        let headers = case["headers"].as_object().into_iter().flatten();
        let request = HostMediaRequest {
            url: text(&case["url"]),
            headers: headers
                .map(|(name, value)| (name.clone(), text(value)))
                .collect(),
            repository: None,
            cwd: String::new(),
        };
        let clock = Arc::new(ManualClock::at(0));
        let fetcher = Fetcher::new(world.clone(), world.clone(), clock).with_gitlab(world.clone());
        // Nothing but a claimed address reaches the fetcher of a server; the
        // recording also has one that upstream's own fetch turns down.
        let answer = match media_url(&request.url) {
            Some(_) => fetcher.fetch(&request).await,
            None => fetcher.fetch_upload(world.as_ref(), &request).await,
        }
        .expect(&name);
        let status = answer.map(|answer| answer.status);
        assert_eq!(json!(status), case["status"], "{name}");
        assert_eq!(json!(*locked(&world.requests)), case["requests"], "{name}");
        assert_eq!(json!(*locked(&world.asked)), case["asked"], "{name}");
        assert_eq!(
            json!(*locked(&world.forgotten)),
            case["forgotten"],
            "{name}"
        );
    }
}

#[test]
fn takes_the_uploads_upstream_takes() {
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recording");
    for case in recorded["claimed"].as_array().expect("addresses") {
        let address = text(&case["address"]);
        let ours = media_url(&address).map(|media| {
            json!({
                "fetchUrl": media.fetch_url,
                "fileName": media.file_name,
                "immutable": media.immutable,
            })
        });
        assert_eq!(json!(ours), case["media"], "{address}");
    }
}

#[test]
fn takes_no_upload_while_gitlab_is_switched_off() {
    let upload = "https://gitlab.com/g/p/uploads/0123456789abcdef0123456789abcdef/a.png";
    let settings = |hosts: Value| {
        let settings = json!({ "sourceControlHosts": hosts });
        serde_json::from_value::<ServerSettings>(settings).expect("settings")
    };
    assert!(claimed(&settings(json!({})), upload).is_some());
    let off = settings(json!({ "gitlab": { "enabled": false } }));
    assert!(claimed(&off, upload).is_none());
    // A file of GitHub under a folder named like GitLab's stays GitHub's.
    let file = "https://github.com/o/r/blob/main/uploads/0123456789abcdef0123456789abcdef/a.png";
    let raw = claimed(&off, file).expect("GitHub's");
    assert!(
        raw.fetch_url
            .starts_with("https://raw.githubusercontent.com/")
    );
}

/// `Tokens` over a `glab` made of `script`, which finds its own folder in
/// `$here`; every call is noted in `calls`.
fn scripted(here: &Path, script: &str, set: &[(&str, &str)]) -> Tokens {
    let start = "#!/bin/sh\nhere=$(dirname \"$0\")\necho \"$*\" >> \"$here/calls\"\n";
    let path = here.join("glab");
    std::fs::write(&path, format!("{start}{script}")).expect("written");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("set");
    let rest = std::env::var("PATH").unwrap_or_default();
    let mut env = HashMap::from([("PATH".to_owned(), format!("{}:{rest}", here.display()))]);
    env.extend(
        set.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
    );
    Tokens::new(env, here.to_owned(), Arc::new(ManualClock::at(0)))
}

fn calls(here: &Path) -> String {
    std::fs::read_to_string(here.join("calls")).unwrap_or_default()
}

/// A `glab` that knows the login of `gitlab.corp.example` alone and, asked
/// about any other host, answers its top level token as the real one does.
const ONE_LOGIN: &str = r#"case "$*" in
"config get token --host gitlab.corp.example") echo own ;;
"config get token"*) echo top ;;
"config get is_oauth2"*) echo false ;;
"auth status"*) printf 'gitlab.corp.example\n  logged in\n' ;;
esac
"#;

#[tokio::test]
async fn only_the_token_stored_for_a_host_leaves_for_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let here = folder.path();
    let tokens = scripted(here, ONE_LOGIN, &[]);

    let own = tokens.token("GitLab.Corp.Example").await;
    assert_eq!(own.as_deref(), Some("own"), "{}", calls(here));
    // The top level token is what `glab` says for a host it does not know.
    assert_eq!(tokens.token("evil.example").await, None, "{}", calls(here));

    // What was said is kept; a refused token is asked for again.
    let asked = calls(here);
    assert_eq!(
        tokens.token("gitlab.corp.example").await.as_deref(),
        Some("own")
    );
    assert_eq!(calls(here), asked);
    tokens.forget("gitlab.corp.example").await;
    assert_eq!(
        tokens.token("gitlab.corp.example").await.as_deref(),
        Some("own")
    );
    assert_ne!(calls(here), asked);
}

#[tokio::test]
async fn a_glab_that_dies_or_fails_sends_no_token_to_a_stranger() {
    for end in ["kill -9 $$", "exit 1"] {
        let folder = tempfile::tempdir().expect("a folder");
        let script = format!(
            r#"case "$*" in
"config get token") {end} ;;
"config get token"*) echo top ;;
"config get is_oauth2"*) echo false ;;
"auth status"*) printf 'gitlab.corp.example\n  logged in\n' ;;
esac
"#
        );
        let tokens = scripted(folder.path(), &script, &[]);
        let said = tokens.token("evil.example").await;
        assert_eq!(said, None, "{end}: {}", calls(folder.path()));
    }
}

#[tokio::test]
async fn glab_is_not_shown_the_environments_tokens() {
    let folder = tempfile::tempdir().expect("a folder");
    // The real one hands these to whichever host it is asked about.
    let script = format!(
        r#"if [ -n "$GITLAB_TOKEN$GITLAB_ACCESS_TOKEN$OAUTH_TOKEN$CI_JOB_TOKEN" ] ||
    [ "$GLAB_ENABLE_CI_AUTOLOGIN" != false ]; then
    echo ambient
    exit
fi
{ONE_LOGIN}"#
    );
    let set = [
        ("GITLAB_TOKEN", "ambient"),
        ("GITLAB_ACCESS_TOKEN", "ambient"),
        ("OAUTH_TOKEN", "ambient"),
        ("CI_JOB_TOKEN", "ambient"),
        ("GLAB_ENABLE_CI_AUTOLOGIN", "true"),
    ];
    let tokens = scripted(folder.path(), &script, &set);
    let own = tokens.token("gitlab.corp.example").await;
    assert_eq!(own.as_deref(), Some("own"), "{}", calls(folder.path()));
}

#[tokio::test]
async fn a_host_that_hangs_holds_up_no_other_and_outlives_its_client() {
    let folder = tempfile::tempdir().expect("a folder");
    let here = folder.path();
    let gate = here.join("gate");
    let made = std::process::Command::new("mkfifo").arg(&gate).status();
    assert!(made.expect("mkfifo").success());
    // The first question about the slow host waits until the gate is opened.
    let script = r#"case "$*" in
"config get token --host slow.example")
    [ -e "$here/open" ] || read -r _ < "$here/gate"
    : > "$here/open"
    echo slow ;;
"config get token --host"*) echo "$5" ;;
"config get token") echo top ;;
"config get is_oauth2"*) echo false ;;
esac
"#;
    let tokens = scripted(here, script, &[]);
    let fast = tokens.token("fast.example").await;
    assert_eq!(fast.as_deref(), Some("fast.example"));

    // The question is under way, and its client leaves.
    let left = tokens.token("slow.example").now_or_never();
    assert_eq!(left, None);
    let fast = tokens.token("fast.example").await;
    assert_eq!(fast.as_deref(), Some("fast.example"));
    let other = tokens.token("other.example").await;
    assert_eq!(other.as_deref(), Some("other.example"));

    // Opening waits for the reader: the `glab` of the client that left.
    let opened = tokio::task::spawn_blocking(move || std::fs::write(gate, "go\n"));
    opened.await.expect("joined").expect("opened");
    let slow = tokens.token("slow.example").await;
    assert_eq!(slow.as_deref(), Some("slow"), "{}", calls(here));
    // The token, the kind of login and the token again: asked about once.
    let asked = calls(here).matches("--host slow.example\n").count();
    assert_eq!(asked, 3, "{}", calls(here));
}
