//! Which instances and sessions a change of credentials concerns.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{ClientSession, RpcError, RpcRequest, RpcSink, SinkClosed, Streaming, Want};
use talia_codex::managed::Logins;
use talia_contracts::ServerSettings;
use talia_kernel::testing::id;
use talia_kernel::*;
use talia_model::*;
use talia_prims::{ManualClock, SystemRandom};
use talia_provider::{AdapterEvents, OpenSession, SessionRuntime};
use talia_providers::{Host, Timeouts};
use talia_sign_ins::chatgpt::Place;
use talia_sign_ins::service::{
    ChatGpt, Deps, HandOff, SignIns, Source, Subscribe, answer, consume_reset_credit,
};
use tokio::sync::{Notify, mpsc, watch};

const LINK: &str = "https://claude.ai/oauth/authorize?abc123";

/// A thread for each of these sessions: its id, instance and status.
struct Threads(Vec<(&'static str, &'static str, &'static str)>);

const AT: &str = "1970-01-01T00:00:00.000Z";

#[async_trait]
impl Reads for Threads {
    async fn find_thread(&self, _: &ThreadId) -> Result<Option<Thread>, ReadError> {
        unreachable!()
    }
    async fn thread_records(
        &self,
        _: &ThreadId,
        _: &[RecordField],
        _: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        unreachable!()
    }
    async fn turn_item(&self, _: &ThreadId, _: &TurnItemId) -> Result<Option<TurnItem>, ReadError> {
        unreachable!()
    }
    async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
        Ok(self.0.iter().map(|(session, ..)| id(session)).collect())
    }
    async fn recovery_records(&self, thread: &ThreadId) -> Result<ThreadRecords, ReadError> {
        let of_thread = |(session, ..): &&(&str, &str, &str)| *session == thread.as_str();
        let (session, instance, status) = self.0.iter().find(of_thread).unwrap();
        // The thread has moved on to another instance.
        let record = serde_json::from_value(json!({
            "createdBy": "user", "creationSource": "web", "id": thread, "projectId": "project:1",
            "title": "A thread", "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "gpt-5.4"},
            "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
            "worktreePath": null, "activeProviderThreadId": null,
            "lineage": {"parentThreadId": null, "relationshipToParent": null, "rootThreadId": thread},
            "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
            "settledOverride": null, "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
        }));
        let mut records = ThreadRecords::of(record.unwrap());
        let capabilities = include_str!("../../../talia-sessions/tests/upstream/capabilities.json");
        let capabilities: Value = serde_json::from_str(capabilities).unwrap();
        let session = json!({
            "id": session, "driver": "claudeAgent", "providerInstanceId": instance,
            "status": status, "cwd": "/", "model": null, "capabilities": capabilities,
            "createdAt": AT, "updatedAt": AT, "lastError": null,
        });
        let session = serde_json::from_value(session).unwrap();
        records.provider_sessions = vec![session];
        Ok(records)
    }
}

#[derive(Default)]
struct Released(Mutex<Vec<String>>, Held);

/// The session "held" ends when it is let go.
#[derive(Default)]
struct Held {
    reached: Notify,
    let_go: Notify,
}

#[async_trait]
impl Sessions for Released {
    async fn open(&self, _: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError> {
        unreachable!()
    }
    async fn get(&self, _: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>> {
        unreachable!()
    }
    async fn release(
        &self,
        id: &ProviderSessionId,
        reason: ReleaseReason,
        detail: Option<String>,
    ) -> Result<(), SessionError> {
        assert!(matches!(reason, ReleaseReason::ManualShutdown));
        assert_eq!(detail.as_deref(), Some("Provider sign-in changed."));
        self.0.lock().unwrap().push(id.to_string());
        if id.as_str() == "stuck" {
            return Err(SessionError::WorkspaceMissing("/secret".to_owned()));
        }
        if id.as_str() == "held" {
            self.1.reached.notify_one();
            self.1.let_go.notified().await;
        }
        Ok(())
    }
    async fn detach(
        &self,
        _: &ProviderSessionId,
        _: &ThreadId,
        _: Option<String>,
    ) -> Result<(), SessionError> {
        unreachable!()
    }
    async fn hold_for_turn(&self, _: &ProviderSessionId, _: &ProviderThreadId, _: u64) -> TurnHold {
        unreachable!()
    }
    async fn turn_events(
        &self,
        _: &ProviderSessionId,
        _: &[ProviderThreadId],
    ) -> Result<AdapterEvents, SessionError> {
        unreachable!()
    }
    async fn shutdown(&self) {
        unreachable!()
    }
}

/// Whose account has been read again.
#[derive(Default)]
struct ReadAgain {
    instances: Mutex<BTreeSet<String>>,
    /// What the check hears when it asks for the login that the server keeps.
    heard: Mutex<Vec<(String, String)>>,
    sign_ins: OnceLock<Weak<SignIns>>,
}

#[async_trait]
impl ProviderSnapshots for ReadAgain {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }
    async fn refresh(&self, instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        let sign_ins = self.sign_ins.get().and_then(Weak::upgrade).unwrap();
        if let Err(error) = sign_ins.login(instance).await {
            self.heard
                .lock()
                .unwrap()
                .push((instance.to_string(), error));
        }
        self.instances.lock().unwrap().insert(instance.to_string());
        Vec::new()
    }
}

struct Settings(watch::Sender<Arc<ServerSettings>>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        self.0.borrow().clone()
    }
    fn changes(&self) -> BoxStream<'static, ()> {
        let changes = self.0.subscribe();
        Box::pin(futures_util::stream::unfold(
            changes,
            async |mut changes| {
                changes.changed().await.ok()?;
                Some(((), changes))
            },
        ))
    }
}

