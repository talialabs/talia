//! Repository identities in the stream, against what upstream's own functions
//! make of the same projects (`upstream/identities.mjs`).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use futures_util::stream::{self, BoxStream, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed};
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::Cause;
use talia_kernel::testing::FakeSink;
use talia_shell::{Form, ProjectChange, ProjectShells, ShellReader, Trims};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::fixture::{Filled, projects};

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Projects whose lookups and changes the test makes.
#[derive(Default)]
struct Looked {
    listed: Mutex<Vec<OrchestrationProjectShell>>,
    resolved: Mutex<Vec<String>>,
    resolutions: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    changes: Mutex<Option<mpsc::UnboundedReceiver<ProjectChange>>>,
}

#[async_trait]
impl ProjectShells for Looked {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(locked(&self.listed).clone())
    }

    fn changes(&self, _: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        match locked(&self.changes).take() {
            Some(mut changes) => stream::poll_fn(move |cx| changes.poll_recv(cx))
                .map(Ok)
                .boxed(),
            None => stream::pending().boxed(),
        }
    }

    async fn enriched(&self) -> Result<(Vec<OrchestrationProjectShell>, Vec<String>), Cause> {
        let resolved = locked(&self.resolved).clone();
        Ok((self.list().await?, resolved))
    }

    fn identify_known(&self, project: &mut OrchestrationProjectShell) {
        let listed = locked(&self.listed);
        if let Some(known) = listed
            .iter()
            .find(|it| it.workspace_root == project.workspace_root)
        {
            project.repository_identity = known.repository_identity.clone();
        }
    }

    fn resolutions(&self) -> BoxStream<'static, String> {
        match locked(&self.resolutions).take() {
            Some(mut roots) => stream::poll_fn(move |cx| roots.poll_recv(cx)).boxed(),
            None => stream::pending().boxed(),
        }
    }
}

struct Channel(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Channel {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/identities.json"
    ))?)
}

/// Upstream's item as this store, which holds no event, numbers it.
fn numbered(item: &Value) -> Value {
    let mut item = item.clone();
    if let Some(sequence) = item.pointer_mut("/snapshot/snapshotSequence") {
        *sequence = json!(0);
    }
    item
}

struct Client {
    resolve: mpsc::UnboundedSender<String>,
    change: mpsc::UnboundedSender<ProjectChange>,
    items: mpsc::UnboundedReceiver<Value>,
    projects: Arc<Looked>,
    _filled: Filled,
}

impl Client {
    async fn subscribe(payload: Value) -> Result<Self> {
        let fixture = recorded()?;
        let filled = Filled::new(&json!([])).await?;
        let (resolve, resolutions) = mpsc::unbounded_channel();
        let (change, changes) = mpsc::unbounded_channel();
        let looked = Arc::new(Looked {
            listed: Mutex::new(projects(&fixture["projects"])?),
            resolved: Mutex::new(serde_json::from_value(fixture["resolved"].clone())?),
            resolutions: Mutex::new(Some(resolutions)),
            changes: Mutex::new(Some(changes)),
        });
        let app = filled.app(&FakeSink::default(), Arc::clone(&looked) as _)?;
        let (send, items) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let request = RpcRequest::local("orchestration.subscribeShell", payload);
            let done: Result<(), RpcError> = app.rpc.stream(request, &mut Channel(send)).await;
            done
        });
        Ok(Self {
            resolve,
            change,
            items,
            projects: looked,
            _filled: filled,
        })
    }

    async fn next(&mut self) -> Result<Value> {
        self.items.recv().await.context("the stream ended")
    }

    async fn resolve(&mut self, root: &str) -> Result<()> {
        self.resolve.send(root.to_owned())?;
        // Longer than a batch waits, so what follows is a batch of its own.
        tokio::time::sleep(Duration::from_millis(200)).await;
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn a_snapshot_holds_what_is_known_and_frames_follow() -> Result<()> {
    let fixture = recorded()?;
    let theirs = fixture["sent"].as_array().context("items")?;
    let mut client = Client::subscribe(json!({})).await?;
    for expected in &theirs[..2] {
        assert_eq!(client.next().await?, numbered(expected));
    }

    *locked(&client.projects.listed) = projects(&fixture["later"])?;
    let root = "/work/unasked";
    client.resolve(root).await?;
    assert_eq!(client.next().await?, numbered(&theirs[2]));

    // The same again tells nobody anything; after a project changed it does.
    client.resolve(root).await?;
    let project = projects(&fixture["projects"])?.remove(1);
    client.change.send(ProjectChange {
        sequence: 8,
        project_id: project.id.as_str().to_owned(),
        project: Some(project),
    })?;
    assert_eq!(client.next().await?, theirs[3]);
    client.resolve(root).await?;
    assert_eq!(client.next().await?, numbered(&theirs[4]));
    Ok(())
}

/// A project changes before its repository is looked up, and the lookup ends
/// `lookup` later: the two frames that are sent for it, and how long after the
/// change each came.
async fn after_a_change(lookup: u64) -> Result<Vec<(Value, u128)>> {
    let fixture = recorded()?;
    let mut client = Client::subscribe(json!({})).await?;
    for _ in 0..2 {
        client.next().await?;
    }
    let project = projects(&fixture["projects"])?.remove(2);
    let changed = Instant::now();
    client.change.send(ProjectChange {
        sequence: 8,
        project_id: project.id.as_str().to_owned(),
        project: Some(project),
    })?;
    // The lookup ends on its own, so that each frame is taken as it comes.
    let later = projects(&fixture["later"])?;
    let (looked, resolve) = (Arc::clone(&client.projects), client.resolve.clone());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(lookup)).await;
        *locked(&looked.listed) = later;
        resolve.send("/work/unasked".to_owned())
    });
    let mut sent = Vec::new();
    for _ in 0..2 {
        let item = client.next().await?;
        sent.push((item, changed.elapsed().as_millis()));
    }
    Ok(sent)
}

