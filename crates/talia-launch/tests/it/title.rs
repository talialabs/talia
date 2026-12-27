//! Titles against what upstream made of the same inputs: `title.json` (the
//! prompt, the conversation's context, the cleaning of a title and the command
//! line) and `title-service.json` (what is asked and written per thread).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::stream::{self, BoxStream};
use serde_json::{Value, json};
use talia_claude::settings::Places;
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatched, Dispatcher, ProjectFolders, ReadError,
    Reads, RecordFilter, SettingsReader, TextGenerator as _, TextQuestion, ThreadGuard, TitleKind,
};
use talia_launch::names::{self, NameRequest, Naming};
use talia_launch::title::context::{self, Role};
use talia_launch::title::prompt::{self, ForkSource, PromptInput};
use talia_launch::title::writer::Writer;
use talia_launch::title::{
    ClaudeTitles, TitleError, TitleGenerator, TitleRequest, TitleServices, Titles,
};
use talia_model::*;
use talia_shell::{ProjectChange, ProjectShells};

use crate::world::{Ids, TestReads, lock, parse};

fn recorded() -> Value {
    serde_json::from_str(include_str!("../title.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn fork_source(value: &Value) -> Option<ForkSource> {
    value.is_object().then(|| ForkSource {
        title: text(&value["title"]).to_owned(),
        history: text(&value["history"]).to_owned(),
    })
}

#[test]
fn the_prompt_is_upstreams() {
    for case in list(&recorded()["prompts"]) {
        let input = &case["input"];
        let source = fork_source(&input["forkSource"]);
        let built = prompt::build(&PromptInput {
            message: text(&input["message"]),
            project_title: input["projectTitle"].as_str(),
            previous_title: input["previousTitle"].as_str(),
            fork_source: source.as_ref(),
            attachments: list(&input["attachments"]),
            instructions: input["instructions"].as_str(),
            linked_context: input["linkedContext"].as_str(),
        });
        let upstreams = talia_agent_names::text(text(&case["prompt"]));
        assert_eq!(built, upstreams, "{input}");
    }
}

fn read_naming(value: &Value) -> Naming {
    Naming {
        mode: parse(&value["mode"]),
        prefix: text(&value["prefix"]).to_owned(),
        instructions: text(&value["instructions"]).to_owned(),
    }
}

#[test]
fn the_prompt_for_a_branch_is_upstreams() {
    for case in list(&recorded()["branchPrompts"]) {
        let input = &case["input"];
        let attachments = input["attachments"].as_array().cloned().unwrap_or_default();
        let ours = names::prompt(
            &read_naming(&input["naming"]),
            text(&input["message"]),
            &attachments,
        );
        assert_eq!(ours, text(&case["prompt"]), "{}", input["naming"]);
    }
}

#[test]
fn a_conversation_is_cut_as_upstream_cuts_it() {
    for (index, case) in list(&recorded()["conversations"]).iter().enumerate() {
        let messages: Vec<context::Message> = list(&case["messages"])
            .iter()
            .map(|message| context::Message {
                role: match text(&message["role"]) {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    "system" => Role::System,
                    _ => Role::Reasoning,
                },
                text: text(&message["text"]).to_owned(),
                attachments: list(&message["attachments"]).to_vec(),
                automated: message["createdBy"] == "agent" && message["creationSource"] == "server",
            })
            .collect();
        let made = context::format(&messages);
        assert_eq!(made.message, text(&case["context"]["message"]), "{index}");
        assert_eq!(
            made.attachments,
            list(&case["context"]["attachments"]),
            "{index}"
        );
    }
}

#[test]
fn a_title_is_cleaned_as_upstream_cleans_it() {
    for case in list(&recorded()["titles"]) {
        let title = prompt::sanitize(text(&case["raw"]));
        match case["result"]["title"].as_str() {
            Some(expected) => assert_eq!(title, expected, "{case}"),
            None => assert_eq!(title.to_lowercase(), "title", "{case}"),
        }
    }
}

fn claude(base: &Path, environment: &[(&str, &Path)]) -> ClaudeTitles {
    let mut env: std::collections::BTreeMap<OsString, OsString> = environment
        .iter()
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    env.insert("PATH".into(), std::env::var_os("PATH").unwrap());
    ClaudeTitles::new(
        env.into_iter().collect(),
        Places {
            home: base.join("home"),
            managed: base.join("managed"),
        },
        base.join("userdata/attachments"),
        base.join("caches/claude-title"),
        // Once a CLI ends, whatever carries its marker is killed, and the ids
        // here are the same in every test: the folder keeps the tests apart.
        Arc::new({
            let folder = base.display().to_string();
            move |marker| {
                Arc::new(talia_claude_cli::ProcessSpawner {
                    marker: Some(format!("{folder} {marker}")),
                    ..talia_claude_cli::ProcessSpawner::default()
                })
            }
        }),
        Arc::new(Ids(Mutex::default())),
    )
}

fn fake_claude() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/fake-claude.sh")
}

#[tokio::test]
async fn claude_is_run_as_upstream_runs_it() {
    let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR";
    for run in list(&recorded()["runs"]) {
        let name = text(&run["name"]);
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let (log, plan) = (root.join("log"), root.join("plan"));
        std::fs::create_dir_all(&log).unwrap();
        std::fs::create_dir_all(&plan).unwrap();
        for (n, step) in list(&run["plan"]).iter().enumerate() {
            for part in ["stdout", "stderr", "code"] {
                if let Some(value) = step.get(part) {
                    let value = value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned);
                    std::fs::write(plan.join(format!("{n}.{part}")), value).unwrap();
                }
            }
        }
        let mut config = run["config"].as_object().cloned().unwrap_or_default();
        if let Some(home) = config.get("homePath").and_then(Value::as_str) {
            let home = root.join(home).display().to_string();
            config.insert("homePath".into(), home.into());
        }
        config.insert(
            "binaryPath".into(),
            fake_claude().display().to_string().into(),
        );
        let attachments = list(&run["attachments"]).to_vec();
        for attachment in &attachments {
            let directory = root.join("userdata/attachments");
            std::fs::create_dir_all(&directory).unwrap();
            let file = format!("{}.png", text(&attachment["id"]));
            std::fs::write(directory.join(file), png).unwrap();
        }
        let titles = claude(&root, &[("FAKE_LOG", &log), ("FAKE_PLAN", &plan)]);
        let mut selection = run["selection"].clone();
        selection["instanceId"] = json!("claudeAgent");
        let instance = json!({ "driver": "claudeAgent", "config": config });
        let (selection, cwd) = (parse(&selection), root.display().to_string());
        let answer = if let Some(naming) = run.get("naming") {
            let request = NameRequest {
                project_id: ProjectId::new("p").unwrap(),
                cwd,
                message: "Fix the login button".to_owned(),
                attachments,
            };
            let writer = Writer {
                instance,
                selection,
            };
            names::ask(&titles, writer, &read_naming(naming), request).await
        } else {
            let request = TitleRequest {
                instance,
                selection,
                project: None,
                cwd,
                message: "Fix the login button".to_owned(),
                project_title: run["projectTitle"].as_str().map(str::to_owned),
                previous_title: run["previousTitle"].as_str().map(str::to_owned),
                fork_source: None,
                attachments,
                instructions: run["instructions"].as_str().map(str::to_owned),
                linked_context: None,
            };
            titles.generate(request).await
        };
        match answer {
            Ok(title) => assert_eq!(title, text(&run["result"]["title"]), "{name}"),
            Err(TitleError(detail)) => {
                assert_eq!(detail, text(&run["result"]["error"]), "{name}");
            }
        }
        let starts = list(&run["starts"]);
        for (n, start) in starts.iter().enumerate() {
            let read = |file: &str| {
                std::fs::read_to_string(log.join(n.to_string()).join(file))
                    .unwrap_or_else(|error| panic!("{name}, start {n}, {file}: {error}"))
            };
            let argv = read("argv");
            let argv: Vec<&str> = argv.split_terminator('\0').collect();
            assert_eq!(json!(argv), start["argv"], "{name}, start {n}");
            let asked = talia_agent_names::text(text(&start["stdin"]));
            assert_eq!(read("stdin"), asked, "{name}, start {n}");
            // Upstream's base folder is inside the root.
            let shown = match run.get("naming") {
                Some(_) => "$ROOT",
                None => "$BASE",
            };
            let cwd = read("cwd")
                .trim()
                .replace(&root.display().to_string(), shown);
            assert_eq!(cwd, text(&start["cwd"]), "{name}");
            let config = read("config-dir").replace(&root.display().to_string(), "$ROOT");
            assert_eq!(config, text(&start["configDir"]), "{name}");
        }
        assert!(
            !log.join(starts.len().to_string()).exists(),
            "{name}: one start too many"
        );
    }
}

