//! Review guides of pull requests (`PullRequestReviewGuideService.ts`): the
//! stored guide, and the run that has a model write a new one from a scratch
//! checkout. Runs are held in memory; guides in
//! `pull_request_review_guides`.

mod checkout;
mod prompt;
#[cfg(test)]
mod service_tests;
mod shape;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_contracts_rpc::PullRequestReviewGuide;
use talia_git::{GitDriver, WorktreeSettings};
use talia_kernel::{Env, GuideQuestion, ReviewGuideModel, SettingsReader};
use talia_store::Store;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use checkout::{Failed, Made, Repository, Wanted};

const NOT_WRITTEN: &str = "The review guide could not be written.";
/// How many heads of a stack's other layers are fetched at once.
const LAYERS_AT_ONCE: usize = 4;

/// What the guides ask of the rest of the server.
#[async_trait]
pub trait Host: Send + Sync {
    /// The folder of a project and its `repositoryIdentity`.
    async fn project(&self, id: &str) -> Option<(String, Value)>;
    async fn detail(&self, reference: &Value) -> Result<Value, Value>;
    async fn activity(&self, reference: &Value) -> Result<Value, Value>;
    async fn stack(&self, reference: &Value) -> Result<Value, Value>;
    /// What is held of the pull request is read again.
    async fn forget(&self, reference: &Value);
}

/// What the guides work with.
pub struct Parts {
    pub store: Store,
    /// `None` in a server that writes no texts.
    pub model: Option<Arc<dyn ReviewGuideModel>>,
    pub settings: Arc<dyn SettingsReader>,
    pub git: GitDriver,
    pub env: Env,
    /// Where worktrees go unless the settings say otherwise, and the home.
    pub worktrees: PathBuf,
    pub home: PathBuf,
    /// Cancelled when the server stops, which then waits for the writes.
    pub stopping: CancellationToken,
    pub writes: TaskTracker,
}

struct Run {
    id: String,
    head: String,
    running: bool,
    /// The `PullRequestReviewGuideRun` a client is told.
    value: Value,
}

pub struct Guides {
    parts: Parts,
    /// By pull request.
    runs: Mutex<HashMap<String, Run>>,
    /// Held to start a run and to store a guide, so that a newer run cannot
    /// take over between the check and the write.
    claims: tokio::sync::Mutex<()>,
}

/// The pull request a guide is of (`ThreadPullRequestKey`).
#[derive(Clone, PartialEq)]
struct Key {
    host: String,
    repository: String,
    number: u64,
}

impl Key {
    fn text(&self) -> String {
        format!("{}/{}#{}", self.host, self.repository, self.number)
    }
}

/// A repository whose pull requests are a project's own, with the remote to
/// fetch it from.
struct Own {
    host: String,
    repository: String,
    remote_name: String,
    remote_url: String,
}

/// The project a call names, and its pull request.
struct Named {
    project: String,
    key: Key,
    root: String,
    identity: Value,
}

/// One guide being written.
struct Job {
    host: Arc<dyn Host>,
    input: Value,
    named: Named,
    own: Own,
    detail: Value,
    head: String,
    run: String,
}

fn refused(operation: &str, detail: &str) -> Value {
    json!({ "_tag": "PullRequestOperationError", "operation": operation, "detail": detail })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The host `canonicalKey` starts with (`changeRequestHost`).
fn host_of(identity: &Value) -> Option<String> {
    let key = identity["canonicalKey"].as_str()?;
    let host = talia_prims::js::trim(key.split('/').next().unwrap_or_default());
    (!host.is_empty()).then(|| talia_prims::js::to_lower_case(host))
}

/// `pullRequestSyncKey`, for the forges talia reads.
fn key_of(host: Option<&str>, repository: &str, number: u64, identity: &Value) -> Option<Key> {
    let host = host.map(str::to_owned).or_else(|| host_of(identity))?;
    let key = talia_fold::pull_request_key(&host, repository, number, None);
    Some(Key {
        host: key.host,
        repository: key.repository,
        number,
    })
}

/// `ownPullRequestRepositories`: the primary one, then the fork `origin` names
/// when it is on the same host.
fn own_repositories(identity: &Value) -> Vec<Own> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let selector = text(&identity["displayName"]).or_else(|| {
        let owner = identity["owner"].as_str()?;
        Some(format!("{owner}/{}", identity["name"].as_str()?))
    });
    let mut found = Vec::new();
    let locator = &identity["locator"];
    if let Some(selector) = selector
        && let Some(key) = key_of(None, &selector, 1, identity)
    {
        found.push(Own {
            host: key.host,
            repository: key.repository,
            remote_name: text(&locator["remoteName"]).unwrap_or_default(),
            remote_url: text(&locator["remoteUrl"]).unwrap_or_default(),
        });
    }
    let origin = &identity["origin"];
    let written = origin["canonicalKey"].as_str().unwrap_or_default();
    let (host, path) = written.split_once('/').unwrap_or((written, ""));
    let primary = identity["canonicalKey"].as_str().unwrap_or_default();
    if let Some(url) = origin["remoteUrl"].as_str()
        && !path.is_empty()
        && Some(host) == primary.split('/').next()
    {
        let name = origin["displayName"].as_str().unwrap_or(path);
        let fork = json!({ "canonicalKey": written });
        if let Some(key) = key_of(None, name, 1, &fork) {
            found.push(Own {
                host: key.host,
                repository: key.repository,
                remote_name: "origin".to_owned(),
                remote_url: url.to_owned(),
            });
        }
    }
    found
}

