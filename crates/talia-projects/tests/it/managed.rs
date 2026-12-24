//! No project folders, new projects and the promotion of a thread's folder,
//! against `upstream/make-managed.mjs`. Git is real, over a made-up `HOME`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context as _, Result, anyhow};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{App, Feature, Registry, RpcError, RpcRequest, ServerOptions, Want, assemble};
use talia_auth::SessionCheck;
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
use talia_kernel::testing::CountingUuids;
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, FolderUser, ImportedWork,
    KeyedLocks, ReadError, Reads, RecordFilter, ScratchFolders, ThreadGuard, ThreadTasks,
};
use talia_model::{
    Command, InternalCommand, ProjectId, RecordField, Thread, ThreadId, ThreadRecords, TurnItem,
    TurnItemId,
};
use talia_prims::ManualClock;
use talia_projects::{GitEnvironment, Projects, ProjectsFeature};
use talia_store::{Options, StateDir, Store};

use crate::fixture::Scopes;

/// 2026-09-28T23:30:00Z, the recorder's clock.
const NOW: i64 = 1_790_638_200_000;

fn recorded() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/managed.json"
    ))?)
}

pub(crate) fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

pub(crate) fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The threads of one case and what was asked of them.
#[derive(Default)]
pub(crate) struct World {
    pub threads: Mutex<HashMap<ThreadId, ThreadRecords>>,
    pub order: Mutex<Vec<ThreadId>>,
    pub calls: Mutex<Vec<Value>>,
    /// Threads with a checkpoint capture left in the outbox.
    pub saving: Mutex<Vec<ThreadId>>,
    /// What the orchestrator refuses a move with: a sentence, or anything
    /// else for another failure.
    pub refuses: Mutex<Option<Value>>,
    pub tasks_fail: Mutex<bool>,
}

#[async_trait]
impl Reads for World {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(locked(&self.threads)
            .get(thread_id)
            .map(|records| records.thread.clone()))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        _fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let records = locked(&self.threads).get(thread_id).cloned();
        records.ok_or_else(|| ReadError::NotFound(thread_id.clone()))
    }

    async fn turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        Ok(None)
    }

    async fn has_unsettled_capture(&self, thread_id: &ThreadId) -> Result<bool, ReadError> {
        Ok(locked(&self.saving).contains(thread_id))
    }

    async fn folder_users(&self) -> Result<Vec<FolderUser>, ReadError> {
        let threads = locked(&self.threads);
        Ok(locked(&self.order)
            .iter()
            .filter_map(|id| threads.get(id))
            .filter(|records| records.thread.deleted_at.is_none())
            .map(|records| FolderUser {
                thread_id: records.thread.id.clone(),
                project_id: records.thread.project_id.clone(),
                worktree_path: records
                    .thread
                    .worktree_path
                    .as_ref()
                    .map(ToString::to_string),
                parent_thread_id: None,
                is_subagent: records.thread.lineage.relationship_to_parent
                    == Some(Relationship::Subagent),
                other_folders: Vec::new(),
            })
            .collect())
    }
}

#[async_trait]
impl Dispatcher for World {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Internal(command) = command else {
            panic!("the promotion sends internal commands");
        };
        if let InternalCommand::ThreadWorkspaceMove { thread_id, .. } = command.as_ref() {
            let sent = serde_json::to_value(command.as_ref()).expect("JSON");
            locked(&self.calls).push(json!({ "dispatch": sent }));
            match locked(&self.refuses).clone() {
                None => {}
                Some(Value::String(why)) => {
                    return Err(DispatchError::Dispatch {
                        command_id: command.command_id().clone(),
                        command_type: command.kind(),
                        cause: Some(talia_kernel::cause(why)),
                    });
                }
                Some(_) => {
                    return Err(DispatchError::Projection {
                        thread_id: thread_id.clone(),
                        cause: None,
                    });
                }
            }
            return Ok(Dispatched {
                sequence: 1,
                events: Vec::new(),
                replayed: false,
            });
        }
        let InternalCommand::ThreadProjectAdoptFolder {
            thread_id,
            project_id,
            ..
        } = *command
        else {
            panic!("the promotion only adopts folders");
        };
        locked(&self.calls).push(json!({ "adopt": thread_id, "projectId": project_id }));
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        KeyedLocks::default().thread(thread_id.clone()).await
    }
}

#[async_trait]
impl ThreadTasks for World {
    async fn move_to_project(
        &self,
        thread_ids: &[ThreadId],
        project_id: &ProjectId,
    ) -> Result<(), Cause> {
        locked(&self.calls).push(json!({ "tasksOf": thread_ids, "projectId": project_id }));
        if *locked(&self.tasks_fail) {
            return Err(talia_kernel::cause("no"));
        }
        Ok(())
    }
}

