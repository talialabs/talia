//! Accounts whose login the server keeps, against what upstream says of them
//! (`tests/fixtures/managed.json`, written by `tests/oracle/managed.mjs`).

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_codex::Host;
use talia_codex::managed::{Account, Login, Logins, Managed, Program, Programs};
use talia_codex_client::{Command, Error};
use talia_kernel::{DriverFactory, RunningProgram, SignInPass, TextGenerator, TextQuestion};
use talia_model::{ModelSelection, ProviderInstanceId, ProviderInteractionMode, ProviderThread};
use talia_provider::{
    McpSession, McpSessions, McpTools, OpenSession, Secret, StartTurn, TurnMessage,
};
use tokio_util::sync::CancellationToken;

use crate::codex::{ensure, factory_with, from, native, policy, selection};
use crate::play::settle;
use crate::status::{Ends, tells_skills};

static RECORDED: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../fixtures/managed.json")).unwrap());

#[derive(Default)]
struct Server {
    version: Option<String>,
    login: Value,
    catalog: Option<Value>,
    /// Instead of `/opt/codex`.
    path: Option<PathBuf>,
    /// The server installed the program.
    downloaded: bool,
    /// How often somebody has the program now.
    held: Arc<()>,
    pass: SignInPass,
}

#[async_trait]
impl Programs for Server {
    async fn acquire(&self) -> Option<Program> {
        Some(Program {
            path: self.path.clone().unwrap_or_else(|| "/opt/codex".into()),
            version: self.version.clone()?,
            held: Arc::clone(&self.held) as _,
            downloaded: self.downloaded,
        })
    }
}

#[async_trait]
impl Logins for Server {
    async fn account(&self, _: &ProviderInstanceId) -> Option<Account> {
        let email = self.login["email"].as_str().map(str::trim);
        Some(Account {
            key: "key".to_owned(),
            client_id: self.login["clientId"].as_str()?.to_owned(),
            email: email.filter(|email| !email.is_empty()).map(str::to_owned),
            shares: self.login["scopes"][0] == "chatgpt.tokens.use.direct",
        })
    }
    async fn login(&self, _: &ProviderInstanceId) -> Result<(Login, SignInPass), String> {
        if self.login.is_null() {
            return Err("Sign in with ChatGPT to use managed Codex.".to_owned());
        }
        let login = Login {
            command: "/opt/talia".to_owned(),
            args: vec!["--token".to_owned()],
            key: "key".to_owned(),
            timeout_ms: 80_000,
        };
        Ok((login, self.pass.clone()))
    }
    async fn catalog(&self, _: &ProviderInstanceId, key: &str) -> Option<Value> {
        assert_eq!(key, "key");
        self.catalog.clone()
    }
}

/// A server that has all this. Its `codex` does not start, but is seen.
fn cannot_start(host: &mut Host, server: Server) -> Arc<Mutex<Vec<Command>>> {
    let server = Arc::new(server);
    host.managed = Some(Managed {
        programs: Arc::clone(&server) as _,
        logins: server,
    });
    let started = Arc::<Mutex<Vec<Command>>>::default();
    let seen = Arc::clone(&started);
    host.spawn = Arc::new(move |command| {
        seen.lock().unwrap().push(command.clone());
        Err(Error::Spawn {
            command: String::new(),
            cause: Arc::new(std::io::Error::other("not in a test")),
        })
    });
    started
}

