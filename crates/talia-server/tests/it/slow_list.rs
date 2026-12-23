//! The thread list of a client that reads nothing for a while, or was away, over a
//! real socket, while another one writes. It ends with what a new client gets.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_contracts_rpc::{OrchestrationDispatchCommandRpc, ProjectsMutateRpc};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::client::Client;
use crate::server::{Home, SECRET, Server};

const THREADS: usize = 60;
/// Upstream's limit is 1,000 events, for a buffer and for a replay.
const CHANGES: usize = 1_200;
/// Those that go on changing.
const BUSY: usize = 7;

/// The rows a client holds.
#[derive(Debug, Default, PartialEq)]
struct List {
    threads: BTreeMap<String, Value>,
    projects: BTreeMap<String, Value>,
}

/// What a stream sent so far.
#[derive(Default)]
struct Seen {
    list: List,
    sequence: i64,
    kinds: BTreeMap<String, usize>,
}

fn by_id(rows: &Value) -> BTreeMap<String, Value> {
    let rows = rows.as_array().expect("rows").iter();
    rows.map(|row| (row["id"].as_str().expect("an id").to_owned(), row.clone()))
        .collect()
}

impl Seen {
    fn apply(&mut self, item: &Value) {
        // One that only says which repositories were looked up has no threads to take.
        let kind = match item.get("resolvedRepositoryIdentityRoots") {
            Some(_) => "identities",
            None => item["kind"].as_str().expect("a kind"),
        };
        *self.kinds.entry(kind.to_owned()).or_default() += 1;
        if let Some(sequence) = item["sequence"].as_i64() {
            assert!(sequence >= self.sequence, "{item} after {}", self.sequence);
            self.sequence = sequence;
        }
        let id = |of: &str| item[of].as_str().expect("an id").to_owned();
        match kind {
            "snapshot" => {
                let snapshot = &item["snapshot"];
                self.sequence = snapshot["snapshotSequence"].as_i64().expect("a sequence");
                self.list = List {
                    threads: by_id(&snapshot["threads"]),
                    projects: by_id(&snapshot["projects"]),
                };
            }
            "thread.updated" => {
                let thread = item["thread"].clone();
                let id = thread["id"].as_str().expect("an id").to_owned();
                self.list.threads.insert(id, thread);
            }
            "thread.removed" => drop(self.list.threads.remove(&id("threadId"))),
            "project.updated" => {
                let project = item["project"].clone();
                let id = project["id"].as_str().expect("an id").to_owned();
                self.list.projects.insert(id, project);
            }
            "project.removed" => drop(self.list.projects.remove(&id("projectId"))),
            "synchronized" | "identities" => {}
            other => panic!("{other}: {item}"),
        }
    }

    fn count(&self, kind: &str) -> usize {
        self.kinds.get(kind).copied().unwrap_or(0)
    }

    /// Applies the next chunk.
    async fn read(&mut self, client: &mut Client, id: &str) {
        let message = client.next(id).await;
        let items = message["values"].as_array();
        let items = items.unwrap_or_else(|| panic!("the stream ended: {message}"));
        for item in items {
            self.apply(item);
        }
    }

    async fn read_to(&mut self, client: &mut Client, id: &str, sequence: i64) {
        while self.sequence < sequence {
            self.read(client, id).await;
        }
    }
}

const SUBSCRIBE: &str = "orchestration.subscribeShell";

async fn fresh(server: &Server) -> Seen {
    let mut client = Client::connect(server).await;
    let id = client.request(SUBSCRIBE, json!({})).await;
    let mut seen = Seen::default();
    seen.read(&mut client, &id).await;
    seen
}

async fn project(client: &mut Client, mutation: Value) {
    let made = client.call::<ProjectsMutateRpc>(mutation).await;
    assert!(made.is_some(), "{}", client.report);
}

async fn dispatch(client: &mut Client, command: Value) {
    let made = client.call::<OrchestrationDispatchCommandRpc>(command);
    let is_made = made.await.is_some();
    assert!(is_made, "{}", client.report);
}

async fn create(client: &mut Client, thread: &str) {
    let command = json!({
        "type": "thread.create", "createdBy": "user", "creationSource": "web",
        "commandId": format!("create-{thread}"), "threadId": thread, "projectId": "project-0",
        "title": format!("Made up {thread}"),
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null,
    });
    dispatch(client, command).await;
}