/// The home of the server that everything was imported from.
struct Other(PathBuf);

impl ImportedWork for Other {
    fn has_thread(&self, _: &ThreadId) -> bool {
        true
    }

    fn has_native_session(&self, _: &str) -> bool {
        false
    }

    fn has_folder(&self, folder: &Path) -> bool {
        folder.starts_with(&self.0)
    }

    fn home(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

#[derive(Clone)]
struct Taken {
    projects: Want<Projects>,
    scratch: Want<dyn ScratchFolders>,
}

struct Around {
    store: Store,
    env: Env,
    options: ServerOptions,
    environment: BTreeMap<std::ffi::OsString, std::ffi::OsString>,
    world: Arc<World>,
    taken: Mutex<Option<Taken>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::new(self.store.clone()));
        app.provides::<Env>(Arc::new(self.env.clone()));
        app.provides::<ServerOptions>(Arc::new(self.options.clone()));
        app.provides::<GitEnvironment>(Arc::new(GitEnvironment(self.environment.clone())));
        app.provides::<dyn SessionCheck>(Arc::new(Scopes));
        app.provides::<dyn Reads>(Arc::clone(&self.world) as _);
        app.provides::<dyn Dispatcher>(Arc::clone(&self.world) as _);
        app.provides::<dyn ThreadTasks>(Arc::clone(&self.world) as _);
        app.provides::<dyn ImportedWork>(Arc::new(Other(self.options.base_dir.join("../other"))));
        *locked(&self.taken) = Some(Taken {
            projects: app.wants(),
            scratch: app.wants(),
        });
    }
}

pub(crate) struct Server {
    /// Removed with the server.
    _directory: tempfile::TempDir,
    /// The T3 home.
    pub base: String,
    pub world: Arc<World>,
    app: App,
    taken: Taken,
}

impl Server {
    pub async fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let top = directory.path().canonicalize()?;
        let (base, home) = (top.join("t3"), top.join("home"));
        let state = base.join("userdata");
        std::fs::create_dir_all(&state)?;
        std::fs::create_dir(&home)?;
        std::fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = Test\n\temail = test@example.invalid\n",
        )?;
        let environment = BTreeMap::from([
            ("PATH".into(), std::env::var_os("PATH").unwrap_or_default()),
            ("HOME".into(), home.into_os_string()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
        ]);
        let world = Arc::new(World::default());
        let around = Around {
            store: Store::open(Options::new(StateDir::new(&state))).await?,
            env: Env {
                clock: Arc::new(ManualClock::at(NOW)),
                uuids: Arc::new(CountingUuids::default()),
            },
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: base.clone(),
                state_dir: state,
                cwd: top,
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            environment,
            world: Arc::clone(&world),
            taken: Mutex::default(),
        };
        let app = assemble(&[&around, &ProjectsFeature]).map_err(|error| anyhow!("{error}"))?;
        let taken = locked(&around.taken).clone().context("not registered")?;
        Ok(Self {
            _directory: directory,
            base: base.to_string_lossy().into_owned(),
            world,
            app,
            taken,
        })
    }

    /// `{"success": …}` or `{"failure": …}`, as the recorder writes them.
    pub async fn call(&self, method: &str, payload: Value) -> Result<Value> {
        match self.app.rpc.call(RpcRequest::local(method, payload)).await {
            Ok(success) => Ok(json!({ "success": success })),
            Err(RpcError::Fail(failure)) => Ok(json!({ "failure": failure })),
            Err(other) => Err(anyhow!("{method}: {other}")),
        }
    }

    pub fn path(&self, recorded: &str) -> String {
        recorded.replace("{base}", &self.base)
    }

    pub fn projects(&self) -> Result<&Arc<Projects>> {
        self.taken.projects.get().context("no projects")
    }

    fn scratch(&self) -> Result<&Arc<dyn ScratchFolders>> {
        self.taken.scratch.get().context("no scratch folders")
    }

    pub async fn project(&self, id: &str, root: &str) -> Result<()> {
        std::fs::create_dir_all(root)?;
        let input = serde_json::from_value(json!({
            "type": "project.create",
            "commandId": format!("seed:{id}"),
            "projectId": id,
            "title": id,
            "workspaceRoot": root,
        }))?;
        self.projects()?.create(&input).await?;
        Ok(())
    }
}