pub struct World {
    pub clock: ManualClock,
    pub folder: tempfile::TempDir,
    settings: Arc<Settings>,
    released: Arc<Released>,
    read_again: Arc<ReadAgain>,
    pub sign_ins: Arc<SignIns>,
}

fn settings(instances: &Value) -> Arc<ServerSettings> {
    Arc::new(serde_json::from_value(json!({"providerInstances": instances})).unwrap())
}

impl World {
    pub fn new(sessions: Vec<(&'static str, &'static str, &'static str)>) -> Self {
        let nowhere = Place {
            discovery: "http://127.0.0.1:9/".to_owned(),
            ..Place::default()
        };
        Self::at(sessions, nowhere)
    }

    /// `claudeAgent` and `twin` share a home, `apart` has its own. ChatGPT's
    /// sign-in is at `place`.
    pub fn at(sessions: Vec<(&'static str, &'static str, &'static str)>, place: Place) -> Self {
        Self::using(sessions, place, true)
    }

    fn using(
        sessions: Vec<(&'static str, &'static str, &'static str)>,
        place: Place,
        is_used: bool,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let claude = folder.path().join("claude");
        let script = format!("#!/bin/sh\necho {LINK}\n[ \"$2\" = login ] && read -r code\n");
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let world_settings = Arc::new(Settings(watch::Sender::new(settings(&json!({})))));
        let released = Arc::new(Released::default());
        let read_again = Arc::new(ReadAgain::default());
        let env = [
            ("PATH", "/usr/bin:/bin".into()),
            ("HOME", folder.path().into()),
        ];
        let current = Arc::clone(&world_settings);
        let clock = ManualClock::default();
        let sign_ins = SignIns::new(Deps {
            runtime: None,
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: crate::codex::random_ids(),
            },
            host: Host {
                env: env.map(|(name, value)| (name.into(), value)).into(),
                state_dir: folder.path().into(),
                managed_dir: folder.path().join("managed"),
                timeouts: Timeouts::default(),
                models: Arc::new(talia_claude::ClaudeModels::bundled()),
            },
            settings: Arc::new(move || current.current()),
            reads: Arc::new(Threads(sessions)),
            sessions: Arc::clone(&released) as _,
            catalogs: Arc::default(),
            acp: None,
            secrets: None,
            snapshots: Some(Arc::clone(&read_again) as _),
            chatgpt: ChatGpt {
                is_used,
                place,
                random: Arc::new(SystemRandom),
                environment_id: "here".to_owned(),
                origin: "http://127.0.0.1:3773".to_owned(),
                program: "/opt/talia".into(),
            },
        });
        let _ = read_again.sign_ins.set(Arc::downgrade(&sign_ins));
        let world = Self {
            clock,
            settings: world_settings,
            folder,
            released,
            read_again,
            sign_ins,
        };
        world.configure(&world.instances());
        world
    }

    fn claude(&self) -> PathBuf {
        self.folder.path().join("claude")
    }

    fn instances(&self) -> Value {
        let claude = |home: Option<&str>| {
            let mut entry =
                json!({"driver": "claudeAgent", "config": {"binaryPath": self.claude()}});
            if let Some(home) = home {
                entry["config"]["homePath"] = json!(self.folder.path().join(home));
            }
            entry
        };
        json!({
            "claudeAgent": claude(None), "twin": claude(None), "apart": claude(Some("apart")),
        })
    }

    fn configure(&self, instances: &Value) {
        self.settings.0.send_replace(settings(instances));
    }

    fn source(&self) -> Source {
        let sign_ins = Arc::clone(&self.sign_ins);
        Source(Arc::new(move || Arc::clone(&sign_ins)))
    }

    async fn call(&self, name: &'static str, payload: Value) -> Result<Value, RpcError> {
        answer(self.source(), name, by("me", payload)).await
    }

    /// Follows an instance as the web app does.
    fn follow(&self, instance: &str) -> mpsc::UnboundedReceiver<Value> {
        let (sender, states) = mpsc::unbounded_channel();
        let subscribe = Subscribe {
            source: self.source(),
            settings: Want::ready(Arc::clone(&self.settings) as _),
        };
        let request = by("me", json!({"instanceId": instance}));
        tokio::spawn(async move { subscribe.run(request, &mut Told(sender)).await });
        states
    }

    /// Signs in for another server.
    pub fn hand_off(&self, payload: Value) -> mpsc::UnboundedReceiver<Value> {
        let (sender, states) = mpsc::unbounded_channel();
        let hand_off = HandOff(self.source());
        let request = by("own", payload);
        tokio::spawn(async move { hand_off.run(request, &mut Told(sender)).await });
        states
    }

    fn admits(&self, instance: &str) -> Result<SignInPass, String> {
        let admitted = self.sign_ins.admit(&id(instance));
        admitted.map_err(|cause| cause.to_string())
    }
}

struct Told(mpsc::UnboundedSender<Value>);

#[async_trait]
impl RpcSink for Told {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed> {
        for item in items {
            self.0.send(item).map_err(|_| SinkClosed)?;
        }
        Ok(())
    }
}

fn by(session: &str, payload: Value) -> RpcRequest {
    RpcRequest {
        session: Arc::new(ClientSession {
            session_id: session.to_owned(),
            ..ClientSession::default()
        }),
        ..RpcRequest::local("provider.auth", payload)
    }
}

async fn phase(states: &mut mpsc::UnboundedReceiver<Value>, phase: &str) -> Value {
    loop {
        let state = states.recv().await.unwrap();
        if state["phase"] == phase {
            return state;
        }
    }
}

fn detail(result: Result<Value, RpcError>) -> String {
    match result {
        Err(RpcError::Fail(error)) => {
            assert_eq!(error["_tag"], "ProviderSetupError");
            error["detail"].as_str().unwrap().to_owned()
        }
        other => panic!("no refusal: {other:?}"),
    }
}

#[tokio::test]
async fn instances_with_one_login_change_together() {
    let world = World::new(vec![
        ("own", "claudeAgent", "ready"),
        ("twins", "twin", "running"),
        ("other", "apart", "ready"),
        ("codex", "codex", "ready"),
        ("over", "claudeAgent", "stopped"),
        ("broken", "twin", "error"),
    ]);
    let passes = ["claudeAgent", "twin", "apart"].map(|one| world.admits(one).unwrap());
    let (mut own, mut twin) = (world.follow("claudeAgent"), world.follow("twin"));
    phase(&mut twin, "idle").await;
    let start = |instance: &str| world.call("start", json!({"instanceId": instance}));
    let started = start("claudeAgent").await.unwrap();
    phase(&mut own, "waiting").await;

    assert_eq!(*world.released.0.lock().unwrap(), ["own", "twins"]);
    let told = phase(&mut twin, "idle").await;
    assert_eq!(told["message"], "This provider's shared sign-in changed.");
    let withdrawn = passes.map(|pass| pass.0.iter().any(|token| token.is_cancelled()));
    assert_eq!(withdrawn, [true, true, false]);
    for one in ["claudeAgent", "twin"] {
        let changing = "This provider's sign-in is changing. Try again after it finishes.";
        assert_eq!(world.admits(one).unwrap_err(), changing);
    }
    let shared =
        "Another provider instance is changing this shared sign-in. Finish or cancel it first.";
    assert_eq!(detail(start("twin").await), shared);
    let logout = world.call("logout", json!({"instanceId": "twin"})).await;
    assert_eq!(detail(logout), shared);
    for one in ["apart", "codex", "nobody"] {
        assert!(world.admits(one).is_ok(), "{one}");
    }

    // Another client only sees that it goes on.
    let cancel = json!({"instanceId": "claudeAgent", "flowId": started["flowId"]});
    let another = answer(world.source(), "cancel", by("another", cancel.clone())).await;
    let inactive = "This sign-in is no longer active in this client.";
    assert_eq!(detail(another), inactive);
    world.call("cancel", cancel).await.unwrap();
    assert!(world.admits("twin").is_ok());
    // The login program ran, so both may have another account now.
    let read_again = world.read_again.instances.lock().unwrap().clone();
    assert_eq!(
        read_again,
        ["claudeAgent", "twin"].map(str::to_owned).into()
    );
}

/// Codex accounts share their threads, but each has a login of its own.
#[tokio::test]
async fn codex_accounts_are_told_apart_by_the_home_with_the_login() {
    let world = World::new(vec![
        ("first", "codex", "ready"),
        ("again", "again", "ready"),
        ("work", "work", "ready"),
        ("linked", "linked", "ready"),
    ]);
    // The home of this one is its own, the login in it is not.
    let linked = world.folder.path().join(".codex-linked");
    std::fs::create_dir(&linked).unwrap();
    std::os::unix::fs::symlink("../.codex/auth.json", linked.join("auth.json")).unwrap();
    let codex = world.folder.path().join("codex");
    // Asks nothing and answers nothing.
    std::fs::write(&codex, "#!/bin/sh\nread -r a\nread -r b\n").unwrap();
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    let account = |key: &str, home: &str| {
        let mut config = json!({"binaryPath": codex});
        config[key] = json!(home);
        json!({"driver": "codex", "config": config})
    };
    world.configure(&json!({
        "codex": account("homePath", ""), "again": account("homePath", "~/.codex"),
        "work": account("shadowHomePath", "~/.codex-work"),
        "linked": account("homePath", "~/.codex-linked"),
    }));
    // What tasks for them wait on together.
    let login = |instance: &str| world.sign_ins.credentials(&id(instance));
    assert!(login("codex").is_some_and(|login| !login.kept_here));
    assert_eq!(login("codex"), login("again"));
    assert_eq!(login("codex"), login("linked"));
    assert_ne!(login("codex"), login("work"));
    assert_eq!(login("nobody"), None);
    let start = |instance: &str| world.call("start", json!({"instanceId": instance}));
    start("codex").await.unwrap();
    while world.released.0.lock().unwrap().len() < 3 {
        tokio::task::yield_now().await;
    }
    assert_eq!(
        *world.released.0.lock().unwrap(),
        ["first", "again", "linked"]
    );
    assert!(world.admits("again").is_err());
    assert!(world.admits("linked").is_err());
    assert!(world.admits("work").is_ok());
    start("work").await.unwrap();
    world.sign_ins.close().await;
}

#[tokio::test]
async fn a_session_that_does_not_stop_stops_the_change() {
    let world = World::new(vec![("stuck", "claudeAgent", "ready")]);
    let mut own = world.follow("claudeAgent");
    let logout = world.call("logout", json!({"instanceId": "claudeAgent"}));
    let failed = "Could not stop all sessions for this provider. Try again.";
    assert_eq!(detail(logout.await), failed);
    phase(&mut own, "failed").await;
    let start = world.call("start", json!({"instanceId": "claudeAgent"}));
    start.await.unwrap();
    assert_eq!(phase(&mut own, "failed").await["message"], failed);
}

#[tokio::test]
async fn an_instance_with_other_settings_starts_anew() {
    let world = World::new(Vec::new());
    let mut own = world.follow("claudeAgent");
    let start = world.call("start", json!({"instanceId": "claudeAgent"}));
    start.await.unwrap();
    let waiting = phase(&mut own, "waiting").await;
    let access = world.sign_ins.admit(&id("claudeAgent"));
    assert!(access.is_err());

    // How it is shown, and another instance, are nothing to a sign-in.
    let mut instances = world.instances();
    instances["claudeAgent"]["displayName"] = json!("Renamed");
    instances["claudeAgent"]["accentColor"] = json!("#112233");
    instances["claudeAgent"]["usageAccess"] = json!("allowed");
    instances["apart"]["config"]["homePath"] = json!(world.folder.path().join("elsewhere"));
    world.configure(&instances);
    assert!(world.admits("claudeAgent").is_err(), "it is the same one");
    let start = world.call("start", json!({"instanceId": "claudeAgent"}));
    let still = start.await.unwrap();
    assert_eq!(still["flowId"], waiting["flowId"]);

    instances["claudeAgent"]["environment"] = json!([{"name": "A", "value": "b"}]);
    world.configure(&instances);
    phase(&mut own, "idle").await;
    let cancel = json!({"instanceId": "claudeAgent", "flowId": waiting["flowId"]});
    let inactive = "This sign-in is no longer active in this client.";
    assert_eq!(detail(world.call("cancel", cancel).await), inactive);
    // Once the `claude` of the one before has ended.
    while world.admits("claudeAgent").is_err() {
        tokio::task::yield_now().await;
    }

    instances.as_object_mut().unwrap().remove("twin");
    let mut twin = world.follow("twin");
    phase(&mut twin, "idle").await;
    world.configure(&instances);
    while twin.recv().await.is_some() {}
    world.sign_ins.close().await;
}

/// The login of an instance that is gone may still write to its folder.
#[tokio::test]
async fn nothing_uses_a_login_that_still_ends() {
    let world = World::new(Vec::new());
    let script = format!("#!/bin/sh\ntrap '' TERM\necho {LINK}\nread -r code\n");
    std::fs::write(world.claude(), script).unwrap();
    let mut own = world.follow("claudeAgent");
    let start = |instance: &str| world.call("start", json!({"instanceId": instance}));
    start("claudeAgent").await.unwrap();
    phase(&mut own, "waiting").await;

    let mut instances = world.instances();
    instances["claudeAgent"]["config"]["homePath"] = json!(world.folder.path().join("new"));
    world.configure(&instances);
    let changing = "This provider's sign-in is changing. Try again after it finishes.";
    assert!(world.admits("claudeAgent").is_ok(), "it has another login");
    assert_eq!(world.admits("twin").unwrap_err(), changing);
    assert_eq!(detail(start("twin").await), changing);
    let logout = world.call("logout", json!({"instanceId": "twin"}));
    assert_eq!(detail(logout.await), changing);
    // Back at the old login it is no other: that is still being written.
    world.configure(&world.instances());
    assert_eq!(world.admits("claudeAgent").unwrap_err(), changing);

    // What does not end by itself is killed.
    while world.admits("twin").is_err() {
        world.clock.advance(Duration::from_secs(3)).await;
    }
    assert!(world.admits("claudeAgent").is_ok());
    start("twin").await.unwrap();
    // This one too may ignore that it is asked to end, and time is the test's.
    let close = world.sign_ins.close();
    tokio::pin!(close);
    loop {
        tokio::select! {
            biased;
            () = &mut close => break,
            () = world.clock.advance(Duration::from_secs(3)) => {}
        }
    }
}

/// Whether a reset costs credit twice depends on the key it is asked for with.
#[tokio::test]
async fn a_banked_reset_is_used_up_once() {
    let world = World::new(Vec::new());
    let codex = world.folder.path().join("codex");
    let answers = |answers: &str| {
        let script = format!(
            "#!/bin/sh\nwhile IFS= read -r line; do\n  id=${{line#*\\\"id\\\":}}; id=${{id%%,*}}\n  \
             case \"$line\" in\n  *Credit/consume*) echo \"$line\" >> \"$HOME/asked\"\n    {answers} ;;\n  \
             *initialized*) ;;\n  *) echo \"{{\\\"id\\\":$id,\\\"result\\\":{{}}}}\" ;;\n  esac\ndone\n"
        );
        std::fs::write(&codex, script).unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let account = |more: Value| {
        let mut config = json!({"binaryPath": codex});
        config
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({"driver": "codex", "config": config})
    };
    let mut off = account(json!({}));
    off["enabled"] = json!(false);
    world.configure(&json!({
        "codex": account(json!({})), "same": account(json!({"homePath": "~/.codex"})),
        "off": off, "kept": account(json!({"setupMode": "managed"})),
        "claudeAgent": {"driver": "claudeAgent"},
    }));
    let reset = |instance: &str| {
        let payload = json!({"instanceId": instance});
        consume_reset_credit(world.source(), by("me", payload))
    };
    for (instance, words) in [
        ("nobody", "Provider instance not found."),
        ("off", "This provider is disabled."),
        ("kept", "This provider does not bank reset credits."),
    ] {
        assert_eq!(detail(reset(instance).await), words);
    }
    let none = json!({"outcome": "noCredit"});
    assert_eq!(reset("claudeAgent").await.unwrap(), none);

    // It may have been used, so the next try is the same one, also by an
    // instance with the same login.
    answers("exit 1");
    let failed = "Codex could not redeem the reset credit.";
    assert_eq!(detail(reset("codex").await), failed);
    answers(r#"echo "{\"id\":$id,\"result\":{\"outcome\":\"alreadyRedeemed\"}}""#);
    for instance in ["same", "codex"] {
        let done = json!({"outcome": "alreadyRedeemed"});
        assert_eq!(reset(instance).await.unwrap(), done);
    }
    let asked = std::fs::read_to_string(world.folder.path().join("asked")).unwrap();
    let asked = asked
        .lines()
        .map(|line| serde_json::from_str(line).unwrap());
    let keys: Vec<_> = asked
        .map(|it: Value| it["params"]["idempotencyKey"].clone())
        .collect();
    assert_eq!(keys.len(), 3);
    assert!(keys[0].is_string());
    assert_eq!(keys[0], keys[1]);
    assert_ne!(keys[1], keys[2]);

    // Nobody can read the limits again here.
    answers(r#"echo "{\"id\":$id,\"result\":{\"outcome\":\"reset\"}}""#);
    let applied = reset("codex");
    tokio::pin!(applied);
    let applied = loop {
        tokio::select! {
            done = &mut applied => break done,
            () = world.clock.advance(Duration::from_secs(1)) => {}
        }
    };
    let unconfirmed =
        "The reset was applied, but Codex could not confirm the new limits. Refresh to check.";
    assert_eq!(detail(applied), unconfirmed);
}

/// Its login is the server's: it goes to another server, and comes from one.
#[tokio::test]
async fn a_login_that_the_server_keeps() {
    let world = World::new(vec![("kept", "kept", "ready"), ("other", "codex", "ready")]);
    world.configure(&json!({
        "kept": {"driver": "codex", "config": {"setupMode": "managed"}},
        "codex": {"driver": "codex", "config": {}},
    }));
    let state = phase(&mut world.follow("kept"), "idle").await;
    assert_eq!(state["credentialOwner"], "t3");
    let methods = state["methods"].as_array().unwrap();
    let methods: Vec<_> = methods.iter().map(|method| &method["id"]).collect();
    assert_eq!(methods, ["chatgpt", "chatgpt-change-account"]);

    let of = |instance: &str, more: Value| {
        let mut payload = json!({"instanceId": instance});
        payload
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        payload
    };
    let method = json!({"methodId": "chatgpt"});
    let new = world
        .call("export", of("kept", method.clone()))
        .await
        .unwrap();
    assert_eq!(new, Value::Null, "nobody has signed in yet");
    let secret = json!({"profile": {"credentials": {"accessToken": "a secret"}}});
    let imported = world.call("import", of("kept", secret.clone())).await;
    let invalid = "The transferred ChatGPT connection is invalid or expired.";
    assert_eq!(detail(imported), invalid);
    let own = "This provider does not support ChatGPT profile transfer.";
    assert_eq!(detail(world.call("export", of("codex", method)).await), own);
    assert_eq!(detail(world.call("import", of("codex", secret)).await), own);

    // Nobody answers for ChatGPT here, but the sessions with the login ended.
    let mut states = world.follow("kept");
    world.call("start", of("kept", json!({}))).await.unwrap();
    let failed = phase(&mut states, "failed").await;
    assert_eq!(
        failed["message"],
        "Could not reach ChatGPT sign-in. Try again."
    );
    assert_eq!(*world.released.0.lock().unwrap(), ["kept"]);
    assert!(world.admits("codex").is_ok());
    // The check that follows is not refused because of the sign-in.
    while world.read_again.instances.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let signed_out = "Sign in with ChatGPT to use managed Codex.";
    let heard = world.read_again.heard.lock().unwrap().clone();
    assert_eq!(heard, [("kept".to_owned(), signed_out.to_owned())]);
    world.sign_ins.close().await;
}

/// Nobody signs in to an account that nothing here can run with.
#[tokio::test]
async fn a_login_that_codex_cannot_use_is_not_offered() {
    let world = World::using(Vec::new(), Place::default(), false);
    let managed = json!({"driver": "codex", "enabled": true, "config": {"setupMode": "managed"}});
    world.configure(&json!({"kept": managed}));
    let state = world.follow("kept").recv().await.unwrap();
    // The form for a new account shows this.
    assert_eq!(state["phase"], "failed");
    assert_eq!(state["message"], talia_codex::settings::NOT_YET);
    assert_eq!(state["methods"], json!([]));
    let started = world.call("start", json!({"instanceId": "kept"})).await;
    assert_eq!(detail(started), talia_codex::settings::NOT_YET);
}

#[tokio::test]
async fn a_person_signs_out_in_a_message() {
    let world = World::new(vec![("stuck", "google", "ready")]);
    let google = json!({"driver": "antigravity", "enabled": true});
    let claude = json!({"driver": "claudeAgent", "enabled": true});
    world.configure(&json!({"google": google, "claude": claude}));
    let (google, claude, nobody) = (id("google"), id("claude"), id("nobody"));
    let said = |instance, text, person| world.sign_ins.prompt_command(instance, text, person);
    for (instance, text) in [
        (&google, "hello"),
        (&google, "/logout now"),
        (&google, "/Logout"),
        (&claude, "/logout"),
        (&nobody, "/logout"),
    ] {
        assert_eq!(said(instance, text, false).await, Ok(false), "{text}");
    }
    let only = "Only a person can sign out of a provider from chat. Sign out in Settings.";
    assert_eq!(said(&google, "/logout", false).await, Err(only.to_owned()));
    assert!(world.released.0.lock().unwrap().is_empty());
    // As everywhere, nobody is signed out below a session that goes on.
    let failed = "Could not stop all sessions for this provider. Try again.";
    let signed_out = said(&google, " /logout\n", true).await;
    assert_eq!(signed_out, Err(failed.to_owned()));
    assert_eq!(*world.released.0.lock().unwrap(), ["stuck"]);
}

/// Whoever stops the turn drops what waits for the sign-out.
#[tokio::test]
async fn a_typed_sign_out_goes_on_when_its_turn_is_stopped() {
    let world = World::new(vec![("held", "google", "ready")]);
    world.configure(&json!({"google": {"driver": "antigravity", "enabled": true}}));
    let google = id("google");
    let held = &world.released.1;
    tokio::select! {
        ended = world.sign_ins.prompt_command(&google, "/logout", true) => panic!("{ended:?}"),
        () = held.reached.notified() => {}
    }
    assert!(world.admits("google").is_err());
    let mut states = world.follow("google");
    held.let_go.notify_one();
    let ended = async { while states.recv().await.unwrap()["message"] == Value::Null {} };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    ended.expect("the sign-out did not end");
    assert!(world.admits("google").is_ok());
    // A sign-in ends the sessions too.
    held.let_go.notify_one();
    let started = world.call("start", json!({"instanceId": "google"})).await;
    assert!(started.is_ok(), "{started:?}");
    world.sign_ins.close().await;
}

#[tokio::test]
async fn a_home_kept_in_a_secret_provider_is_not_signed_in_to() {
    let world = World::new(Vec::new());
    let named = |name: &str| {
        json!([{"name": name, "value": "", "sensitive": true,
                "secret": {"provider": "vault", "reference": "key"}}])
    };
    world.configure(&json!({
        "claudeAgent": {
            "driver": "claudeAgent", "config": {"binaryPath": world.claude()},
            "environment": named("CLAUDE_CONFIG_DIR"),
        },
        "codex": {"driver": "codex", "environment": named("CODEX_HOME")},
    }));
    for (instance, variable) in [
        ("claudeAgent", "CLAUDE_CONFIG_DIR"),
        ("codex", "CODEX_HOME"),
    ] {
        for name in ["start", "logout"] {
            let answer = world.call(name, json!({"instanceId": instance})).await;
            let told = format!("{:?}", answer.expect_err("refused"));
            let why = format!("{variable} is kept in a secret provider");
            assert!(told.contains(&why), "{told}");
        }
    }
}

#[tokio::test]
async fn an_instance_without_a_sign_in_says_so() {
    let world = World::new(Vec::new());
    let other = json!({"driver": "acpRegistry", "enabled": true});
    world.configure(&json!({"other": other}));
    let refused = |instance: &str| world.call("start", json!({"instanceId": instance}));
    let unsupported = "This provider does not support sign-in in T3 Code.";
    let state = world.follow("other").recv().await.unwrap();
    assert_eq!(
        (&state["phase"], &state["methods"]),
        (&json!("idle"), &json!([]))
    );
    assert_eq!(detail(refused("other").await), unsupported);
    let unknown = "This provider instance is no longer available.";
    assert_eq!(detail(refused("nobody").await), unknown);
    let mut states = Vec::new();
    let subscribe = Subscribe {
        source: world.source(),
        settings: Want::absent(),
    };
    let request = by("me", json!({"instanceId": "nobody"}));
    let gone = subscribe.run(request, &mut states).await;
    assert_eq!(detail(gone.map(|()| Value::Null)), unknown);
    assert!(states.is_empty());
}