/// `projectForPullRequest`: the preferred project if it is a checkout of the
/// repository, else the first that is. `projects` is each id with what its
/// folder is a checkout of.
pub fn project_for_repository(
    projects: &[(String, Value)],
    host: &str,
    repository: &str,
    preferred: Option<&str>,
) -> Option<String> {
    let holds = |identity: &Value| {
        key_of(Some(host), repository, 1, identity).is_some_and(|key| {
            let own = own_repositories(identity);
            own.iter()
                .any(|own| own.host == key.host && own.repository == key.repository)
        })
    };
    let holding = || projects.iter().filter(|(_, identity)| holds(identity));
    let own = holding().find(|(id, _)| Some(id.as_str()) == preferred);
    own.or_else(|| holding().next()).map(|(id, _)| id.clone())
}

impl Guides {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new(Self {
            parts,
            runs: Mutex::default(),
            claims: tokio::sync::Mutex::default(),
        })
    }

    async fn named(host: &dyn Host, input: &Value) -> Result<Named, Value> {
        let project = input["projectId"].as_str().unwrap_or_default();
        let found = host.project(project).await;
        let number = input["number"].as_u64().unwrap_or_default();
        let repository = input["repository"].as_str().unwrap_or_default();
        let named = found.and_then(|(root, identity)| {
            let key = key_of(input["host"].as_str(), repository, number, &identity)?;
            Some(Named {
                project: project.to_owned(),
                key,
                root,
                identity,
            })
        });
        named.ok_or_else(|| {
            refused(
                "reviewGuide",
                "Could not identify this pull request's host.",
            )
        })
    }

    async fn stored(&self, key: &Key) -> Result<Option<Value>, Value> {
        let unreadable = || refused("reviewGuide", "Could not read the stored review guide.");
        let key = key.clone();
        let read = self.parts.store.read(move |conn| {
            let found = conn.query_row(
                "SELECT guide_json FROM pull_request_review_guides
                 WHERE host = ?1 AND repository = ?2 AND number = ?3",
                (&key.host, &key.repository, key.number.cast_signed()),
                |row| row.get::<_, String>(0),
            );
            match found {
                Ok(text) => Ok(Some(text)),
                Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
                Err(error) => Err(talia_store::Error::from(error)),
            }
        });
        let read: Result<Option<String>, talia_store::Error> = read.await;
        let Some(text) = read.map_err(|_| unreadable())? else {
            return Ok(None);
        };
        // Read as upstream's schema reads it: what it does not know is left out.
        let guide: PullRequestReviewGuide =
            serde_json::from_str(&text).map_err(|_| unreadable())?;
        serde_json::to_value(guide)
            .map(Some)
            .map_err(|_| unreadable())
    }

    async fn put(&self, key: Key, guide: Value) -> Result<(), Failed> {
        let unfit = |_| Failed(NOT_WRITTEN.to_owned());
        // The stored bytes are upstream's encoding, which trims what it must.
        let guide: PullRequestReviewGuide = serde_json::from_value(guide).map_err(unfit)?;
        let guide = serde_json::to_value(guide).map_err(unfit)?;
        let text = talia_json::stringify(&guide);
        let written = self.parts.store.write(move |tx| {
            tx.execute(
                "INSERT INTO pull_request_review_guides (host, repository, number, guide_json)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (host, repository, number) DO UPDATE SET guide_json = excluded.guide_json",
                (&key.host, &key.repository, key.number.cast_signed(), &text),
            )
            .map_err(talia_store::Error::from)
        });
        let written: Result<usize, talia_store::Error> = written.await;
        written
            .map(drop)
            .map_err(|_| Failed(NOT_WRITTEN.to_owned()))
    }

    fn run_of(&self, key: &Key) -> Option<Value> {
        lock(&self.runs)
            .get(&key.text())
            .map(|run| run.value.clone())
    }

    /// `pullRequests.reviewGuide`: `{guide, run, currentHeadSha}`.
    pub async fn get(&self, host: &dyn Host, input: &Value) -> Result<Value, Value> {
        let key = Self::named(host, input).await?.key;
        let (guide, detail) = tokio::try_join!(self.stored(&key), host.detail(input))?;
        Ok(json!({
            "guide": guide,
            "run": self.run_of(&key),
            "currentHeadSha": detail["headSha"],
        }))
    }

    /// `pullRequests.generateReviewGuide`, and `started`: whether this call
    /// began the run it answers with.
    pub async fn generate(
        self: &Arc<Self>,
        host: Arc<dyn Host>,
        input: &Value,
    ) -> Result<Value, Value> {
        const OPERATION: &str = "generateReviewGuide";
        if !self.parts.settings.current().review_guides_enabled {
            return Err(refused(
                OPERATION,
                "Review guides are off. Turn them on in Settings → Source control & issues.",
            ));
        }
        let named = Self::named(&*host, input).await?;
        let own = own_repositories(&named.identity)
            .into_iter()
            .find(|own| own.host == named.key.host && own.repository == named.key.repository);
        let Some(own) = own else {
            return Err(refused(
                OPERATION,
                "Guides are written from this project's checkout, and this pull request is in another repository. Write it from a project that is a checkout of that repository.",
            ));
        };
        host.forget(input).await;
        let (detail, stored) = tokio::try_join!(host.detail(input), self.stored(&named.key))?;
        let Some(head) = detail["headSha"].as_str().map(str::to_owned) else {
            return Err(refused(
                OPERATION,
                "This host did not report the pull request's head commit.",
            ));
        };
        let run = self.parts.env.uuids.v4();
        let value = json!({
            "_tag": "Running",
            "headSha": head,
            "startedAt": self.parts.env.now(),
        });
        let text = named.key.text();
        {
            // The head is read again, so that a stale click cannot replace the
            // run of a newer one.
            let _claim = self.claims.lock().await;
            let latest = host.detail(input).await?;
            if latest["headSha"].as_str() != Some(&head) {
                return Err(refused(
                    OPERATION,
                    "The pull request changed while the guide was starting. Try again.",
                ));
            }
            let mut runs = lock(&self.runs);
            if let Some(held) = runs.get(&text)
                && held.running
                && held.head == head
            {
                return Ok(json!({
                    "guide": stored,
                    "run": held.value,
                    "currentHeadSha": head,
                    "started": false,
                }));
            }
            let started = Run {
                id: run.clone(),
                head: head.clone(),
                running: true,
                value: value.clone(),
            };
            runs.insert(text, started);
        }
        let job = Job {
            host,
            input: input.clone(),
            named,
            own,
            detail,
            head: head.clone(),
            run,
        };
        let guides = Arc::clone(self);
        self.parts
            .writes
            .spawn(async move { guides.carry_out(job).await });
        Ok(json!({
            "guide": stored,
            "run": value,
            "currentHeadSha": head,
            "started": true,
        }))
    }

    /// Writes the guide of `job` and settles its run.
    async fn carry_out(&self, job: Job) {
        let root = Path::new(&job.named.root);
        // A stopping server ends git's commands, and the write waits for them
        // to be gone before what they made is taken away.
        let git = self.parts.git.with_cancel(self.parts.stopping.clone());
        let repository = Repository { git: &git, root };
        let mut made = Made::default();
        let written = self.write(&job, repository, &mut made).await;
        let cleaning = Repository {
            git: &self.parts.git,
            root,
        };
        cleaning.clean_up(made).await;
        let text = job.named.key.text();
        let failure = match written {
            Ok(guide) => {
                let _claim = self.claims.lock().await;
                let owns = lock(&self.runs)
                    .get(&text)
                    .is_some_and(|run| run.id == job.run);
                match owns {
                    true => self.put(job.named.key.clone(), guide).await.err(),
                    false => None,
                }
            }
            // Whatever failed did so because the server stops.
            Err(_) if self.parts.stopping.is_cancelled() => None,
            Err(failure) => Some(failure),
        };
        let failure = failure.map(|Failed(detail)| {
            tracing::warn!(key = text, detail, "review guide generation failed");
            json!({
                "_tag": "Failed",
                "headSha": job.head,
                "failedAt": self.parts.env.now(),
                "detail": detail,
            })
        });
        let mut runs = lock(&self.runs);
        if let Some(run) = runs.get_mut(&text)
            && run.id == job.run
        {
            match failure {
                Some(value) => {
                    run.running = false;
                    run.value = value;
                }
                None => drop(runs.remove(&text)),
            }
        }
    }

    /// What `work` answers, unless the server stops first. Not for git's
    /// commands, which end by themselves then.
    async fn unless_stopping<T>(&self, work: impl Future<Output = T>) -> Result<T, Failed> {
        tokio::select! {
            done = work => Ok(done),
            () = self.parts.stopping.cancelled() => Err(Failed(NOT_WRITTEN.to_owned())),
        }
    }

    /// The guide as a model writes it from a checkout of the change.
    async fn write(
        &self,
        job: &Job,
        repository: Repository<'_>,
        made: &mut Made,
    ) -> Result<Value, Failed> {
        let host = &job.host;
        let said = |error: Value| {
            let detail = error["detail"].as_str();
            Failed(detail.unwrap_or(NOT_WRITTEN).to_owned())
        };
        let asked = async { tokio::join!(host.activity(&job.input), host.stack(&job.input)) };
        let (activity, stack) = self.unless_stopping(asked).await?;
        let activity = activity.map_err(said)?;
        let stack = stack.unwrap_or_default();
        let Some(model) = &self.parts.model else {
            return Err(Failed(NOT_WRITTEN.to_owned()));
        };
        let project = job.named.project.as_str();
        let chosen = self.unless_stopping(model.chosen(project)).await?;
        let selection = chosen.map_err(Failed)?;

        let settings = self.parts.settings.current();
        let settings = serde_json::to_value(&*settings).unwrap_or_default();
        let detail = &job.detail;
        let text = |key: &str| detail[key].as_str().unwrap_or_default();
        let number = job.named.key.number;
        let wanted = Wanted {
            number,
            head_sha: &job.head,
            head_branch: text("headBranch"),
            base_branch: text("baseBranch"),
            provider: text("provider"),
            remote_name: &job.own.remote_name,
            remote_url: &job.own.remote_url,
            run_id: &job.run,
            directory: settings["worktreesDirectory"].as_str().unwrap_or_default(),
        };
        let worktrees = WorktreeSettings {
            default_directory: self.parts.worktrees.clone(),
            home: self.parts.home.clone(),
            ..WorktreeSettings::default()
        };
        let fetched = repository.bring(&wanted, &worktrees, made).await?;

        let layers = stack["layers"].as_array().cloned().unwrap_or_default();
        let layers = layers.into_iter().map(|layer| {
            let fetched = &fetched;
            async move {
                let of = layer["number"].as_u64().unwrap_or_default();
                let head = match layer["headSha"].as_str() {
                    _ if of == number => Some(job.head.clone()),
                    None => None,
                    Some(sha) => {
                        let branch = layer["headBranch"].as_str().unwrap_or_default();
                        let provider = detail["provider"].as_str().unwrap_or_default();
                        let read = repository.head(&fetched.remote, provider, of, sha, branch);
                        match read.await {
                            Ok(commit) => Some(commit),
                            Err(Failed(detail)) => {
                                tracing::info!(
                                    layer = of,
                                    detail,
                                    "a stack layer's head is not read"
                                );
                                None
                            }
                        }
                    }
                };
                prompt::Layer {
                    number: of,
                    title: layer["title"].as_str().map(str::to_owned),
                    head,
                    state: layer["state"].as_str().unwrap_or_default().to_owned(),
                }
            }
        });
        let layers: Vec<prompt::Layer> = futures_util::stream::iter(layers)
            .buffered(LAYERS_AT_ONCE)
            .collect()
            .await;
        let checkout = repository.check_out(&fetched, made).await?;

        let instructions = settings["projectSettingsOverrides"][project]
            .get("reviewGuideInstructions")
            .unwrap_or(&settings["reviewGuideInstructions"]);
        let settled = prompt::settled_review(&activity);
        let asked = prompt::build(&prompt::Input {
            number,
            title: text("title"),
            description: text("body"),
            base_branch: text("baseBranch"),
            base_commit: &checkout.base_commit,
            settled_review: &settled,
            instructions: instructions.as_str().unwrap_or_default(),
            stack: &layers,
        });
        let question = GuideQuestion {
            project_id: project.to_owned(),
            selection: selection.clone(),
            cwd: checkout.path.clone(),
            project_cwd: PathBuf::from(&job.named.root),
            prompt: asked,
            schema: prompt::SCHEMA,
        };
        let answered = async {
            let written = self.unless_stopping(model.write(question)).await?;
            written.map_err(Failed)
        };
        let (answer, change) = tokio::try_join!(answered, repository.change(&checkout))?;
        let by = answer.by;
        let answer: shape::Answer = serde_json::from_value(answer.value)
            .map_err(|_| Failed(format!("{by} returned invalid structured output.")))?;
        Ok(json!({
            "headSha": job.head,
            "generatedAt": self.parts.env.now(),
            "modelSelection": selection,
            "stops": shape::normalize(&answer, &change),
        }))
    }
}