/// The kind of each frame and when it came, and whether the project's row holds
/// its repository.
fn told(sent: &[(Value, u128)]) -> (Vec<(&str, u128)>, bool) {
    let kinds = sent
        .iter()
        .map(|(item, at)| (item["kind"].as_str().unwrap_or_default(), *at));
    let identified = sent.iter().any(|(item, _)| {
        item["kind"] == "project.updated" && item["project"]["repositoryIdentity"].is_object()
    });
    (kinds.collect(), identified)
}

// As `ws.ts` has it: the rows wait 50 ms and the lookups 25 ms of their own, and
// what is ready first goes first. A client drops a lookup's frame for a project
// it does not know yet, so the row holds what is known when it is sent.
#[tokio::test(start_paused = true)]
async fn a_lookup_that_is_ready_before_the_project_goes_first() -> Result<()> {
    let sent = after_a_change(10).await?;
    let expected = vec![("snapshot", 35), ("project.updated", 50)];
    assert_eq!(told(&sent), (expected, true));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lookup_that_is_ready_after_the_project_follows_it() -> Result<()> {
    let sent = after_a_change(60).await?;
    let expected = vec![("project.updated", 50), ("snapshot", 85)];
    assert_eq!(told(&sent), (expected, false));
    let brought = &sent[1].0["snapshot"]["projects"][0]["repositoryIdentity"];
    assert!(brought.is_object());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_resume_sends_the_identities_the_client_may_lack() -> Result<()> {
    let fixture = recorded()?;
    for (known, expected) in [
        (Value::Null, &fixture["resume"]),
        (fixture["digest"].clone(), &fixture["resumeKnown"]),
    ] {
        let mut payload = json!({ "afterSequence": 0, "requestCompletionMarker": true });
        if !known.is_null() {
            payload["knownProjectIdentities"] = known;
        }
        let mut client = Client::subscribe(payload).await?;
        for theirs in expected.as_array().context("items")? {
            let mut theirs = theirs.clone();
            theirs["snapshot"]["snapshotSequence"] = json!(0);
            assert_eq!(client.next().await?, theirs);
        }
        assert_eq!(client.next().await?["kind"], "synchronized");
    }
    Ok(())
}

/// The digest a client hands back on resuming.
#[tokio::test]
async fn the_http_snapshot_names_its_identities_as_upstream_does() -> Result<()> {
    let fixture = recorded()?;
    let filled = Filled::new(&json!([])).await?;
    let reader: ShellReader = filled.reader(&fixture["projects"])?;
    let form = Form::default();
    let trims = Trims::default();
    let ours = reader.http_snapshot(trims, form).await?;
    assert_eq!(ours["projectIdentities"], fixture["digest"]);
    Ok(())
}