#[tokio::test]
async fn the_page_reads_what_upstream_says() {
    for case in RECORDED["statuses"].as_array().unwrap() {
        let home = tempfile::tempdir().unwrap();
        let server = Server {
            version: case["version"].as_str().map(str::to_owned),
            login: case["login"].clone(),
            catalog: (case["status"] == 200).then(|| RECORDED["listing"].clone()),
            ..Server::default()
        };
        let (factory, _) = factory_with(home.path(), 0, |host| {
            cannot_start(host, server);
        });
        let state = home.path().join("state");
        let config = json!({
            "enabled": case["enabled"],
            "config": {
                "setupMode": "managed",
                "homePath": state.join("shared"),
                "customModels": ["mine"],
            },
        });
        let status = factory.status(&from(json!("codex-work")), &config);
        let snapshot = status.unwrap().unwrap().check(0).await;
        let text = case["snapshot"].to_string();
        let expected = text.replace("$STATE", &state.display().to_string());
        let expected: Value = serde_json::from_str(&expected).unwrap();
        let name = &case["name"];
        for (field, expected) in expected.as_object().unwrap() {
            let mut expected = expected.clone();
            match field.as_str() {
                // Not told here, or by others.
                "checkedAt" | "instanceId" | "driver" => continue,
                "usageLimits" => expected["checkedAt"] = json!("1970-01-01T00:00:00.000Z"),
                _ => {}
            }
            assert_eq!(snapshot[field], expected, "{field} of {name}");
        }
        assert_eq!(
            snapshot["usageLimits"].is_null(),
            expected["usageLimits"].is_null(),
            "{name}"
        );
    }
}

/// What the list of providers offers an update of: the Codex that the server
/// installed, not one of the person's own. The check itself says nothing of
/// newer releases.
#[tokio::test]
async fn the_check_names_the_program_it_ran() {
    for (version, downloaded) in [
        (Some("0.166.0"), true),
        (Some("0.166.0"), false),
        (None, true),
    ] {
        let home = tempfile::tempdir().unwrap();
        let server = Server {
            version: version.map(str::to_owned),
            downloaded,
            ..Server::default()
        };
        let (factory, _) = factory_with(home.path(), 0, |host| {
            cannot_start(host, server);
        });
        let config = json!({"enabled": true, "config": {"setupMode": "managed"}});
        let status = factory.status(&from(json!("codex-work")), &config);
        let status = status.unwrap().unwrap();
        assert_eq!(status.program(), None);
        let snapshot = status.check(0).await;
        assert_eq!(snapshot["versionAdvisory"]["status"], "unknown");
        assert_eq!(snapshot["versionAdvisory"]["canUpdate"], false);
        let expected = version.map(|_| RunningProgram {
            path: "/opt/codex".into(),
            downloaded,
        });
        assert_eq!(status.program(), expected, "{version:?} {downloaded}");
    }
}

/// `chatGptModels`, with what the running Codex knows.
#[tokio::test]
async fn the_models_are_those_of_the_account() {
    for case in RECORDED["models"].as_array().unwrap() {
        let home = tempfile::tempdir().unwrap();
        let (factory, mut codexes) = factory_with(home.path(), 1, |host| {
            let server = Arc::new(Server {
                version: Some("0.156.1".to_owned()),
                login: RECORDED["statuses"][0]["login"].clone(),
                catalog: Some(case["catalog"].clone()),
                ..Server::default()
            });
            host.managed = Some(Managed {
                programs: Arc::clone(&server) as _,
                logins: server,
            });
        });
        let config = json!({ "config": { "setupMode": "managed" } });
        let status = factory.status(&from(json!("codex-work")), &config);
        let status = status.unwrap().unwrap();
        let codex = &mut codexes[0];
        let answers = async {
            codex
                .answers("initialize", json!({ "userAgent": "Codex/0.177.0 (x)" }))
                .await;
            // Its own login is not what counts.
            let account = json!({ "account": null, "requiresOpenaiAuth": true });
            codex.answers("account/read", account).await;
            for _ in 0..4 {
                let request = codex.request().await;
                if request["method"] == "config/read" {
                    let config = json!({ "model_provider": "openai_token_sharing" });
                    let answer = json!({ "id": request["id"], "result": { "config": config } });
                    codex.say(answer).await;
                    continue;
                }
                let data = if request["method"] == "model/list" {
                    json!([
                        {
                            "model": "known", "displayName": "Known to Codex", "isDefault": true,
                            "inputModalities": ["text", "audio"],
                            "supportedReasoningEfforts": [{ "reasoningEffort": "ultra" }],
                            "defaultReasoningEffort": "ultra",
                            "serviceTiers": [{ "id": "priority", "name": "Fast" }],
                        },
                        { "model": "not-listed", "displayName": "Gone" },
                    ])
                } else {
                    json!([])
                };
                let answer = json!({ "id": request["id"], "result": { "data": data } });
                codex.say(answer).await;
            }
        };
        let (snapshot, ()) = tokio::join!(status.check(0), answers);
        let expected = &case["models"];
        if expected.is_null() {
            assert_eq!(snapshot["models"], json!([]));
            let text = "Could not check Codex right now. Retry, or reconnect in provider settings.";
            assert_eq!(snapshot["message"], text);
            continue;
        }
        assert_eq!(snapshot["status"], "ready");
        assert_eq!(snapshot["version"], "0.177.0");
        let models = snapshot["models"].as_array().unwrap();
        assert_eq!(models.len(), expected.as_array().unwrap().len());
        for (model, expected) in models.iter().zip(expected.as_array().unwrap()) {
            if model["slug"] == "known" {
                assert_eq!(model["name"], expected["name"]);
                assert_eq!(model["isDefault"], true);
                assert_eq!(model["supportsAudioInput"], false);
                // Codex says more of it than the list, but the tier is not for them.
                let options = model["capabilities"]["optionDescriptors"]
                    .as_array()
                    .unwrap();
                assert_eq!(options.len(), 1);
                assert_eq!(options[0]["currentValue"], "ultra");
            } else {
                assert_eq!(model, expected);
            }
        }
    }
}