/// Keeps the commands and answers each.
#[derive(Default)]
struct Commands(Mutex<Vec<Value>>);

#[async_trait]
impl Dispatcher for Commands {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        let Command::Client(command) = &command else {
            panic!("not a client command");
        };
        lock(&self.0).push(json!(command));
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, _thread_id: &ThreadId) -> ThreadGuard {
        unreachable!("titles take no lock")
    }
}

/// Answers what upstream's scripted generation answered for the same case.
struct Scripted {
    answers: Mutex<VecDeque<Result<String, String>>>,
    asked: Mutex<Vec<Value>>,
}

#[async_trait]
impl TitleGenerator for Scripted {
    async fn generate(&self, request: TitleRequest) -> Result<String, TitleError> {
        let fork = request
            .fork_source
            .as_ref()
            .map(|source| json!({ "title": source.title, "history": source.history }));
        let mut asked = json!({
            "cwd": request.cwd,
            "message": request.message,
            "projectTitle": request.project_title,
            "attachments": request.attachments,
            "previousTitle": request.previous_title,
            "forkSource": fork,
            "instructions": request.instructions,
            "modelSelection": request.selection,
        });
        without_nothing(&mut asked);
        lock(&self.asked).push(asked);
        let next = lock(&self.answers).pop_front();
        match next {
            Some(answer) => answer.map_err(TitleError),
            // The case that never answers.
            None => std::future::pending().await,
        }
    }
}

