//! The clone tracker, with a `git` the test plays.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, SinkClosed};
use talia_kernel::{CloneProgress, CloneSource, RepositoryCloner};
use talia_model::ProjectId;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use crate::fixture::Server;

/// What the test has `git` do.
enum Git {
    Say(&'static str, u8),
    End(Result<(), &'static str>),
}

/// Clones when told. A clone has a `.git` and a `README` from its start, and
/// each one that starts is named on `started`.
struct Cloner {
    told: Mutex<mpsc::UnboundedReceiver<Git>>,
    started: mpsc::UnboundedSender<PathBuf>,
}

#[async_trait]
impl RepositoryCloner for Cloner {
    fn resolve_destination(&self, typed: &str) -> PathBuf {
        PathBuf::from(typed)
    }

    async fn prepare(&self, input: &Value) -> Result<CloneSource, Value> {
        let url = input["remoteUrl"].as_str().unwrap_or_default().to_owned();
        Ok(CloneSource {
            destination: PathBuf::from(input["destinationPath"].as_str().unwrap_or_default()),
            shown_url: url.clone(),
            url,
            repository: Value::Null,
            protocol: "https".to_owned(),
        })
    }

    async fn clone_to(
        &self,
        _: &CloneSource,
        folder: &Path,
        progress: mpsc::UnboundedSender<CloneProgress>,
        cancel: CancellationToken,
    ) -> Result<(), String> {
        let made = std::fs::create_dir_all(folder.join(".git"))
            .and_then(|()| std::fs::write(folder.join("README"), "read me\n"));
        made.map_err(|error| error.to_string())?;
        let _ = self.started.send(folder.to_owned());
        let mut told = self.told.lock().await;
        loop {
            let step = tokio::select! {
                () = cancel.cancelled() => return Err("cancelled".to_owned()),
                step = told.recv() => step,
            };
            match step {
                Some(Git::Say(stage, percent)) => {
                    let _ = progress.send(CloneProgress {
                        stage,
                        percent: Some(percent),
                        detail: Some(format!("{percent} of 100")),
                    });
                }
                Some(Git::End(end)) => return end.map_err(str::to_owned),
                None => return Err("the test ended".to_owned()),
            }
        }
    }
}

struct Sent(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Sent {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

struct Cloning {
    server: Server,
    git: mpsc::UnboundedSender<Git>,
    started: mpsc::UnboundedReceiver<PathBuf>,
    /// The lists a subscriber is told.
    lists: mpsc::UnboundedReceiver<Value>,
}

impl Cloning {
    async fn new() -> Result<Self> {
        let (git, told) = mpsc::unbounded_channel();
        let (starts, started) = mpsc::unbounded_channel();
        let cloner = Cloner {
            told: Mutex::new(told),
            started: starts,
        };
        let server = Server::cloning(Arc::new(cloner)).await?;
        let (sender, lists) = mpsc::unbounded_channel();
        let rpc = server.app.rpc.clone();
        tokio::spawn(async move {
            let request = RpcRequest::local("subscribeProjectClones", json!({}));
            rpc.stream(request, &mut Sent(sender)).await
        });
        Ok(Self {
            server,
            git,
            started,
            lists,
        })
    }

    async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        let request = RpcRequest::local(method, payload);
        self.server.app.rpc.call(request).await
    }

    async fn start(&self, project: &str, destination: &str) -> Result<Value, RpcError> {
        let input = json!({
            "projectId": project,
            "title": project,
            "remoteUrl": "https://example.com/them/it.git",
            "destinationPath": destination,
        });
        self.call("projectClone.start", input).await
    }

    async fn applied(&self, method: &str, project: &str) -> Result<bool> {
        let answer = self
            .call(method, json!({ "projectId": project }))
            .await
            .map_err(|error| anyhow!("{error}"))?;
        Ok(answer["applied"] == true)
    }

    /// The folder `git` was last started to clone to.
    async fn started(&mut self) -> Result<PathBuf> {
        self.started.recv().await.ok_or_else(|| anyhow!("no git"))
    }

    fn git(&self, step: Git) -> Result<()> {
        self.git.send(step).map_err(|_| anyhow!("no git"))
    }

    /// The first list from here on that `wanted` takes.
    async fn listed(&mut self, wanted: impl Fn(&[Value]) -> bool) -> Result<Vec<Value>> {
        loop {
            let list = self.lists.recv().await.ok_or_else(|| anyhow!("no list"))?;
            let list = list.as_array().cloned().unwrap_or_default();
            if wanted(&list) {
                return Ok(list);
            }
        }
    }

    /// The only clone, once `wanted` takes it.
    async fn clone_is(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value> {
        let list = self
            .listed(|list| list.len() == 1 && wanted(&list[0]))
            .await?;
        Ok(list[0].clone())
    }

    fn refusal(&self, project: &str) -> Result<Option<&'static str>> {
        Ok(self.server.clones.refusal(&ProjectId::new(project)?))
    }

    fn folder(&self, name: &str) -> String {
        format!("{}/{name}", self.server.root)
    }
}

fn names(folder: &str) -> Result<Vec<String>> {
    let mut names = std::fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

fn failure(result: Result<Value, RpcError>) -> Result<Value> {
    match result {
        Err(RpcError::Fail(error)) => Ok(error),
        other => Err(anyhow!("not refused: {other:?}")),
    }
}

fn phase(name: &'static str) -> impl Fn(&Value) -> bool {
    move |clone| clone["phase"] == name
}

#[tokio::test]
async fn a_quiet_clone_is_called_stalled_and_a_done_one_leaves_the_list() -> Result<()> {
    let mut test = Cloning::new().await?;
    let destination = test.folder("new/here");

    let answer = test.start("p1", &destination).await;
    let answer = answer.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(answer["projectId"], "p1");
    assert_eq!(answer["cwd"], destination);
    let folder = test.started().await?;
    ensure!(folder.starts_with(&destination), "{folder:?}");
    assert_eq!(
        test.refusal("p1")?,
        Some("The repository is still being cloned.")
    );

    let clone = test.clone_is(phase("running")).await?;
    assert_eq!(clone["stage"], "connecting");

    test.server.clock.advance(Duration::from_secs(20)).await;
    test.clone_is(|clone| clone["stalled"] == true).await?;
    test.git(Git::Say("receiving", 40))?;
    let clone = test.clone_is(|clone| clone["stage"] == "receiving").await?;
    assert_eq!(clone["stalled"], false);
    assert_eq!(clone["percent"], 40);
    assert_eq!(clone["detail"], "40 of 100");

    test.git(Git::End(Ok(())))?;
    let clone = test.clone_is(phase("done")).await?;
    assert_eq!(clone["percent"], 100);
    assert_eq!(names(&destination)?, [".git", "README"]);
    assert_eq!(test.refusal("p1")?, None);

    test.server.clock.advance(Duration::from_secs(30)).await;
    test.listed(<[Value]>::is_empty).await?;
    Ok(())
}

#[tokio::test]
async fn a_cancelled_clone_leaves_an_empty_folder_and_goes_with_its_project() -> Result<()> {
    let mut test = Cloning::new().await?;
    let destination = test.folder("here");
    test.start("p1", &destination)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    test.started().await?;

    let refused = failure(test.start("p2", &destination).await)?;
    assert_eq!(
        refused["detail"],
        "A clone into this destination is already in progress."
    );

    assert!(test.applied("projectClone.cancel", "p1").await?);
    // The folder is gone by the time the call is answered.
    assert_eq!(names(&destination)?, Vec::<String>::new());
    test.clone_is(phase("cancelled")).await?;
    assert!(!test.applied("projectClone.cancel", "p1").await?);
    assert_eq!(
        test.refusal("p1")?,
        Some("The repository was not cloned. Retry the clone first.")
    );

    test.server
        .mutate(json!({ "type": "project.delete", "commandId": "d1", "projectId": "p1" }))
        .await
        .map_err(|error| anyhow!("{error}"))?;
    test.listed(<[Value]>::is_empty).await?;
    assert!(!test.applied("projectClone.retry", "p1").await?);
    Ok(())
}

#[tokio::test]
async fn what_a_person_put_into_the_destination_stays() -> Result<()> {
    let mut test = Cloning::new().await?;
    let destination = test.folder("here");
    test.start("p1", &destination)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    test.started().await?;
    std::fs::write(format!("{destination}/README"), "mine\n")?;

    test.git(Git::End(Ok(())))?;
    let clone = test.clone_is(phase("failed")).await?;
    assert_eq!(
        clone["error"],
        "Destination path already exists and is not empty."
    );
    assert_eq!(names(&destination)?, ["README"]);

    let retry = test
        .call("projectClone.retry", json!({ "projectId": "p1" }))
        .await;
    let refused = failure(retry)?;
    assert_eq!(refused["operation"], "discardClone");
    assert_eq!(
        refused["detail"],
        "Destination path contains files that are not from the clone."
    );
    assert_eq!(
        std::fs::read_to_string(format!("{destination}/README"))?,
        "mine\n"
    );

    std::fs::remove_file(format!("{destination}/README"))?;
    assert!(test.applied("projectClone.retry", "p1").await?);
    test.started().await?;
    test.git(Git::End(Err("the line was cut")))?;
    let clone = test.clone_is(phase("failed")).await?;
    assert_eq!(clone["error"], "the line was cut");
    assert_eq!(names(&destination)?, Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_server_that_stops_takes_back_its_clones() -> Result<()> {
    let mut test = Cloning::new().await?;
    let destination = test.folder("here");
    test.start("p1", &destination)
        .await
        .map_err(|error| anyhow!("{error}"))?;
    test.started().await?;
    assert!(!names(&destination)?.is_empty());

    for (_, hook) in std::mem::take(&mut test.server.app.stop) {
        hook().await.map_err(|error| anyhow!("{error}"))?;
    }
    assert_eq!(names(&destination)?, Vec::<String>::new());
    Ok(())
}

/// A server that was killed leaves the folder git cloned to, and the empty
/// project. The next one knows of no clone.
#[tokio::test]
async fn after_a_restart_the_same_folder_is_cloned_for_the_project_that_has_it() -> Result<()> {
    let mut test = Cloning::new().await?;
    let destination = test.folder("here");
    let left = format!("{destination}/.talia-clone-{:032}", 7);
    std::fs::create_dir_all(format!("{left}/repo/.git"))?;
    std::fs::write(format!("{left}/lock"), "")?;
    test.server
        .mutate(json!({
            "type": "project.create",
            "commandId": "c1",
            "projectId": "before",
            "title": "before",
            "workspaceRoot": destination,
        }))
        .await
        .map_err(|error| anyhow!("{error}"))?;

    let answer = test.start("after", &destination).await;
    let answer = answer.map_err(|error| anyhow!("{error}"))?;
    assert_eq!(answer["projectId"], "before");
    ensure!(!Path::new(&left).exists(), "the folder left behind stayed");
    let clone = test.clone_is(phase("running")).await?;
    assert_eq!(clone["projectId"], "before");

    test.started().await?;
    test.git(Git::End(Ok(())))?;
    test.clone_is(phase("done")).await?;
    assert_eq!(names(&destination)?, [".git", "README"]);
    Ok(())
}
