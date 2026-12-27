//! The feature as the server assembles it.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_app::{
    App, ClientSession, ConfigPart, ConfigParts, Feature, Need, Registry, RpcError, RpcRequest,
    ServerOptions, assemble,
};
use talia_contracts::ProjectId;
use talia_kernel::{
    KeysToTake, ProjectSettings, ProjectSettingsChange, SettingsReader, SettingsWriter,
};
use talia_settings::{SecretFiles, Settings, SettingsClient, SettingsService};
use talia_store::{Options, StateDir, Store};
use tokio_util::sync::CancellationToken;

struct Server {
    options: Arc<ServerOptions>,
    store: Option<Arc<Store>>,
    reader: Arc<Mutex<Option<Need<dyn SettingsReader>>>>,
    projects: Arc<Mutex<Option<Need<dyn ProjectSettings>>>>,
    writer: Arc<Mutex<Option<Need<dyn SettingsWriter>>>>,
    /// What the features before this one put into the config item.
    config: Arc<Mutex<ConfigParts>>,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "test-server"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<ServerOptions>(self.options.clone());
        if let Some(store) = &self.store {
            app.provides::<Store>(store.clone());
        }
        *self.reader.lock().unwrap() = Some(app.needs::<dyn SettingsReader>());
        *self.projects.lock().unwrap() = Some(app.needs::<dyn ProjectSettings>());
        *self.writer.lock().unwrap() = Some(app.needs::<dyn SettingsWriter>());
        *self.config.lock().unwrap() = app.slot::<ConfigParts>().clone();
    }
}

fn options(state_dir: &std::path::Path) -> Arc<ServerOptions> {
    Arc::new(ServerOptions {
        host: None,
        port: 0,
        base_dir: state_dir.to_owned(),
        state_dir: state_dir.to_owned(),
        cwd: state_dir.to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    })
}

/// The feature, started on a state folder.
pub(crate) struct Started {
    pub(crate) app: App,
    server: Server,
    shutdown: CancellationToken,
}

impl Started {
    pub(crate) async fn new(state: &Path) -> Self {
        Self::with_store(state, None).await
    }

    async fn with_store(state: &Path, store: Option<Arc<Store>>) -> Self {
        let server = Server {
            options: options(state),
            store,
            reader: Arc::default(),
            projects: Arc::default(),
            writer: Arc::default(),
            config: Arc::default(),
        };
        let app = assemble(&[&Settings, &server]).unwrap();
        let shutdown = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(shutdown.clone()).await.unwrap();
        }
        Self {
            app,
            server,
            shutdown,
        }
    }

    /// The shares of the config item.
    pub(crate) fn parts(&self) -> Vec<Arc<dyn ConfigPart>> {
        self.server.config.lock().unwrap().0.clone()
    }

    fn reader(&self) -> Arc<dyn SettingsReader> {
        let reader = self.server.reader.lock().unwrap().clone().unwrap();
        reader.get().clone()
    }

    pub(crate) async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        self.app.rpc.call(RpcRequest::local(method, payload)).await
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

#[tokio::test]
async fn reads_the_state_folder_at_start() {
    let state = tempfile::tempdir().unwrap();
    fs::write(
        state.path().join("settings.json"),
        "{ \"enableAgentBrowserAccess\": false, // a comment\n }",
    )
    .unwrap();
    let started = Started::new(state.path()).await;
    assert!(!started.reader().current().enable_agent_browser_access);

    let current = started.parts()[0].current(&ClientSession::default(), &Value::Null);
    assert_eq!(current["settings"]["enableAgentBrowserAccess"], false);
}

#[tokio::test]
async fn an_update_is_written_and_told_to_every_listener() {
    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let mut changes = started.reader().changes();
    let mut events = {
        let config = started.server.config.lock().unwrap();
        config.0[0].events(&ClientSession::default(), &Value::Null)
    };

    let answer = started
        .call(
            "server.updateSettings",
            json!({ "patch": { "enableAgentBrowserAccess": false } }),
        )
        .await
        .unwrap();

    assert_eq!(answer["enableAgentBrowserAccess"], false);
    changes.next().await.unwrap();
    assert!(!started.reader().current().enable_agent_browser_access);
    let event = events.next().await.unwrap();
    assert_eq!(event["type"], "settingsUpdated");
    assert_eq!(event["payload"]["settings"], answer);
    let read = started.call("server.getSettings", json!({})).await.unwrap();
    assert_eq!(read, answer);
    let file = fs::read_to_string(state.path().join("settings.json")).unwrap();
    assert!(
        file.contains("\"enableAgentBrowserAccess\": false"),
        "{file}"
    );
}