/// Upstream leaves out what there is nothing of; `""` is no instructions.
fn without_nothing(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    object.retain(|_, value| !value.is_null() && value != "");
}

/// What the scripted generation of `title-service.mjs` answers in each case.
fn answers(case: &str) -> Vec<Result<String, String>> {
    let ok = |title: &str| vec![Ok(title.to_owned())];
    let refused = |detail: &str, times: usize| vec![Err(detail.to_owned()); times];
    match case {
        "initial" => ok("Login test"),
        "initial-placeholder" => ok("New thread"),
        "initial-same-as-seed" => ok("Seed title"),
        "initial-attachment-only" => ok("A screenshot"),
        "initial-fails" => refused("Claude CLI request timed out.", 3),
        "initial-refused" => refused("Claude CLI command failed: API Error: 401 nope", 3),
        "initial-quota" => refused("usage limit reached", 3),
        "initial-hangs" => Vec::new(),
        "regenerate" => ok("Fresh title"),
        "regenerate-unchanged" => ok("  Seed title "),
        "regenerate-fails" => refused(
            "Claude CLI command failed: header\nConversation text\nmodel unavailable\n",
            1,
        ),
        "regenerate-long-failure" => refused(&format!("x\n{}😀z", "y".repeat(298)), 1),
        "regenerate-silent-failure" => refused("  \n", 1),
        "fork-first-message" => ok("SQLite sessions"),
        "fork-regenerate" => ok("Sessions"),
        "project-settings" => ok("Settled"),
        _ => ok("x"),
    }
}