fn file(folder: &str, name: &str) -> Result<String> {
    let path = Path::new(folder).join(name);
    std::fs::read_to_string(&path).with_context(|| path.display().to_string())
}

#[tokio::test]
async fn a_new_project_gets_upstreams_folder_and_files() -> Result<()> {
    let server = Server::new().await?;
    let recorded = recorded()?;
    let cases: Vec<&Value> = list(&recorded["named"])
        .filter(|case| case["world"].is_null())
        .collect();
    assert!(cases.len() > 10);
    for case in cases {
        let name = text(&case["name"]);
        let expected = text(&case["value"]["success"]["workspaceRoot"]);
        let answer = server
            .call("projects.createNew", json!({ "name": name }))
            .await?;
        let success = &answer["success"];
        let root = text(&success["workspaceRoot"]).to_owned();
        // A name seen twice takes a number.
        let wanted = server.path(expected);
        assert!(
            root == wanted || root.starts_with(&format!("{wanted}-")),
            "{name}: {answer}"
        );
        assert_eq!(success["commitError"], Value::Null, "{name}");
        assert_eq!(file(&root, "README.md")?, text(&case["value"]["readme"]));
        assert_eq!(
            file(&root, "assets/icon.svg")?,
            text(&case["value"]["icon"])
        );
        assert!(PathBuf::from(&root).join(".git/HEAD").is_file());
        let id = text(&success["projectId"]);
        let row = server.projects()?.row(id).await?.context("a project")?;
        assert_eq!(
            (row.title.as_str(), row.workspace_root.as_str()),
            (name, root.as_str())
        );
    }
    Ok(())
}

#[tokio::test]
async fn no_project_threads_get_upstreams_folders() -> Result<()> {
    let server = Server::new().await?;
    let recorded = recorded()?;
    let first = server.call("projects.ensureScratch", json!({})).await?;
    let id = text(&first["success"]["projectId"]).to_owned();
    assert!(!id.is_empty(), "{first}");
    let again = server.call("projects.ensureScratch", json!({})).await?;
    assert_eq!(again, first);
    let row = server.projects()?.row(&id).await?.context("a project")?;
    assert_eq!(row.title, "No project");
    assert_eq!(row.workspace_root, server.path("{base}/scratch"));
    assert_eq!(
        serde_json::to_value(row.project_icon)?,
        recorded["probe"][0]["calls"][1]["update"]["projectIcon"]
    );

    let project = ProjectId::new(id)?;
    let made: Vec<&Value> = list(&recorded["folders"]["made"]).collect();
    for (index, case) in made.iter().enumerate() {
        let thread = ThreadId::new(text(&case["threadId"]))?;
        let folder = server
            .scratch()?
            .folder_for_thread(&project, &thread, text(&case["text"]))
            .await
            .map_err(|error| anyhow!("{error}"))?
            .context("a folder")?;
        assert!(Path::new(&folder).is_dir());
        let expected = server.path(&format!("{{base}}/scratch/{}", text(&case["folder"])));
        // The third folder of one thread and text ends in a random part.
        if index + 1 == made.len() {
            let (stem, _) = expected.rsplit_once('-').context("a suffix")?;
            assert!(folder.starts_with(&format!("{stem}-")), "{folder}");
        } else {
            assert_eq!(folder, expected);
        }
    }
    let other = ProjectId::new("project-other")?;
    let thread = ThreadId::new("thread-4")?;
    let none = server.scratch()?.folder_for_thread(&other, &thread, "no");
    assert_eq!(none.await.map_err(|error| anyhow!("{error}"))?, None);
    Ok(())
}

#[tokio::test]
async fn no_project_is_off_inside_a_repository() -> Result<()> {
    let server = Server::new().await?;
    let recorded = recorded()?;
    let status = std::process::Command::new("git")
        .args(["init", "--quiet"])
        .arg(&server.base)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()?;
    assert!(status.success());
    let case = list(&recorded["probe"])
        .find(|case| case["world"]["probe"] == "{base}")
        .context("the case")?;
    let answer = server.call("projects.ensureScratch", json!({})).await?;
    let expected = server.path(&case["result"].to_string());
    assert_eq!(answer, serde_json::from_str::<Value>(&expected)?);
    assert!(!Path::new(&server.path("{base}/scratch")).exists());
    Ok(())
}