/// More changes than a buffer or a replay takes, of a few threads, and one of each
/// other kind among them.
async fn write(client: &mut Client, round: &str) {
    for number in 0..CHANGES {
        let thread = format!("thread-{}", number % BUSY);
        let command = json!({
            "type": "thread.metadata.update", "threadId": thread,
            "commandId": format!("{round}-title-{number}"),
            "title": format!("{round}, title {number}"),
        });
        dispatch(client, command).await;
        if number == CHANGES / 2 {
            create(client, &format!("{round}-new")).await;
            for (kind, thread) in [("thread.delete", 10), ("thread.archive", 20)] {
                let thread = format!(
                    "{}-{thread}",
                    if round == "first" { "thread" } else { "more" }
                );
                let command = json!({
                    "type": kind, "threadId": thread, "commandId": format!("{round}-{kind}"),
                });
                dispatch(client, command).await;
            }
            let renamed = json!({
                "type": "project.update", "commandId": format!("{round}-project"),
                "projectId": "project-0", "title": format!("Project, {round}"),
            });
            project(client, renamed).await;
        }
    }
}

/// `GET /api/orchestration/shell` with the sequence a client has.
async fn resume_from(server: &Server, sequence: i64) -> Value {
    let host = server.origin.trim_start_matches("http://");
    let request = format!(
        "GET /api/orchestration/shell?resumeFrom={sequence} HTTP/1.1\r\nhost: {host}\r\n\
         authorization: Bearer {SECRET}\r\nx-t3-orchestration-protocol: 2\r\n\
         connection: close\r\n\r\n"
    );
    let mut socket = TcpStream::connect(host).await.expect("a socket");
    socket
        .write_all(request.as_bytes())
        .await
        .expect("a request");
    let mut answer = String::new();
    socket.read_to_string(&mut answer).await.expect("an answer");
    let (_, body) = answer.split_once("\r\n\r\n").expect("a head");
    serde_json::from_str(body).unwrap_or_else(|error| panic!("{error}: {answer}"))
}

#[tokio::test]
async fn a_client_that_was_slow_or_away_gets_the_newest_of_each_thread() {
    let home = Home::new();
    let server = Server::start(&home).await;
    let mut writer = Client::connect(&server).await;
    let folder = home.path().join("made-up");
    std::fs::create_dir(&folder).expect("a folder");
    let made = json!({
        "type": "project.create", "commandId": "create-project", "projectId": "project-0",
        "title": "Project", "workspaceRoot": folder.display().to_string(),
    });
    project(&mut writer, made).await;
    for number in 0..THREADS {
        create(&mut writer, &format!("thread-{number}")).await;
        create(&mut writer, &format!("more-{number}")).await;
    }

    // It takes the list, and then reads nothing: not even an acknowledgement comes.
    let mut slow = Client::connect(&server).await;
    let id = slow.request(SUBSCRIBE, json!({})).await;
    let mut seen = Seen::default();
    seen.read(&mut slow, &id).await;
    let before = seen.sequence;
    write(&mut writer, "first").await;
    let expected = fresh(&server).await;
    seen.read_to(&mut slow, &id, expected.sequence).await;
    assert_eq!(expected.list.threads.len(), 2 * THREADS - 1);
    assert_eq!(seen.list, expected.list);
    // One chunk was on its way, the rest waited: far fewer rows than changes.
    assert_eq!(seen.count("snapshot"), 1, "{:?}", seen.kinds);
    assert!(seen.count("thread.updated") < 100, "{:?}", seen.kinds);

    // One that was away since the first list, as a laptop that slept.
    let mut back = Client::connect(&server).await;
    let mut away = Seen::default();
    let answer = resume_from(&server, before).await;
    assert_eq!(answer, json!({ "resumable": true }));
    let resume = json!({
        "afterSequence": before, "requestCompletionMarker": true, "httpSnapshotFallback": true,
    });
    let id = back.request(SUBSCRIBE, resume).await;
    away.read(&mut back, &id).await;
    assert_eq!(away.count("synchronized"), 1);
    assert_eq!(away.count("thread.updated"), BUSY + 1, "{:?}", away.kinds);
    assert_eq!(away.count("thread.removed"), 2);
    for (id, thread) in &away.list.threads {
        assert_eq!(Some(thread), expected.list.threads.get(id));
    }
    assert_eq!(away.list.projects, expected.list.projects);

    // It goes on from there, also when it is slow again.
    write(&mut writer, "second").await;
    let expected = fresh(&server).await;
    away.read_to(&mut back, &id, expected.sequence).await;
    for (id, thread) in &away.list.threads {
        assert_eq!(Some(thread), expected.list.threads.get(id));
    }
    seen.read_to(&mut slow, "1", expected.sequence).await;
    assert_eq!(seen.list, expected.list);

    // More rows changed than a new list has, and more than a replay takes.
    let answer = resume_from(&server, 0).await;
    assert!(answer.get("threads").is_some(), "{answer}");
    server.stop().await;
}
