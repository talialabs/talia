//! `pull_request_create` through the whole server: a repository with a push
//! hook, a thread below full access, the question on the web page, and the push
//! and the request only once the person says yes. `gh` is a stand-in whose
//! socket setting leads to the GitHub this test plays.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use serde_json::{Value, json};

use super::delegated::{records, said};
use super::restarts::stored_until;
use super::{PROJECT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server, command, path};

const URL: &str = "https://github.com/Acme/App/pull/7";

/// The pull requests the server asked the host to make.
type Made = Arc<Mutex<Vec<Value>>>;

/// The pull request made with `asked`, as GraphQL lists it.
fn node(asked: &Value) -> Value {
    json!({"number": 7, "url": URL, "title": asked["title"], "state": "OPEN",
        "isDraft": false, "mergedAt": null, "closedAt": null,
        "updatedAt": "2026-01-01T00:00:00Z", "isCrossRepository": false,
        "baseRefName": asked["base"], "headRefName": asked["head"],
        "headRefOid": "0".repeat(40),
        "headRepository": {"name": "App", "nameWithOwner": "Acme/App"},
        "headRepositoryOwner": {"__typename": "Organization", "login": "Acme"}})
}

fn answer(method: &str, path: &str, body: &Value, made: &Made) -> (StatusCode, Value) {
    let repository = json!({"id": 1, "full_name": "Acme/App", "name": "App",
        "owner": {"login": "Acme", "type": "Organization"}, "default_branch": "main",
        "html_url": "https://github.com/Acme/App", "ssh_url": "git@github.com:Acme/App.git"});
    // GitHub reads a repository's name in either case.
    let route = path
        .split('?')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match (method, route.as_str()) {
        // The open pull requests of a head branch: what was made here.
        ("POST", "/graphql") => {
            let listed: Vec<Value> = made
                .lock()
                .expect("the requests")
                .iter()
                .map(node)
                .collect();
            let mut data = serde_json::Map::new();
            let asked = body["variables"].as_object().into_iter().flatten();
            for alias in asked.filter_map(|(name, _)| name.strip_suffix("_head")) {
                let found = json!({"pullRequests": {"nodes": listed}});
                data.insert(format!("{alias}_repository"), found);
            }
            data.insert("rateLimit".to_owned(), json!({"cost": 1}));
            (StatusCode::OK, json!({ "data": data }))
        }
        ("GET", "/repos/acme/app") => (StatusCode::OK, repository),
        ("GET", "/repos/acme/app/pulls") => (StatusCode::OK, json!([])),
        ("POST", "/repos/acme/app/pulls") => {
            made.lock().expect("the requests").push(body.clone());
            let pull = json!({"number": 7, "html_url": URL, "title": body["title"],
                "state": "open", "draft": false, "merged_at": null, "closed_at": null,
                "updated_at": "2026-01-01T00:00:00Z",
                "base": {"ref": body["base"], "repo": repository},
                "head": {"ref": body["head"], "sha": "0".repeat(40), "repo": repository}});
            (StatusCode::CREATED, pull)
        }
        _ => (StatusCode::NOT_FOUND, json!({"message": "Not Found"})),
    }
}

async fn serve(State(made): State<Made>, request: Request) -> impl IntoResponse {
    let method = request.method().to_string();
    let path = request.uri().to_string();
    let body = to_bytes(request.into_body(), usize::MAX)
        .await
        .expect("a body");
    let body = serde_json::from_slice(&body).unwrap_or_default();
    let (status, body) = answer(&method, &path, &body, &made);
    let json = [(header::CONTENT_TYPE, "application/json")];
    (status, json, body.to_string())
}

/// `gh`, signed in, and the GitHub behind its socket.
fn github(home: &Home) -> (PathBuf, Made) {
    let socket = home.path().join("gh.sock");
    let listener = tokio::net::UnixListener::bind(&socket).expect("a socket");
    let made = Made::default();
    let app = Router::new().fallback(serve).with_state(made.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).expect("a folder");
    let script = format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n  \"auth token\") echo test-token ;;\n  \"config get\")\n    \
         case \"$3\" in\n      user) echo octo ;;\n      http_unix_socket) echo '{}' ;;\n      \
         *) exit 1 ;;\n    esac ;;\n  *) exit 1 ;;\nesac\n",
        socket.display()
    );
    std::fs::write(bin.join("gh"), script).expect("the stand-in");
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(bin.join("gh"), mode).expect("it runs");
    (bin, made)
}