#[tokio::test]
async fn an_mcp_secret_is_kept_apart_and_reaches_the_server() {
    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let server = json!({ "transport": {
        "type": "http",
        "url": "https://mcp.example",
        "headers": [{ "name": "Authorization", "value": "not-a-real-token", "sensitive": true }],
    } });
    let answer = started
        .call(
            "server.updateSettings",
            json!({ "patch": { "mcpServers": { "s": server } } }),
        )
        .await
        .unwrap();

    // Neither the client nor the file holds it; whoever starts a session does.
    let shown = &answer["mcpServers"]["s"]["transport"]["headers"][0];
    assert_eq!(shown["value"], "");
    assert_eq!(shown["valueRedacted"], true);
    let file = fs::read_to_string(state.path().join("settings.json")).unwrap();
    assert!(!file.contains("not-a-real-token"), "{file}");
    let settings = serde_json::to_value(&*started.reader().current()).unwrap();
    assert_eq!(
        settings["mcpServers"]["s"]["transport"]["headers"][0]["value"],
        "not-a-real-token"
    );
}

#[tokio::test]
async fn a_projects_settings_are_kept_here() {
    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let projects = started.server.projects.lock().unwrap().clone().unwrap();
    let id = ProjectId::new("p").unwrap();
    let change = ProjectSettingsChange {
        auto_pull: Some(true),
        ..ProjectSettingsChange::default()
    };

    projects.get().update(&id, change).await.unwrap();
    let settings = serde_json::to_value(&*started.reader().current()).unwrap();
    assert_eq!(
        settings["projectSettingsOverrides"]["p"]["defaultAutoPull"],
        true
    );

    projects.get().clear(&id).await.unwrap();
    let settings = serde_json::to_value(&*started.reader().current()).unwrap();
    assert_eq!(settings["projectSettingsOverrides"], json!({}));
}

#[tokio::test(start_paused = true)]
async fn an_edit_beside_the_server_is_read() {
    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let mut changes = started.reader().changes();

    fs::write(
        state.path().join("settings.json"),
        "{ \"enableAgentBrowserAccess\": false }",
    )
    .unwrap();

    tokio::time::timeout(Duration::from_secs(60), changes.next())
        .await
        .unwrap()
        .unwrap();
    assert!(!started.reader().current().enable_agent_browser_access);
}

#[tokio::test]
async fn sweeps_the_settings_of_gone_projects_at_start() {
    let state = tempfile::tempdir().unwrap();
    fs::write(
        state.path().join("settings.json"),
        r#"{"projectSettingsFolded":true,
            "projectSettingsOverrides":{"gone":{"defaultAutoPull":true}}}"#,
    )
    .unwrap();
    let store = Store::open(Options::new(StateDir::new(state.path())));
    let store = Arc::new(store.await.unwrap());

    let started = Started::with_store(state.path(), Some(store.clone())).await;

    let settings = serde_json::to_value(&*started.reader().current()).unwrap();
    assert_eq!(settings["projectSettingsOverrides"], json!({}));
    store.close().await;
}

#[test]
fn a_redacted_secret_is_read_from_its_file() {
    let state = tempfile::tempdir().unwrap();
    fs::write(
        state.path().join("settings.json"),
        r#"{"providerInstances":{"claudeAgent":{"driver":"claudeAgent",
            "environment":[{"name":"API_KEY","value":"","sensitive":true,"valueRedacted":true}]}}}"#,
    )
    .unwrap();
    SecretFiles::new(state.path())
        .set("provider-env-Y2xhdWRlQWdlbnQ-QVBJX0tFWQ", b"not-a-real-key")
        .unwrap();
    let settings = SettingsService::new(state.path()).settings();
    let value = serde_json::to_value(&*settings).unwrap();
    assert_eq!(
        value["providerInstances"]["claudeAgent"]["environment"][0]["value"],
        "not-a-real-key"
    );
}