fn open() -> OpenSession {
    OpenSession {
        thread_id: from(json!("thread")),
        provider_session_id: from(json!("session")),
        model_selection: selection(),
        runtime_policy: policy(),
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: false,
    }
}

#[tokio::test]
async fn a_session_runs_the_servers_codex_with_the_kept_login() {
    let home = tempfile::tempdir().unwrap();
    let login = RECORDED["statuses"][0]["login"].clone();
    let config = json!({ "config": { "setupMode": "managed", "binaryPath": "/own/codex" } });
    let mut started = None;
    let server = Server {
        version: Some("0.156.1".to_owned()),
        login,
        ..Server::default()
    };
    let (factory, _) = factory_with(home.path(), 0, |host| {
        started = Some(cannot_start(host, server));
    });
    let adapter = factory
        .adapter(&from(json!("codex-work")), &config)
        .unwrap();
    let shared = home.path().join(".codex").display().to_string();
    assert_eq!(adapter.continuation_key(), format!("codex:home:{shared}"));
    assert!(adapter.open_session(open()).await.is_err());
    let command = started.unwrap().lock().unwrap().pop().unwrap();
    assert_eq!(command.program, "/opt/codex");
    let asks = r#"auth={command="/opt/talia",args=["--token"],"#;
    assert!(command.args.iter().any(|arg| arg.contains(asks)));
    let own = home.path().join("state/providers/codex/codex-work/shadow");
    assert_eq!(command.env[std::ffi::OsStr::new("CODEX_HOME")], *own);
    assert!(own.join("sessions").is_symlink());

    // Without somebody signed in nothing starts, not even another account.
    let mut started = None;
    let server = Server {
        version: Some("0.156.1".to_owned()),
        ..Server::default()
    };
    let (factory, _) = factory_with(home.path(), 0, |host| {
        started = Some(cannot_start(host, server));
    });
    let adapter = factory
        .adapter(&from(json!("codex-work")), &config)
        .unwrap();
    let error = adapter.open_session(open()).await.err().unwrap();
    let error = format!("{error:?}");
    assert!(error.contains("Sign in with ChatGPT"), "{error}");
    assert!(started.unwrap().lock().unwrap().is_empty());
}

fn question(config: &Value) -> TextQuestion {
    let selection = json!({
        "instanceId": "codex-work",
        "model": "mine",
        "options": [{ "id": "serviceTier", "value": "priority" }],
    });
    TextQuestion {
        project: None,
        instance: config.clone(),
        selection: from(selection),
        cwd: "/".to_owned(),
        prompt: "Name it".to_owned(),
        attachments: Vec::new(),
        schema: r#"{"properties":{"title":{}}}"#,
        for_title: true,
    }
}