/// The project on a branch of its own, whose pushes go to a repository next to
/// it and run a hook that writes to `ran`.
fn repository(home: &Home, ran: &Path) {
    let script = format!(
        "git init -q -b main && echo one > one.txt && git add . && git commit -qm One
         git init -q --bare ../remote.git
         git remote add origin https://github.com/Acme/App.git
         git remote set-url --push origin \"$(cd ../remote.git && pwd)\"
         git push -q origin main
         git checkout -qb feature && echo two > two.txt && git add . && git commit -qm Two
         printf '#!/bin/sh\\necho ran >> %s\\n' '{}' > .git/hooks/pre-push
         chmod +x .git/hooks/pre-push",
        ran.display()
    );
    let made = Command::new("/bin/sh")
        .args(["-euc", &script])
        .current_dir(home.project())
        .env("HOME", home.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@localhost")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@localhost")
        .status()
        .expect("a shell");
    assert!(made.success());
}

/// Whether the push has arrived.
fn pushed(home: &Home) -> bool {
    let reference = home.path().join("remote.git/refs/heads/feature");
    reference.exists()
}

/// Has the agent call the tool, answers the card it brings up with `decision`
/// and returns what the agent read.
async fn create(
    path: &mut Steps<'_>,
    watch: &mut Watch<'_>,
    name: &str,
    decision: &str,
    ran: &Path,
) -> String {
    let arguments = json!({"title": "Add two", "body": "Two.", "stack": false});
    let prompt = format!(
        "call asking pull_request_create {}",
        talia_json::stringify(&arguments)
    );
    let run = path.send(name, &prompt).await;
    let open = |stored: &Stored| {
        let mut requests = records(stored, &["runtime-request.updated"]);
        requests.retain(|request| request["status"] == "pending");
        requests.pop()
    };
    // The card is stored after the request it is for.
    let carded = |stored: &Stored| {
        let mut items = records(stored, &["turn-item.updated"]).into_iter();
        items.any(|item| item["type"] == "approval_request")
    };
    let asked = |stored: &Stored| open(stored).is_some() && carded(stored);
    let stored = stored_until(path, watch, "question", asked).await;
    let request = open(&stored).expect("a request");

    // Nothing has run and nothing has left while the person reads.
    let mut cards = records(&stored, &["turn-item.updated"]);
    cards.retain(|item| item["type"] == "approval_request");
    let card = cards.pop().expect("a card");
    assert_eq!(card["pushHooks"]["branch"], "feature", "{card}");
    assert_eq!(card["pushHooks"]["files"], json!([".git/hooks/pre-push"]));
    assert_eq!(card.get("appName"), None, "{card}");
    assert!(!ran.exists() && !pushed(path.home));

    path.dispatch(json!({
        "type": "runtime-request.respond", "commandId": format!("command-answer-{name}"),
        "threadId": THREAD, "requestId": request["id"], "decision": decision,
        "createdBy": "user", "creationSource": "web",
    }))
    .await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    let answers = said(&watch.items);
    let answer = answers
        .iter()
        .rev()
        .find_map(|it| it.strip_prefix("pull_request_create returned: "));
    answer
        .unwrap_or_else(|| panic!("{}", path.trouble()))
        .to_owned()
}

#[tokio::test]
async fn an_agent_s_pull_request_runs_push_hooks_once_the_person_agrees() {
    let home = Home::new();
    use_fake_claude(&home);
    let ran = home.path().join("ran");
    repository(&home, &ran);
    let (bin, made) = github(&home);
    let mut command = command(&home);
    command
        .env("PATH", format!("{}:{}", bin.display(), path()))
        // No fetch of the made-up address leaves the machine.
        .env("GIT_ALLOW_PROTOCOL", "file");
    let server = Server::spawn(command).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.dispatch(json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": "command-thread", "threadId": THREAD, "projectId": PROJECT,
        "title": "A thread",
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "approval-required", "interactionMode": "default",
        "branch": null, "worktreePath": null,
    }))
    .await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let declined = create(&mut path, &mut watch, "one", "decline", &ran).await;
    assert!(declined.contains("declined to run"), "{declined}");
    assert!(!ran.exists() && !pushed(&home));
    assert_eq!(made.lock().unwrap().len(), 0);

    let opened = create(&mut path, &mut watch, "two", "accept", &ran).await;
    assert!(opened.contains(URL), "{opened}\n{}", path.trouble());
    assert_eq!(
        std::fs::read_to_string(&ran).expect("the hook ran"),
        "ran\n"
    );
    assert!(pushed(&home));
    assert_eq!(made.lock().unwrap()[0]["head"], "feature");

    drop(watch);
    drop(path);
    server.stop().await;
}