struct Project;

#[async_trait]
impl ProjectFolders for Project {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some("/repo".to_owned()))
    }
}

#[async_trait]
impl ProjectShells for Project {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        Ok(vec![parse(&json!({
            "id": "project:titles", "title": "Project", "workspaceRoot": "/repo",
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-06-20T00:00:00.000Z",
            "updatedAt": "2026-06-20T00:00:00.000Z",
        }))])
    }

    fn changes(&self, _after: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        Box::pin(stream::empty())
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

/// Reads that narrow the messages as the real ones do.
struct Narrowing(TestReads);

#[async_trait]
impl Reads for Narrowing {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        self.0.find_thread(thread_id).await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let ids = filter.message_ids.clone();
        let roles = filter.message_roles.clone();
        let mut records = self.0.thread_records(thread_id, fields, filter).await?;
        records.messages.retain(|message| {
            ids.as_ref().is_none_or(|ids| ids.contains(&message.id))
                && roles
                    .as_ref()
                    .is_none_or(|roles| roles.iter().any(|role| json!(message.role) == *role))
        });
        Ok(records)
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        self.0.turn_item(thread_id, item_id).await
    }

    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        self.0.message_count(thread_id).await
    }

    async fn next_turn_item_ordinal(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        self.0.next_turn_item_ordinal(thread_id).await
    }
}

#[tokio::test(start_paused = true)]
async fn a_title_is_asked_for_and_written_as_upstream_does() {
    let cases: Value = serde_json::from_str(include_str!("../title-service.json")).unwrap();
    for case in list(&cases) {
        let name = text(&case["name"]);
        let reads = TestReads::default();
        for (thread, records) in case["records"].as_object().unwrap() {
            let mut stored = ThreadRecords::of(parse(&records["thread"]));
            stored.messages = parse(&records["messages"]);
            stored.runs = parse(&records["runs"]);
            lock(&reads.0).insert(parse(&json!(thread)), stored);
        }
        let commands = Arc::new(Commands::default());
        let generator = Arc::new(Scripted {
            answers: Mutex::new(answers(name).into()),
            asked: Mutex::default(),
        });
        let titles = Titles {
            services: TitleServices {
                reads: Arc::new(Narrowing(reads)),
                dispatcher: commands.clone(),
                settings: Arc::new(Settings(Arc::new(parse(&case["settings"])))),
                folders: Arc::new(Project),
                shells: Some(Arc::new(Project)),
                links: None,
            },
            generator: generator.clone(),
        };
        let kind: TitleKind = parse(&case["kind"]);
        titles
            .execute(&parse(&case["threadId"]), &parse(&case["requestId"]), &kind)
            .await
            .unwrap();

        let mut expected = list(&case["calls"]).to_vec();
        expected.iter_mut().for_each(without_nothing);
        let asked = lock(&generator.asked).clone();
        assert_eq!(asked.len(), expected.len(), "{name}: {asked:?}");
        for (asked, expected) in asked.iter().zip(&expected) {
            assert_eq!(asked, expected, "{name}");
        }
        let written = lock(&commands.0).first().cloned();
        assert_eq!(written.unwrap_or(Value::Null), case["command"], "{name}");
    }
}

/// A review guide's question, over a made-up checkout and project: the run of
/// `name`, with the user's settings it names.
struct Investigation {
    _folder: tempfile::TempDir,
    log: PathBuf,
    plan: PathBuf,
    project: PathBuf,
    titles: ClaudeTitles,
    question: TextQuestion,
}