/// Codex by itself has the login of the person, whose account would pay.
#[tokio::test]
async fn nothing_runs_with_another_login() {
    let config = json!({ "config": {
        "setupMode": "managed", "binaryPath": "/own/codex", "customModels": ["mine"],
    } });
    let signed_in = RECORDED["statuses"][0]["login"].clone();
    let version = || Some("0.156.1".to_owned());
    let not_installed = Server {
        login: signed_in.clone(),
        ..Server::default()
    };
    let signed_out = Server {
        version: version(),
        ..Server::default()
    };
    let ready = Server {
        version: version(),
        login: signed_in,
        ..Server::default()
    };
    for (server, starts) in [
        // Nobody can install one.
        (None, 0),
        (Some(not_installed), 0),
        (Some(signed_out), 0),
        // The check, the skills of a folder (twice), a title and a session.
        (Some(ready), 5),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut started = None;
        let (factory, _) = factory_with(home.path(), 0, |host| {
            let is_there = server.is_some();
            started = Some(cannot_start(host, server.unwrap_or_default()));
            if !is_there {
                host.managed = None;
            }
        });
        let id = from(json!("codex-work"));
        let status = factory.status(&id, &config).unwrap().unwrap();
        let machine = status.check(0).await;
        assert!(status.limits(0).await.is_none());
        assert!(status.folder("/", &machine).await.is_none());
        assert!(factory.ask(&question(&config)).await.is_err());
        if let Ok(adapter) = factory.adapter(&id, &config) {
            assert!(adapter.open_session(open()).await.is_err());
        }
        let started = started.unwrap();
        let started = started.lock().unwrap();
        assert_eq!(started.len(), starts);
        for command in &*started {
            assert_eq!(command.program, "/opt/codex");
            let provider = r#"model_provider="openai_token_sharing""#;
            assert!(
                command.args.iter().any(|arg| arg == provider),
                "{command:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_title_is_written_with_the_kept_login() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("codex");
    let script = r#"#!/bin/sh
printf '%s\n' "$@" > "$0.$1"
[ "$1" = exec ] || { echo '[]'; exit; }
while [ "$1" != --output-last-message ]; do shift; done
echo '{"title":"Named"}' > "$2"
"#;
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (factory, _) = factory_with(home.path(), 0, |host| {
        let server = Arc::new(Server {
            version: Some("0.156.1".to_owned()),
            login: RECORDED["statuses"][0]["login"].clone(),
            path: Some(path.clone()),
            ..Server::default()
        });
        host.managed = Some(Managed {
            programs: Arc::clone(&server) as _,
            logins: server,
        });
        host.process_env
            .insert("PATH".into(), "/usr/bin:/bin".into());
        host.spawn = Arc::new(talia_codex_client::spawn);
    });
    let config = json!({ "config": { "setupMode": "managed", "customModels": ["mine"] } });
    let answer = factory.ask(&question(&config)).await;
    assert_eq!(answer, Ok(json!({ "title": "Named" })));
    let args = std::fs::read_to_string(path.with_extension("exec")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&r#"model_provider="openai_token_sharing""#));
    // The list of the account does not have the person's own models, yet they
    // are asked for by their name.
    assert!(args.contains(&"mine"));
    // OpenAI refuses a tier with a shared subscription.
    assert!(!args.iter().any(|arg| arg.contains("service_tier")));
}

/// Whoever signs out does not leave a title behind that is still being written.
#[tokio::test]
async fn a_title_ends_when_the_person_signs_out() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("codex");
    let script = "#!/bin/sh\n[ \"$1\" = exec ] && exec sleep 600\necho '[]'\n";
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let signed_out = CancellationToken::new();
    let (factory, _) = factory_with(home.path(), 0, |host| {
        let server = Arc::new(Server {
            version: Some("0.156.1".to_owned()),
            login: RECORDED["statuses"][0]["login"].clone(),
            path: Some(path.clone()),
            pass: SignInPass(vec![signed_out.clone()]),
            ..Server::default()
        });
        host.managed = Some(Managed {
            programs: Arc::clone(&server) as _,
            logins: server,
        });
        host.process_env
            .insert("PATH".into(), "/usr/bin:/bin".into());
        host.spawn = Arc::new(move |command| {
            let started = talia_codex_client::spawn(command);
            if command.args[0] == "exec" {
                signed_out.cancel();
            }
            started
        });
    });
    let config = json!({ "config": { "setupMode": "managed" } });
    let question = question(&config);
    let answer = tokio::time::timeout(Duration::from_secs(20), factory.ask(&question)).await;
    let changing = "Provider sign-in is changing. Try again after it finishes.";
    assert_eq!(answer.expect("it went on"), Err(changing.to_owned()));
}

/// The program can be removed when the session is over, not before.
#[tokio::test]
async fn a_session_holds_the_program() {
    let home = tempfile::tempdir().unwrap();
    let held = Arc::new(());
    let (factory, mut codexes) = factory_with(home.path(), 1, |host| {
        let server = Arc::new(Server {
            version: Some("0.156.1".to_owned()),
            login: RECORDED["statuses"][0]["login"].clone(),
            held: Arc::clone(&held),
            ..Server::default()
        });
        host.managed = Some(Managed {
            programs: Arc::clone(&server) as _,
            logins: server,
        });
    });
    let config = json!({ "config": { "setupMode": "managed" } });
    let session = crate::codex::session(&factory, "codex", &config, &mut codexes[0]).await;
    assert_eq!(Arc::strong_count(&held), 3);
    assert!(home.path().join(".codex").is_dir());
    session.close().await;
    drop(session);
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert_eq!(Arc::strong_count(&held), 2);
}

pub fn mcp() -> Arc<McpSessions> {
    let sessions = McpSessions::default();
    sessions.set(McpSession {
        thread_id: from(json!("thread")),
        instance_id: from(json!("codex")),
        credential_id: "credential".to_owned(),
        endpoint: "http://127.0.0.1:1/mcp".to_owned(),
        authorization: Secret::new("Bearer none".to_owned()),
        capabilities: BTreeSet::default(),
        subagent: false,
        tools: McpTools::default(),
        project: None,
        missing_tools: BTreeSet::default(),
    });
    Arc::new(sessions)
}

fn turn(thread: ProviderThread) -> StartTurn {
    let selection: ModelSelection = from(json!({
        "instanceId": "codex", "model": "gpt",
        "options": [{ "id": "serviceTier", "value": "priority" }],
    }));
    StartTurn {
        thread_id: from(json!("thread")),
        app_thread: from(json!({
            "id": "thread", "createdBy": "user", "creationSource": "web",
            "projectId": "project", "title": "A thread",
            "providerInstanceId": "codex", "modelSelection": selection,
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null, "activeProviderThreadId": thread.id,
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread",
            },
            "forkedFrom": null, "createdAt": thread.created_at, "updatedAt": thread.created_at,
            "archivedAt": null, "settledOverride": null, "settledAt": null,
            "lastVisitedAt": null, "deletedAt": null,
        })),
        run_id: from(json!("run")),
        run_ordinal: 1,
        native_thread_has_turns: Some(false),
        provider_turn_ordinal: 1,
        restart_continuation_of: None,
        resume: false,
        attempt_id: from(json!("attempt")),
        root_node_id: from(json!("node")),
        provider_thread: thread,
        message: TurnMessage {
            message_id: from(json!("message")),
            text: "Hello".to_owned(),
            attachments: Vec::new(),
            created_by: "user".to_owned(),
            creation_source: "web".to_owned(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        inline_context_length: None,
        model_selection: selection,
        runtime_policy: policy(),
        app_context: Vec::new(),
        agent_feedback: None,
    }
}

/// OpenAI refuses a service tier with a shared subscription, and Codex has no
/// agents of its own then, so it is not told of them.
#[tokio::test]
async fn a_turn_leaves_out_what_is_refused() {
    let mut asked = Vec::new();
    for mode in ["existing", "managed"] {
        let home = tempfile::tempdir().unwrap();
        let (factory, mut codexes) = factory_with(home.path(), 1, |host| {
            host.mcp = mcp();
            let server = Arc::new(Server {
                version: Some("0.156.1".to_owned()),
                login: RECORDED["statuses"][0]["login"].clone(),
                ..Server::default()
            });
            host.managed = Some(Managed {
                programs: Arc::clone(&server) as _,
                logins: server,
            });
        });
        let codex = &mut codexes[0];
        let config = json!({ "config": { "setupMode": mode } });
        let session = crate::codex::session(&factory, "codex", &config, codex).await;
        let (thread, ()) = tokio::join!(
            session.ensure_thread(ensure()),
            codex.answers("thread/start", native()),
        );
        let started = json!({ "turn": { "id": "turn", "status": "inProgress", "items": [] } });
        let (_, params) = tokio::join!(
            session.start_turn(turn(thread.unwrap())),
            codex.takes("turn/start", started),
        );
        asked.push(params);
    }
    let [own, shared] = asked.try_into().unwrap();
    assert_eq!(own["serviceTier"], "priority");
    assert_eq!(shared["serviceTier"], Value::Null);
    let sections = |params: &Value| {
        let context = params["additionalContext"].as_object().unwrap();
        let sections = context
            .iter()
            .filter(|(key, _)| key.starts_with("talia_orchestration"));
        let texts = sections.map(|(_, entry)| entry["value"].as_str().unwrap().to_owned());
        texts.collect::<Vec<_>>()
    };
    let recorded =
        talia_agent_names::recorded(include_str!("../../data/instructions.json")).unwrap();
    assert_eq!(json!(sections(&own)), recorded["orchestration"]);
    assert_eq!(json!(sections(&shared)), recorded["orchestration_alone"]);
    assert_ne!(own, shared);
}

/// `request_user_input` works in Plan mode only.
#[tokio::test]
async fn a_turn_is_told_how_to_ask_by_its_mode() {
    for (mode, told) in [
        (
            ProviderInteractionMode::Default,
            talia_agent_names::ASK_CODEX,
        ),
        (
            ProviderInteractionMode::Plan,
            talia_agent_names::ASK_CODEX_PLAN,
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let (factory, mut codexes) = factory_with(home.path(), 1, |host| host.mcp = mcp());
        let codex = &mut codexes[0];
        let session = crate::codex::session(&factory, "codex", &json!({}), codex).await;
        let (thread, ()) = tokio::join!(
            session.ensure_thread(ensure()),
            codex.answers("thread/start", native()),
        );
        let mut turn = turn(thread.unwrap());
        turn.runtime_policy.interaction_mode = mode;
        let started = json!({ "turn": { "id": "turn", "status": "inProgress", "items": [] } });
        let (_, params) =
            tokio::join!(session.start_turn(turn), codex.takes("turn/start", started),);
        assert_eq!(params["additionalContext"]["talia_asking"]["value"], told);
    }
}

/// The Codex that stays to tell the skills of folders has the program, and
/// ends when the person signs out.
#[tokio::test]
async fn the_codex_of_the_skills_ends_when_the_person_signs_out() {
    let home = tempfile::tempdir().unwrap();
    let (held, signed_out) = (Arc::new(()), CancellationToken::new());
    let ends = Arc::new(AtomicUsize::new(0));
    let (factory, mut codexes) = factory_with(home.path(), 1, |host| {
        let server = Arc::new(Server {
            version: Some("0.156.1".to_owned()),
            login: RECORDED["statuses"][0]["login"].clone(),
            held: Arc::clone(&held),
            pass: SignInPass(vec![signed_out.clone()]),
            ..Server::default()
        });
        host.managed = Some(Managed {
            programs: Arc::clone(&server) as _,
            logins: server,
        });
        let (spawn, ends) = (Arc::clone(&host.spawn), Arc::clone(&ends));
        host.spawn = Arc::new(move |command| {
            let mut connection = spawn(command)?;
            connection.control = Arc::new(Ends(Arc::clone(&ends)));
            Ok(connection)
        });
    });
    let config = json!({ "config": { "setupMode": "managed" } });
    let status = factory.status(&from(json!("codex")), &config);
    let status = status.unwrap().unwrap();
    let before = Arc::strong_count(&held);
    let tells = tells_skills(&mut codexes[0], "/alpha", true);
    let (catalog, ()) = tokio::join!(status.folder("/alpha", &Value::Null), tells);
    assert!(catalog.is_some());
    settle().await;
    assert_eq!(Arc::strong_count(&held), before + 1);
    assert_eq!(ends.load(Ordering::Relaxed), 0);
    signed_out.cancel();
    settle().await;
    assert_eq!(ends.load(Ordering::Relaxed), 1);
    drop(status);
    settle().await;
    assert_eq!(Arc::strong_count(&held), before);
}