/// What it deletes does not come back, so only a plain yes counts.
#[tokio::test]
async fn old_tool_calls_are_deleted_only_where_the_file_says_so() {
    for (file, is_on) in [
        (None, false),
        (Some("{}"), false),
        (Some(r#"{"deleteOldToolCalls":false}"#), false),
        (Some(r#"{"deleteOldToolCalls":true}"#), true),
        (Some(r#"{"deleteOldToolCalls":null}"#), false),
        (Some(r#"{"deleteOldToolCalls":"yes"}"#), false),
        (Some(r#"{"deleteOldToolCalls":true"#), false),
        (
            Some(r#"{"deleteOldToolCalls":true,"textGenerationModelSelection":7}"#),
            false,
        ),
    ] {
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("settings.json");
        if let Some(file) = file {
            fs::write(&path, file).unwrap();
        }
        let settings = SettingsService::new(state.path()).settings();
        assert_eq!(
            settings.delete_old_tool_calls == Some(true),
            is_on,
            "{file:?}"
        );
    }
    // Not a file at all.
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(state.path().join("settings.json")).unwrap();
    let settings = SettingsService::new(state.path()).settings();
    assert_eq!(settings.delete_old_tool_calls, None);

    // Nor once it cannot be read any more.
    let state = tempfile::tempdir().unwrap();
    let path = state.path().join("settings.json");
    let on = r#"{"deleteOldToolCalls":true}"#;
    fs::write(&path, on).unwrap();
    let service = Arc::new(SettingsService::new(state.path()));
    service.load().await.unwrap();
    assert_eq!(service.settings().delete_old_tool_calls, Some(true));
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    service.revalidate().await.unwrap_err();
    assert_eq!(service.settings().delete_old_tool_calls, None);
    fs::remove_dir(&path).unwrap();
    fs::write(&path, on).unwrap();
    service.revalidate().await.unwrap();
    assert_eq!(service.settings().delete_old_tool_calls, Some(true));

    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let writer = started.server.writer.lock().unwrap().clone().unwrap();
    for on in [true, false] {
        let patch = json!({ "deleteOldToolCalls": on });
        writer.get().update(patch).await.unwrap();
        assert_eq!(started.reader().current().delete_old_tool_calls, Some(on));
    }
}

#[tokio::test]
async fn a_lasting_yes_to_a_tool_is_kept_for_its_project() {
    let state = tempfile::tempdir().unwrap();
    let started = Started::new(state.path()).await;
    let writer = started.server.writer.lock().unwrap().clone().unwrap();
    let kept = json!({
        "projectId": "p",
        "instanceId": "codex",
        "server": "t3-code",
        "tool": "t3_thread_list",
    });

    let patch = json!({ "rememberCodexMcpToolApproval": kept });
    writer.get().update(patch).await.unwrap();
    let settings = serde_json::to_value(&*started.reader().current()).unwrap();
    assert_eq!(settings["codexMcpToolApprovals"], json!([kept]));
    let file = fs::read_to_string(state.path().join("settings.json")).unwrap();
    assert!(file.contains("t3_thread_list"), "{file}");
}

/// The server hands `update` the payload decoded, where a variable that names a
/// secret holds the reference as its value.
#[tokio::test]
async fn a_decoded_update_saves_the_secret_a_variable_names() {
    let state = tempfile::tempdir().unwrap();
    let service = Arc::new(SettingsService::new(state.path()));
    let reference = json!({ "provider": "vault", "reference": "op://a/b/c" });
    let variable = json!({ "name": "K", "value": reference, "sensitive": true });
    let payload = json!({
        "patch": {},
        "providerInstanceMutation": {
            "operation": "upsert",
            "instanceId": "claudeAgent",
            "instance": { "driver": "claudeAgent", "environment": [variable] },
        },
    });
    let client = SettingsClient {
        secret_references: true,
        http_usage_limit_sources: true,
    };
    let answer = service.update(&payload, client).await.unwrap();
    let saved = &answer["providerInstances"]["claudeAgent"]["environment"][0];
    assert_eq!(saved["secret"], reference);
    let settings = serde_json::to_value(&*service.settings()).unwrap();
    let held = &settings["providerInstances"]["claudeAgent"]["environment"][0];
    assert_eq!(held["secret"], reference);
}

/// A form saves a variable when its name is left and again with its secret, and
/// both can arrive at once. On one worker the task spawned last starts first,
/// so changes that queue only in their own task are written the wrong way round.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn changes_that_arrive_together_are_written_in_their_order() {
    let state = tempfile::tempdir().unwrap();
    let service = Arc::new(SettingsService::new(state.path()));
    let asked = service.clone();
    // Spawned, as the body of a test does not run on the worker.
    let both = tokio::spawn(async move {
        let save = |value: &str| {
            let variable = json!({ "name": "K", "value": value, "sensitive": true });
            let payload = json!({
                "patch": {},
                "providerInstanceMutation": {
                    "operation": "upsert",
                    "instanceId": "claudeAgent",
                    "instance": { "driver": "claudeAgent", "environment": [variable] },
                },
            });
            let service = asked.clone();
            async move {
                service
                    .update(&payload, SettingsClient::default())
                    .await
                    .unwrap();
            }
        };
        tokio::join!(biased; save(""), save("not-a-real-key"));
    });
    both.await.unwrap();
    let settings = serde_json::to_value(&*service.settings()).unwrap();
    let held = &settings["providerInstances"]["claudeAgent"]["environment"][0];
    assert_eq!(held["value"], "not-a-real-key", "{held}");
}

#[tokio::test]
async fn a_sign_in_is_saved_as_a_secret_and_replaced_only_while_unchanged() {
    let state = tempfile::tempdir().unwrap();
    let service = Arc::new(SettingsService::new(state.path()));
    let save = |session: Option<&str>, replacing: Option<&str>| {
        service.save_sign_in(
            "github",
            "GitHub.com",
            session.map(str::to_owned),
            replacing.map(str::to_owned),
        )
    };
    let read = || {
        let settings = serde_json::to_value(&*service.settings()).unwrap();
        settings["sourceControlHosts"]["github"]["signIns"]["github.com"].clone()
    };

    let saved = save(Some("made-up-session"), None).await.unwrap();
    assert_eq!(saved.as_deref(), Some("made-up-session"));
    assert_eq!(read(), "made-up-session");
    let file = fs::read_to_string(state.path().join("settings.json")).unwrap();
    assert!(!file.contains("made-up-session"), "{file}");

    // Somebody else signed in since: the old session's refresh leaves it.
    let kept = save(Some("stale"), Some("an-older-session")).await.unwrap();
    assert_eq!(kept.as_deref(), Some("made-up-session"));
    let next = save(Some("next"), Some("made-up-session")).await.unwrap();
    assert_eq!(next.as_deref(), Some("next"));

    assert_eq!(save(None, Some("next")).await.unwrap(), None);
    assert_eq!(read(), Value::Null);
}

/// An import into a talia in use brings the settings and keybindings of the
/// other app: what somebody set here stays.
#[tokio::test]
async fn takes_in_what_the_other_app_has_besides() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let write = |state: &Path, settings: Value, keys: Value| {
        fs::write(state.join("settings.json"), settings.to_string()).unwrap();
        fs::write(state.join("keybindings.json"), keys.to_string()).unwrap();
    };
    let toggle = |key: &str| json!({"key": key, "command": "sidebar.toggle"});
    let script = |key: &str, id: &str| json!({"key": key, "command": format!("script.{id}.run")});
    let account = |name: &str| json!({"driver": "claudeAgent", "displayName": name, "config": {}});
    write(
        mine.path(),
        json!({"sidebarAutoSettleAfterDays": 9, "providerInstances": {"both": account("Mine")}}),
        json!([toggle("mod+alt+1"), script("mod+alt+2", "own")]),
    );
    write(
        theirs.path(),
        json!({"sidebarAutoSettleAfterDays": 3, "providerInstances":
            {"both": account("Theirs"), "work": account("Work")},
            "idleCompaction": "beforeCacheExpires", "compactIdleThreads": true,
            "projectSettingsOverrides": {"there": {"branchNamePrefix": "me"},
                                         "gone": {"branchNamePrefix": "no"}}}),
        json!([
            toggle("mod+alt+7"),
            script("mod+alt+2", "clash"),
            script("mod+alt+3", "test")
        ]),
    );
    let theirs_store = Store::open(Options::new(StateDir::new(theirs.path()))).await;
    theirs_store.unwrap().close().await;
    let store = Store::open(Options::new(StateDir::new(mine.path())))
        .await
        .unwrap();
    let started = Started::with_store(mine.path(), Some(Arc::new(store.clone()))).await;
    let writer = started.server.writer.lock().unwrap().clone().unwrap();
    let ids = [("there".to_owned(), "here".to_owned())].into();

    let take_in = async |before: &BTreeSet<String>| {
        let taken = writer.get().take_in(theirs.path(), &ids, before, None);
        taken.await.unwrap()
    };
    let taken = take_in(&BTreeSet::new()).await;
    assert_eq!(
        taken.taken,
        [
            "idleCompaction",
            "projectSettingsOverrides.here.branchNamePrefix",
            "providerInstances.work"
        ]
    );
    assert_eq!(
        taken.kept,
        ["providerInstances.both", "sidebarAutoSettleAfterDays"]
    );
    assert_eq!(taken.keybindings_taken, ["script.test.run (mod+alt+3)"]);
    assert_eq!(
        taken.keybindings_kept,
        ["sidebar.toggle (mod+alt+7)", "script.clash.run (mod+alt+2)"]
    );
    let settings = started.call("server.getSettings", json!({})).await.unwrap();
    assert_eq!(settings["sidebarAutoSettleAfterDays"], 9);
    assert_eq!(settings["idleCompaction"], "beforeCacheExpires");
    assert_eq!(settings["compactIdleThreads"], true);
    let accounts = &settings["providerInstances"];
    assert_eq!(accounts["both"]["displayName"], "Mine");
    assert_eq!(accounts["work"]["displayName"], "Work");
    let written = fs::read_to_string(mine.path().join("settings.json")).unwrap();
    assert!(
        written.contains("\"here\"") && !written.contains("gone"),
        "{written}"
    );
    let keys = fs::read_to_string(mine.path().join("keybindings.json")).unwrap();
    for (key, is_there) in [
        ("mod+alt+1", true),
        ("mod+alt+3", true),
        ("mod+alt+7", false),
    ] {
        assert_eq!(keys.contains(key), is_there, "{key}: {keys}");
    }

    let again = take_in(&BTreeSet::new()).await;
    assert_eq!((again.taken, again.keybindings_taken), (vec![], vec![]));
    let came = [taken.taken, taken.keybindings_taken.clone()].concat();
    assert!(came.iter().all(|name| again.on_both.contains(name)));

    // What came and somebody removed since does not come again.
    let removed = json!({"key": "mod+alt+3", "command": "script.test.run"});
    let removed = started.call("server.removeKeybinding", removed).await;
    removed.unwrap();
    let before = taken.keybindings_taken.iter().cloned().collect();
    assert_eq!(take_in(&before).await.keybindings_taken, [""; 0]);
    let again = take_in(&BTreeSet::new()).await;
    assert_eq!(again.keybindings_taken, taken.keybindings_taken);

    // Keybindings that cannot be read take nothing from the settings.
    let theirs_keys = theirs.path().join("keybindings.json");
    fs::remove_file(&theirs_keys).unwrap();
    fs::create_dir(&theirs_keys).unwrap();
    let newer = json!({"threadGroupsEnabled": true}).to_string();
    fs::write(theirs.path().join("settings.json"), newer).unwrap();
    let last = take_in(&BTreeSet::new()).await;
    assert_eq!(last.taken, ["threadGroupsEnabled"]);
    assert!(last.keybindings_failed.is_some());
    fs::remove_dir(&theirs_keys).unwrap();

    // Nor does what a server runs with instead of settings that it cannot read
    // come, and one bad shortcut does not hold the others back.
    write(
        theirs.path(),
        json!({"defaultRuntimeMode": "careless", "sidebarAutoSettleAfterDays": 3}),
        json!([script("mod+alt+5", "new"), {"key": 5}]),
    );
    let before = fs::read_to_string(mine.path().join("settings.json")).unwrap();
    let last = take_in(&BTreeSet::new()).await;
    let after = fs::read_to_string(mine.path().join("settings.json")).unwrap();
    assert_eq!((last.taken, after), (vec![], before));
    let why = r#"this version of talia cannot read settings.json at ["defaultRuntimeMode"]"#;
    assert_eq!(last.settings_failed.as_deref(), Some(why));
    assert_eq!(last.keybindings_taken, ["script.new.run (mod+alt+5)"]);
    let why = "1 of the file cannot be read";
    assert_eq!(last.keybindings_failed.as_deref(), Some(why));
    store.close().await;
}

/// Another server pulls the projects that an import brings.
#[tokio::test]
async fn projects_that_came_are_not_pulled_here_too() {
    let folder = tempfile::tempdir().unwrap();
    let started = Started::with_store(folder.path(), None).await;
    let writer = started.server.writer.lock().unwrap().clone().unwrap();
    let mine = json!({"projectSettingsOverrides": {"mine": {"defaultAutoPull": true}}});
    writer.get().update(mine).await.unwrap();
    let projects = ["came".to_owned(), "mine".to_owned()];
    let own = async || {
        let settings = started.call("server.getSettings", json!({})).await.unwrap();
        settings["projectSettingsOverrides"].clone()
    };

    assert!(!writer.get().hold_pulls(&projects).await.unwrap());
    assert_eq!(own().await, json!({"mine": {"defaultAutoPull": true}}));
    writer
        .get()
        .update(json!({"defaultAutoPull": true}))
        .await
        .unwrap();
    assert!(writer.get().hold_pulls(&projects).await.unwrap());
    let held = json!({"mine": {"defaultAutoPull": true}, "came": {"defaultAutoPull": false}});
    assert_eq!(own().await, held);
}

/// A project's row keeps what was set before the settings had it. Where talia
/// has no project yet, nothing may be read from the rows that an import brings.
#[tokio::test]
async fn old_settings_in_the_rows_of_projects_that_come_are_not_read() {
    let (mine, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let there = json!({"projectSettingsFolded": true,
        "projectSettingsOverrides": {"p": {"branchNamePrefix": "me"}}});
    fs::write(theirs.path().join("settings.json"), there.to_string()).unwrap();
    let store = Store::open(Options::new(StateDir::new(theirs.path()))).await;
    store.unwrap().close().await;
    let store = Store::open(Options::new(StateDir::new(mine.path()))).await;
    let store = Arc::new(store.unwrap());
    let started = Started::with_store(mine.path(), Some(Arc::clone(&store))).await;
    let writer = started.server.writer.lock().unwrap().clone().unwrap();

    let came = writer.get().hold_pulls(&["p".to_owned()]).await;
    assert!(!came.unwrap());
    let row = "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json,
            created_at, updated_at, default_thread_env_mode, auto_pull)
        VALUES ('p', 'P', '/p', '[]', '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z',
            'worktree', 1)";
    let wrote = store.write(|tx| Ok::<_, talia_store::Error>(tx.execute(row, [])?));
    assert_eq!(wrote.await.unwrap(), 1);

    let (ids, nothing) = ([("p".to_owned(), "p".to_owned())].into(), BTreeSet::new());
    let taken = writer
        .get()
        .take_in(theirs.path(), &ids, &nothing, None)
        .await;
    let taken = taken.unwrap();
    assert_eq!(taken.taken, ["projectSettingsOverrides.p.branchNamePrefix"]);
    assert_eq!(taken.kept, [""; 0]);
    let settings = started.call("server.getSettings", json!({})).await.unwrap();
    let own = &settings["projectSettingsOverrides"]["p"];
    assert_eq!(own, &json!({"branchNamePrefix": "me"}));

    // Those of an app that has never moved them come from its own rows.
    fs::write(theirs.path().join("settings.json"), "{}").unwrap();
    let old = Store::open(Options::new(StateDir::new(theirs.path()))).await;
    let old = old.unwrap();
    let wrote = old.write(|tx| Ok::<_, talia_store::Error>(tx.execute(row, [])?));
    assert_eq!(wrote.await.unwrap(), 1);
    old.close().await;
    let taken = writer
        .get()
        .take_in(theirs.path(), &ids, &nothing, None)
        .await;
    assert_eq!(
        taken.unwrap().taken,
        [
            "projectSettingsOverrides.p.defaultAutoPull",
            "projectSettingsOverrides.p.defaultThreadEnvMode"
        ]
    );
    store.close().await;
}

/// An import with "Also copy API keys": plain keys go from secret file to secret
/// file, to the entries that came or are the same here.
#[tokio::test]
async fn api_keys_come_where_a_person_let_them() {
    let (mine, copy) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let theirs = tempfile::tempdir().unwrap();
    let account = |url: &str| {
        json!({"driver": "claudeAgent", "config": {}, "environment": [
            {"name": "ANTHROPIC_API_KEY", "value": "", "sensitive": true},
            {"name": "ANTHROPIC_AUTH_TOKEN", "value": "", "sensitive": true},
            {"name": "ANTHROPIC_BASE_URL", "value": url, "sensitive": false},
        ]})
    };
    let google = json!({"driver": "antigravity", "config": {"apiKey": ""}});
    let settings = |instances: Value| json!({ "providerInstances": instances }).to_string();
    let of_mine = settings(json!({"moved": account("https://mine.example"), "google": google}));
    fs::write(mine.path().join("settings.json"), of_mine).unwrap();
    // As an import makes its copy: with the entries, without a key.
    let of_copy = settings(json!({
        "work": account("https://theirs.example"),
        "moved": account("https://theirs.example"),
        "google": google,
    }));
    fs::write(copy.path().join("settings.json"), of_copy).unwrap();

    let of_variable = |instance: &str, name: &str| {
        let encode = |text: &str| URL_SAFE_NO_PAD.encode(text);
        format!("provider-env-{}-{}", encode(instance), encode(name))
    };
    let encode = |text: &str| URL_SAFE_NO_PAD.encode(text);
    let of_google = { ["google", "antigravity", "apiKey"].map(encode) }.join("-");
    let of_google = format!("provider-config-{of_google}");
    let there = SecretFiles::new(theirs.path());
    let of_work = of_variable("work", "ANTHROPIC_API_KEY");
    let of_moved = of_variable("moved", "ANTHROPIC_API_KEY");
    let token = of_variable("work", "ANTHROPIC_AUTH_TOKEN");
    for (name, key) in [
        (&*of_work, "made-up-work"),
        (&*of_moved, "made-up-moved"),
        (&*token, "made-up-token"),
        (&*of_google, "made-up-google"),
        ("voice-cloud-openai", "made-up-openai"),
        ("voice-cloud-xai", "made-up-xai"),
        ("server-signing-key", "made-up-signing"),
    ] {
        there.set(name, key.as_bytes()).unwrap();
    }
    let of_theirs = || -> Vec<(OsString, Vec<u8>, SystemTime)> {
        let files = fs::read_dir(theirs.path().join("secrets")).unwrap();
        let mut files: Vec<_> = files
            .map(|file| {
                let file = file.unwrap();
                let changed = file.metadata().unwrap().modified().unwrap();
                (file.file_name(), fs::read(file.path()).unwrap(), changed)
            })
            .collect();
        files.sort();
        files
    };
    let before = of_theirs();

    let store = Store::open(Options::new(StateDir::new(copy.path()))).await;
    store.unwrap().close().await;
    let store = Store::open(Options::new(StateDir::new(mine.path()))).await;
    let store = Arc::new(store.unwrap());
    let started = Started::with_store(mine.path(), Some(Arc::clone(&store))).await;
    let own = json!({"patch": {"cloudSpeechCredentials": {"openai": "typed-here"}}});
    let own = started.call("server.updateSettings", own).await;
    own.unwrap();
    let writer = started.server.writer.lock().unwrap().clone().unwrap();
    // As the look before an import names them.
    let places = [
        "providerInstances.work.environment.ANTHROPIC_API_KEY",
        "providerInstances.moved.environment.ANTHROPIC_API_KEY",
        "providerInstances.google.config.apiKey",
        "cloudSpeechCredentials.openai",
        "cloudSpeechCredentials.xai",
    ]
    .map(str::to_owned);
    let wanted = KeysToTake {
        state: theirs.path(),
        places: &places,
    };
    let take_in = async |keys: Option<KeysToTake<'_>>| {
        let (ids, nothing) = (BTreeMap::new(), BTreeSet::new());
        let taken = writer.get().take_in(copy.path(), &ids, &nothing, keys);
        taken.await.unwrap()
    };
    let here = SecretFiles::new(mine.path());
    let key = |name: &str| {
        let key = here.get(name).unwrap();
        key.map(|key| String::from_utf8(key).unwrap())
    };

    // Nobody asked for them.
    let taken = take_in(None).await;
    assert_eq!(taken.taken, ["providerInstances.work"]);
    assert_eq!(taken.keys, None);
    assert_eq!((key(&of_work), key("voice-cloud-xai")), (None, None));

    // No other key is read than those that the person was told of.
    let one = KeysToTake {
        places: &places[4..],
        ..wanted
    };
    let keys = take_in(Some(one)).await.keys.unwrap();
    assert_eq!(keys.taken, ["cloudSpeechCredentials.xai"]);
    assert_eq!(key(&of_work), None);

    let taken = take_in(Some(wanted)).await;
    let keys = taken.keys.clone().unwrap();
    assert_eq!(
        keys.taken,
        [
            "providerInstances.google.config.apiKey",
            "providerInstances.work.environment.ANTHROPIC_API_KEY",
        ]
    );
    let of_speech = [
        "cloudSpeechCredentials.openai",
        "cloudSpeechCredentials.xai",
    ];
    assert_eq!(keys.here, of_speech);
    // The account is the same one with its key, and says which it has.
    assert!(taken.on_both.contains(&"providerInstances.work".to_owned()));
    let variables = &taken.here.0["providerInstances"]["work"]["environment"];
    let marks = [0, 1].map(|nth| variables[nth]["valueRedacted"] == true);
    assert_eq!(marks, [true, false]);
    let of_another = "providerInstances.moved.environment.ANTHROPIC_API_KEY";
    assert_eq!(keys.apart, [of_another]);
    assert_eq!(keys.failed, [""; 0]);
    assert_eq!(key(&of_work).as_deref(), Some("made-up-work"));
    assert_eq!(key(&of_google).as_deref(), Some("made-up-google"));
    assert_eq!(key("voice-cloud-xai").as_deref(), Some("made-up-xai"));
    assert_eq!(key("voice-cloud-openai").as_deref(), Some("typed-here"));
    // It would go to another address; it is no plain key; it is no setting.
    for name in [&*of_moved, &*token, "server-signing-key"] {
        assert_eq!(key(name), None, "{name}");
    }
    assert_eq!(of_theirs(), before);
    // The agents get it as one that was typed in, and nobody is shown one.
    let reader = started.server.reader.lock().unwrap().clone().unwrap();
    let held = serde_json::to_string(&*reader.get().current()).unwrap();
    assert!(held.contains("made-up-work"), "{held}");
    let shown = started.call("server.getSettings", json!({})).await.unwrap();
    let written = fs::read_to_string(mine.path().join("settings.json")).unwrap();
    for told in [format!("{taken:?}"), shown.to_string(), written] {
        assert!(
            !told.contains("made-up") && !told.contains("typed-here"),
            "{told}"
        );
    }

    // One that is here stays, also when there is another by now.
    there.set(&of_work, b"made-up-later").unwrap();
    let keys = take_in(Some(wanted)).await.keys.unwrap();
    assert_eq!(keys.taken, [""; 0]);
    assert_eq!(keys.here.len(), 4);
    assert_eq!(key(&of_work).as_deref(), Some("made-up-work"));

    // Behind a link is something else than what that server wrote.
    let secrets = theirs.path().join("secrets");
    let elsewhere = theirs.path().join("elsewhere");
    fs::write(&elsewhere, "made-up-elsewhere").unwrap();
    let of_xai = secrets.join("voice-cloud-xai.bin");
    fs::remove_file(&of_xai).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &of_xai).unwrap();
    let keys = take_in(Some(wanted)).await.keys.unwrap();
    assert_eq!(keys.failed, ["cloudSpeechCredentials.xai"]);

    // Nobody can say which keys there are then.
    let broken = json!({"defaultRuntimeMode": "careless"}).to_string();
    fs::write(copy.path().join("settings.json"), broken).unwrap();
    let taken = take_in(Some(wanted)).await;
    assert!(taken.settings_failed.is_some());
    assert_eq!(taken.keys, None);
    store.close().await;
}