fn investigation(run: &Value) -> Investigation {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let [log, plan, checkout, project] = ["log", "plan", "checkout", "project"].map(|name| {
        let made = root.join(name);
        std::fs::create_dir_all(&made).unwrap();
        made
    });
    for (path, content) in run["files"].as_object().into_iter().flatten() {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, content.to_string()).unwrap();
    }
    for (n, step) in list(&run["plan"]).iter().enumerate() {
        for part in ["stdout", "stderr", "code"] {
            if let Some(value) = step.get(part) {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                std::fs::write(plan.join(format!("{n}.{part}")), value).unwrap();
            }
        }
    }
    let mut config = run["config"].as_object().cloned().unwrap_or_default();
    if let Some(home) = config.get("homePath").and_then(Value::as_str) {
        let home = root.join(home).display().to_string();
        config.insert("homePath".into(), home.into());
    }
    let program = fake_claude().display().to_string();
    config.insert("binaryPath".into(), program.into());
    let argv = list(&run["starts"][0]["argv"]);
    let schema = argv.iter().position(|it| it == "--json-schema").unwrap();
    let titles = claude(&root, &[("FAKE_LOG", &log), ("FAKE_PLAN", &plan)]);
    let question = TextQuestion {
        instance: json!({ "driver": "claudeAgent", "config": config }),
        selection: parse(&json!({ "instanceId": "claudeAgent", "model": "claude-haiku-5-5" })),
        project: None,
        cwd: checkout.display().to_string(),
        prompt: "Write the guide.".to_owned(),
        attachments: Vec::new(),
        schema: text(&argv[schema + 1]).to_owned().leak(),
        for_title: false,
    };
    Investigation {
        _folder: folder,
        log,
        plan,
        project,
        titles,
        question,
    }
}

/// The command line of the first start, and the settings file it names.
fn started(log: &Path) -> (Vec<String>, PathBuf) {
    let argv = std::fs::read_to_string(log.join("0/argv")).unwrap();
    let mut argv: Vec<String> = argv.split_terminator('\0').map(str::to_owned).collect();
    let at = argv.iter().position(|it| it == "--settings").unwrap() + 1;
    let file = PathBuf::from(std::mem::replace(&mut argv[at], "$SETTINGS".to_owned()));
    (argv, file)
}

/// What the CLI may do there, and what of the settings goes along, is all
/// upstream's.
#[tokio::test]
async fn an_investigation_is_limited_as_upstream_limits_it() {
    for run in list(&recorded()["investigations"]) {
        let name = text(&run["name"]);
        let case = investigation(run);
        let answer = case.titles.investigate(&case.question, &case.project).await;
        match answer {
            Ok(guide) => assert_eq!(guide, run["result"]["guide"], "{name}"),
            Err(detail) => assert_eq!(detail, text(&run["result"]["error"]), "{name}"),
        }
        let (argv, file) = started(&case.log);
        assert_eq!(json!(argv), run["starts"][0]["argv"], "{name}");
        let held = std::fs::read_to_string(case.log.join("0/settings")).unwrap();
        let held: Value = serde_json::from_str(&held).unwrap();
        assert_eq!(held, run["starts"][0]["settings"], "{name}");
        let mode = std::fs::read_to_string(case.log.join("0/settings-mode")).unwrap();
        assert_eq!(mode.trim(), "600", "{name}");
        assert!(!file.exists(), "{name}: the settings file stays");
        assert!(!case.log.join("1").exists(), "{name}: one start too many");
    }
}

#[tokio::test]
async fn an_investigation_that_is_given_up_leaves_no_settings_file() {
    let case = investigation(&recorded()["investigations"][0]);
    let pipe = case.plan.join("0.hang");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let file = {
        let heard = tokio::task::spawn_blocking(move || std::fs::read(pipe));
        let asked = case.titles.investigate(&case.question, &case.project);
        tokio::pin!(asked);
        tokio::select! {
            answer = &mut asked => panic!("it ended: {answer:?}"),
            read = heard => drop(read.unwrap().unwrap()),
        }
        let (_, file) = started(&case.log);
        assert!(file.exists());
        file
    };
    assert!(!file.exists());
}