#[tokio::test]
async fn a_thread_folder_becomes_a_project_as_upstream_does_it() -> Result<()> {
    let recorded = recorded()?;
    for case in list(&recorded["promote"]) {
        let why = text(&case["why"]);
        let server = Server::new().await?;
        for project in list(&case["projects"]) {
            let root = server.path(text(&project["workspaceRoot"]));
            server.project(text(&project["id"]), &root).await?;
        }
        // Talia's store has no way to fail on purpose; a folder that is gone
        // makes its bootstrap refuse.
        let gone = case["bootstrapFails"] == true;
        if let Some(winner) = case["conflict"].as_str() {
            let folder = server.path("{base}/scratch/2026-09-28-work-1234");
            server.project(winner, &folder).await?;
        }
        for thread in list(&case["threads"]) {
            let thread: Thread = serde_json::from_str(&server.path(&thread.to_string()))?;
            if let Some(folder) = thread.worktree_path.as_ref()
                && !gone
            {
                std::fs::create_dir_all(folder.to_string())?;
            }
            let id = thread.id.clone();
            let mut records = ThreadRecords::of(thread);
            if let Some(runs) = case["runs"].get(id.as_str()) {
                records.runs = serde_json::from_value(runs.clone())?;
            }
            locked(&server.world.order).push(id.clone());
            locked(&server.world.threads).insert(id, records);
        }
        std::fs::create_dir_all(server.path("{base}/scratch"))?;

        let answer = server
            .call(
                "projects.createFromThread",
                json!({ "threadId": "thread-main" }),
            )
            .await?;
        let expected = &case["result"];
        if expected.get("success").is_none() {
            let ours = &answer["failure"];
            let theirs = &expected["failure"];
            for key in ["_tag", "message"] {
                assert_eq!(ours[key], theirs[key], "{why}: {answer}");
            }
            assert_eq!(ours["cause"]["name"], theirs["cause"]["name"], "{why}");
            assert!(locked(&server.world.calls).is_empty(), "{why}");
            continue;
        }
        let project_id = text(&answer["success"]["projectId"]).to_owned();
        assert!(!project_id.is_empty(), "{why}: {answer}");
        let mut wanted = Vec::new();
        for call in list(&case["calls"]) {
            let project = match call["moveThreadTasks"]["projectId"].as_str() {
                Some(id) => id,
                None => text(&call["dispatch"]["projectId"]),
            };
            let project = if project == "{id}" {
                &project_id
            } else {
                project
            };
            if !call["moveThreadTasks"].is_null() {
                wanted.push(json!({
                    "tasksOf": call["moveThreadTasks"]["threadIds"],
                    "projectId": project,
                }));
            } else if !call["dispatch"].is_null() {
                wanted.push(json!({
                    "adopt": call["dispatch"]["threadId"],
                    "projectId": project,
                }));
            }
        }
        assert_eq!(*locked(&server.world.calls), wanted, "{why}");
        let row = server.projects()?.row(&project_id).await?.context("made")?;
        assert_eq!(
            row.workspace_root,
            server.path("{base}/scratch/2026-09-28-work-1234"),
            "{why}"
        );
    }
    Ok(())
}

/// An import leaves the threads of "No project" in the folders of the other home.
#[tokio::test]
async fn an_imported_threads_folder_becomes_a_project_too() -> Result<()> {
    let recorded = recorded()?;
    let case = list(&recorded["promote"])
        .find(|case| case["result"].get("success").is_some())
        .context("a case")?;
    let main = list(&case["threads"])
        .find(|thread| thread["id"] == "thread-main")
        .context("the thread")?;
    let server = Server::new().await?;
    for project in list(&case["projects"]) {
        let root = server.path(text(&project["workspaceRoot"]));
        server.project(text(&project["id"]), &root).await?;
    }
    let top = Path::new(&server.base).parent().context("a folder")?;
    let other = top.join("other/scratch");
    for (folder, becomes) in [
        (other.join("work"), true),
        (other.join("work/inner"), false),
        (top.join("elsewhere/work"), false),
    ] {
        std::fs::create_dir_all(&folder)?;
        let folder = folder.to_string_lossy();
        let mut thread: Thread = serde_json::from_str(&server.path(&main.to_string()))?;
        thread.worktree_path = serde_json::from_value(json!(folder))?;
        let id = thread.id.clone();
        *locked(&server.world.order) = vec![id.clone()];
        locked(&server.world.threads).insert(id, ThreadRecords::of(thread));
        let ask = json!({ "threadId": "thread-main" });
        let answer = server.call("projects.createFromThread", ask).await?;
        let made = answer["success"]["projectId"].as_str();
        assert_eq!(made.is_some(), becomes, "{folder}: {answer}");
        if let Some(made) = made {
            let row = server.projects()?.row(made).await?.context("made")?;
            assert_eq!(row.workspace_root, folder);
        }
    }
    Ok(())
}
