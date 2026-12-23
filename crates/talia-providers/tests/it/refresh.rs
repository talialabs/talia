//! Refreshing, settings changes and the config stream.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{FutureExt as _, StreamExt};
use serde_json::{Value, json};
use talia_app::{ClientSession, ConfigPart, RpcError, RpcRequest, Unary, Want};
use talia_claude::ClaudeModels;
use talia_claude::catalog::Catalog;
use talia_claude::models::Place;
use talia_claude::online::ManifestSource;
use talia_claude::settings::{Instance, Places, parse_instance, set};
use talia_contracts::{ProviderInstanceId, SecretReference};
use talia_kernel::{
    Cause, DriverFactory, DriverList, ProviderStatus, SecretReader, WorktreeRestore, cause,
};
use talia_model::Thread;
use talia_prims::ManualClock;
use talia_provider::{AdapterCatalog, McpSessions, ProviderAdapter, Secret};
use talia_providers::{
    Adapters, Carried, Config, Drivers, Providers, REFRESH, Refresh, Settings, Source, Timeouts,
};
use tokio::sync::Semaphore;

use crate::machine::Machine;

const NOW: i64 = 1_800_000_000_000;
const FIVE_MINUTES: Duration = Duration::from_secs(5 * 60);

/// A machine with one Claude, `claudeAgent` on the `PATH`, and the rest off.
fn one_claude() -> (Machine, Arc<Providers>) {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let providers = machine.providers(&Arc::new(ManualClock::at(NOW)), Timeouts::default());
    (machine, providers)
}

fn claude(list: &[Value]) -> &Value {
    list.iter()
        .find(|provider| provider["instanceId"] == "claudeAgent")
        .expect("there is a built-in Claude instance")
}

pub(crate) async fn refresh(
    providers: &Arc<Providers>,
    payload: Value,
) -> Result<Vec<Value>, RpcError> {
    let providers = Arc::clone(providers);
    let source: Source = Arc::new(move || Arc::clone(&providers));
    let refresh = Refresh {
        providers: source,
        checkpoints: Want::absent(),
    };
    let answer = refresh.call(RpcRequest::local(REFRESH, payload)).await?;
    Ok(answer["providers"]
        .as_array()
        .expect("the answer lists providers")
        .clone())
}

#[tokio::test]
async fn refreshes_at_the_same_time_share_one_check() {
    let (machine, providers) = one_claude();
    assert_eq!(claude(&providers.current())["installed"], false);
    let (first, second) = tokio::join!(
        providers.refresh(None),
        providers.refresh(Some("claudeAgent"))
    );
    assert_eq!(claude(&first)["status"], "ready");
    assert_eq!(first, second);
    assert_eq!(machine.version_runs("claudeAgent"), 1);
    providers.refresh(Some("claudeAgent")).await;
    assert_eq!(machine.version_runs("claudeAgent"), 2);
}

/// A check that runs may have asked who is signed in before that changed.
#[tokio::test]
async fn a_changed_account_is_checked_after_the_check_that_runs() {
    let (machine, providers) = one_claude();
    tokio::join!(
        async {
            providers.refresh(None).await;
        },
        providers.account_changed("claudeAgent"),
    );
    assert_eq!(machine.version_runs("claudeAgent"), 2);
    providers.account_changed("no_such").await;
    assert_eq!(machine.version_runs("claudeAgent"), 2);
}

#[tokio::test]
async fn the_refresh_method_answers_as_upstreams() {
    let (machine, providers) = one_claude();
    for payload in [
        json!({"limitsOnly": true}),
        json!({"modelCatalogOnly": true}),
    ] {
        assert_eq!(
            refresh(&providers, payload).await.unwrap(),
            Vec::<Value>::new()
        );
    }
    assert_eq!(machine.version_runs("claudeAgent"), 0);

    let all = refresh(&providers, json!({})).await.unwrap();
    assert_eq!(all, providers.current());
    assert_eq!(claude(&all)["models"].as_array().unwrap().len(), 17);

    let omitted = refresh(&providers, json!({"omitProviders": true})).await;
    assert_eq!(omitted.unwrap(), Vec::<Value>::new());
    assert_eq!(machine.version_runs("claudeAgent"), 2);
}

/// A folder is asked about once in five minutes, however many ask, and the
/// machine is not checked for it.
#[tokio::test]
async fn a_folder_is_scanned_once() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let clock = Arc::new(ManualClock::at(NOW));
    let providers = machine.providers(&clock, Timeouts::default());
    providers.refresh(None).await;
    let folder = machine.root.join("work");
    std::fs::create_dir(&folder).unwrap();
    let runs = || {
        let runs = machine.root.join("cases/claudeAgent/runs");
        std::fs::read_to_string(runs).unwrap().lines().count()
    };
    let before = runs();
    let ask = |more: Value| {
        let mut payload = json!({"instanceId": "claudeAgent", "cwd": folder});
        payload
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        refresh(&providers, payload)
    };
    let (one, two) = tokio::join!(ask(json!({})), ask(json!({})));
    assert_eq!(one.unwrap(), two.unwrap());
    ask(json!({})).await.unwrap();
    assert_eq!(runs(), before + 1, "one scan for all");
    assert_eq!(machine.version_runs("claudeAgent"), 1);

    clock.advance(FIVE_MINUTES).await;
    ask(json!({})).await.unwrap();
    assert_eq!(runs(), before + 2, "scanned again when old");

    let found = |list: &[Value]| claude(list)["workspaceSnapshots"][0].clone();
    let skill = folder.join(".claude/skills/pack");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\ndescription: Packs\n---\n").unwrap();
    let list = ask(json!({})).await.unwrap();
    assert_eq!(found(&list)["skills"], json!([]));
    let list = ask(json!({"fresh": true})).await.unwrap();
    assert_eq!(found(&list)["skills"][0]["name"], "pack");
    assert_eq!(
        machine.version_runs("claudeAgent"),
        2,
        "fresh checks the machine"
    );

    // The CLI does not answer: its commands stay, and the next one asks again.
    std::fs::write(machine.root.join("cases/claudeAgent/init-exit"), "1").unwrap();
    clock.advance(FIVE_MINUTES).await;
    let list = ask(json!({})).await.unwrap();
    assert_eq!(found(&list)["slashCommandsPending"], true);
    let counted = runs();
    ask(json!({})).await.unwrap();
    assert_eq!(runs(), counted + 1);
}

/// Knows one worktree that may be gone, and the project's folder of it.
struct Worktree {
    folder: PathBuf,
    project: PathBuf,
}

#[async_trait]
impl WorktreeRestore for Worktree {
    async fn removed(&self, _thread: &Thread) -> Option<String> {
        None
    }

    async fn restore(&self, _thread: &Thread) -> Result<(), Cause> {
        Ok(())
    }

    async fn set_up(&self, _thread: &Thread) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn scan_directory(&self, cwd: &str) -> String {
        match !self.folder.exists() && Path::new(cwd) == self.folder {
            true => self.project.display().to_string(),
            false => cwd.to_owned(),
        }
    }
}

/// A worktree that is gone offers what the project's folder does, until it is
/// back.
#[tokio::test]
async fn a_worktree_that_is_gone_is_scanned_as_its_project() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let providers = machine.providers(&Arc::new(ManualClock::at(NOW)), Timeouts::default());
    providers.refresh(None).await;
    let [folder, project] = ["gone", "project"].map(|name| machine.root.join(name));
    let skill = project.join(".claude/skills/pack");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\ndescription: Packs\n---\n").unwrap();
    providers.know_worktrees(Arc::new(Worktree {
        folder: folder.clone(),
        project: project.clone(),
    }));
    let ask = async || {
        let payload = json!({"instanceId": "claudeAgent", "cwd": folder});
        let list = refresh(&providers, payload).await.unwrap();
        claude(&list)["workspaceSnapshots"][0].clone()
    };

    let found = ask().await;
    assert_eq!(found["cwd"], json!(folder));
    assert_eq!(found["fallbackCwd"], json!(project));
    assert_eq!(found["skills"][0]["name"], "pack");

    // The project's answer does not stand for the folder once it is there.
    std::fs::create_dir(&folder).unwrap();
    let found = ask().await;
    assert_eq!(found["fallbackCwd"], Value::Null);
    assert_eq!(found["skills"], json!([]));
}

/// A worktree that is back while its project is being read in its place: who
/// asked then is not answered with the project's.
#[tokio::test]
async fn a_worktree_that_is_back_during_that_scan_is_scanned_itself() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let providers = machine.providers(&Arc::new(ManualClock::at(NOW)), Timeouts::default());
    providers.refresh(None).await;
    let [folder, project] = ["gone", "project"].map(|name| machine.root.join(name));
    std::fs::create_dir(&project).unwrap();
    providers.know_worktrees(Arc::new(Worktree {
        folder: folder.clone(),
        project,
    }));
    let ask = async || {
        let payload = json!({"instanceId": "claudeAgent", "cwd": folder});
        let list = refresh(&providers, payload).await.unwrap();
        claude(&list)["workspaceSnapshots"][0].clone()
    };

    // The first is at its scan when the second is first polled.
    let (_, second) = tokio::join!(ask(), async {
        std::fs::create_dir(&folder).unwrap();
        ask().await
    });
    assert_eq!(second["cwd"], json!(folder));
    assert_eq!(second["fallbackCwd"], Value::Null);
}

/// A check that fails after one that succeeded keeps what was offered.
#[tokio::test]
async fn one_failed_check_keeps_the_models() {
    let (machine, providers) = one_claude();
    let ready = providers.refresh(None).await;
    let case = machine.root.join("cases/claudeAgent");
    std::fs::write(case.join("init-exit"), "1").unwrap();
    let failed = providers.refresh(None).await;
    let (ready, failed) = (claude(&ready), claude(&failed));
    assert_eq!(failed["status"], "warning");
    assert_eq!(failed["modelsRetained"], true);
    assert_eq!(failed["models"].as_array().unwrap().len(), 17);
    assert_eq!(ready["modelsRetained"], Value::Null);
    // The second failure in a row is believed; the models stay listed.
    let again = providers.refresh(None).await;
    assert_eq!(claude(&again)["models"].as_array().unwrap().len(), 17);
}

#[tokio::test]
async fn the_stream_sends_the_list_when_it_changes() {
    let (machine, providers) = one_claude();
    let shared = Arc::clone(&providers);
    let part = Config(Arc::new(move || Arc::clone(&shared)), Want::absent());
    let session = ClientSession::default();
    let mut events = part.events(&session, &Value::Null);
    assert_eq!(
        part.current(&session, &Value::Null)["providers"],
        Value::from(providers.current())
    );

    providers.refresh(None).await;
    let event = events.next().await.expect("the stream stays open");
    assert_eq!(event["type"], "providerStatuses");
    assert_eq!(event["version"], 1);
    assert_eq!(
        event["payload"]["providers"],
        Value::from(providers.current())
    );

    // A setting that turns Claude off is checked and sent.
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        instances.insert(
            "claudeAgent".into(),
            json!({"driver": "claudeAgent", "enabled": false}),
        );
    });
    // Someone reads the list before the providers hear of the change.
    assert_eq!(claude(&providers.current())["status"], "disabled");
    providers.settings_changed().await;
    let event = events.next().await.expect("the stream stays open");
    let list = event["payload"]["providers"].as_array().unwrap();
    assert_eq!(claude(list)["status"], "disabled");
}

/// Only a client that may manage providers is told, at once and when it changes.
#[tokio::test]
async fn servers_that_did_not_start_are_shown_to_who_may_act() {
    let (_machine, providers) = one_claude();
    let sessions = Arc::new(McpSessions::default());
    let shared = Arc::clone(&providers);
    let source: Source = Arc::new(move || Arc::clone(&shared));
    let part = Config(source, Want::ready(Arc::clone(&sessions)));
    let manager = ClientSession {
        scopes: ["providers:manage".to_owned()].into(),
        ..ClientSession::default()
    };
    let mut events = part.events(&manager, &Value::Null);
    let id = |id: &str| serde_json::from_value(json!(id)).unwrap();
    let thread = serde_json::from_value(json!("thread")).unwrap();
    sessions.failed_to_start(&thread, &id("claudeAgent"), "broken", None);
    let failure = json!([{
        "name": "broken", "definedBy": "agent", "projectId": null, "canDisable": true,
    }]);
    let event = events.next().await.expect("the stream stays open");
    let list = event["payload"]["providers"].as_array().unwrap();
    assert_eq!(claude(list)["mcpStartupFailures"], failure);

    let current = |session: &ClientSession| {
        let part = part.current(session, &Value::Null);
        claude(part["providers"].as_array().unwrap())["mcpStartupFailures"].clone()
    };
    assert_eq!(current(&manager), failure);
    assert_eq!(current(&ClientSession::default()), Value::Null);
}

#[tokio::test]
async fn an_instance_whose_secret_cannot_be_read_says_so() {
    let machine = Machine::new();
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        let entry = json!({"driver": "claudeAgent", "environment": [
            {"name": "KEY", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
        ]});
        instances.insert("locked".to_owned(), entry);
    });
    let providers = machine.providers(&Arc::new(ManualClock::at(NOW)), Timeouts::default());
    let message = |list: &[Value]| {
        let locked = list.iter().find(|one| one["instanceId"] == "locked");
        locked.unwrap()["message"].clone()
    };

    assert_eq!(message(&providers.current()), "Reading secrets…");
    let checked = providers.refresh(Some("locked")).await;
    assert_eq!(
        message(&checked),
        "Could not read KEY from its secret provider. Unlock it, then refresh."
    );
}

/// Answers the download with this build's manifest and one model more.
struct OneModelMore;

#[async_trait]
impl ManifestSource for OneModelMore {
    async fn fetch(&self) -> Option<Vec<u8>> {
        let bundled = include_str!("../../../talia-claude/data/model-manifest.json");
        let mut manifest: Value = serde_json::from_str(bundled).unwrap();
        manifest["updatedAt"] = "2027-01-02T00:00:00Z".into();
        let models = manifest["providers"]["claudeAgent"]["models"].as_array_mut()?;
        models.push(json!({
            "slug": "claude-opus-9", "name": "Claude Opus 9", "status": "current",
        }));
        Some(manifest.to_string().into_bytes())
    }
}

/// A downloaded manifest's models are offered once the list is looked at, and
/// turns are then sent the ids the CLI names for them.
#[tokio::test]
async fn a_new_model_is_offered_and_sent_the_id_the_cli_names() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let init = machine.root.join("cases/claudeAgent/init.json");
    let mut answer: Value = serde_json::from_str(&std::fs::read_to_string(&init).unwrap()).unwrap();
    answer["models"] = json!([{
        "value": "opus", "displayName": "Opus", "description": "",
        "resolvedModel": "us.anthropic.claude-opus-9-v1:0",
    }]);
    std::fs::write(&init, answer.to_string()).unwrap();

    let clock = Arc::new(ManualClock::at(NOW));
    let place = {
        let clock = Arc::clone(&clock);
        move || Place {
            cache: None,
            clock: Arc::clone(&clock) as _,
            checks: Box::new(|| true),
        }
    };
    let models = Arc::new(ClaudeModels::new(Arc::new(OneModelMore), place));
    let mut host = machine.host(Timeouts::default());
    host.models = Arc::clone(&models);
    let settings = Arc::clone(&machine.settings);
    let providers = Providers::new(
        host,
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(talia_kernel::DriverList::default),
        move || Arc::clone(&clock) as Arc<dyn talia_prims::Clock>,
        Want::absent(),
    );
    let offers = |list: &[Value]| {
        let models = claude(list)["models"].as_array().unwrap();
        models.iter().any(|model| model["slug"] == "claude-opus-9")
    };

    providers.refresh(None).await;
    refresh(&providers, json!({"modelCatalogOnly": true}))
        .await
        .unwrap();
    assert!(offers(&providers.current()), "{:?}", providers.current());

    // As a turn in the folder of the check reads its settings.
    let home = machine.root.join("home");
    let mut env = talia_claude_cli::Env::new();
    set(&mut env, "HOME", home.display().to_string());
    let places = Places {
        home,
        managed: machine.root.join("managed"),
    };
    let (claude_settings, _) = parse_instance(&json!({})).unwrap();
    let instance = Instance::new(claude_settings, &[], &env, places);
    let folder = machine.root.join("base/userdata").display().to_string();
    let catalog = Catalog::of(models.manifest().listed());
    let routed = models.routes("claudeAgent").apply(&catalog, None, || {
        instance.model_settings_key(Some(&folder))
    });
    let selection = json!({"instanceId": "claudeAgent", "model": "claude-opus-9"});
    let selection = serde_json::from_value(selection).unwrap();
    let sent = routed.expect("the CLI's ids apply").compile(&selection);
    assert_eq!(sent.api_model_id, "opus");
}

/// Answers the download with this build's manifest, where every Claude Code is
/// broken.
struct AllBroken;

#[async_trait]
impl ManifestSource for AllBroken {
    async fn fetch(&self) -> Option<Vec<u8>> {
        let bundled = include_str!("../../../talia-claude/data/model-manifest.json");
        let mut manifest: Value = serde_json::from_str(bundled).unwrap();
        manifest["updatedAt"] = "2027-01-02T00:00:00Z".into();
        manifest["compatibility"] = json!([{
            "driver": "claudeAgent",
            "t3CodeRange": ">=0.0.1",
            "recommendedRange": ">=9",
            "ranges": [{"range": ">=0.0.1", "status": "broken"}],
        }]);
        Some(manifest.to_string().into_bytes())
    }
}

/// A downloaded manifest rates what was checked before it came, and a program
/// it rates broken is not run.
#[tokio::test]
async fn a_downloaded_manifest_warns_of_a_broken_version() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let clock = Arc::new(ManualClock::at(NOW));
    let place = {
        let clock = Arc::clone(&clock);
        move || Place {
            cache: None,
            clock: Arc::clone(&clock) as _,
            // Off, so that the check itself downloads nothing.
            checks: Box::new(|| false),
        }
    };
    let allowed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let place = {
        let allowed = Arc::clone(&allowed);
        move || Place {
            checks: {
                let allowed = Arc::clone(&allowed);
                Box::new(move || allowed.load(std::sync::atomic::Ordering::Relaxed))
            },
            ..place()
        }
    };
    let mut host = machine.host(Timeouts::default());
    host.models = Arc::new(ClaudeModels::new(Arc::new(AllBroken), place));
    let settings = Arc::clone(&machine.settings);
    let providers = Providers::new(
        host,
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(talia_kernel::DriverList::default),
        move || Arc::clone(&clock) as Arc<dyn talia_prims::Clock>,
        Want::absent(),
    );

    let list = providers.refresh(None).await;
    let version = claude(&list)["version"].as_str().unwrap().to_owned();
    assert_ne!(claude(&list)["compatibilityAdvisory"]["status"], "broken");
    assert_eq!(providers.refusal("claudeAgent").await, None);

    allowed.store(true, std::sync::atomic::Ordering::Relaxed);
    providers.reload_models().await;
    let list = providers.current();
    assert_eq!(claude(&list)["compatibilityAdvisory"]["status"], "broken");
    let why = providers.refusal("claudeAgent").await.expect("refused");
    assert_eq!(
        why,
        format!(
            "Claude {version} does not work with this T3 Code release. Update Claude to >=9, then retry."
        )
    );
    assert_eq!(
        machine.version_runs("claudeAgent"),
        2,
        "the program is asked again before it is refused"
    );
    assert_eq!(providers.refusal("no_such").await, None);
}

/// A driver whose status leaves the flag out.
struct Silent;

#[async_trait]
impl ProviderStatus for Silent {
    fn pending(&self, _now: i64) -> Value {
        json!({"enabled": true, "installed": false, "version": null, "status": "warning",
            "auth": {"status": "unknown"}, "models": [], "slashCommands": [], "skills": []})
    }
    async fn check(&self, now: i64) -> Value {
        self.pending(now)
    }
}

struct SilentDriver;

impl DriverFactory for SilentDriver {
    fn driver(&self) -> &'static str {
        "kiro"
    }
    fn adapter(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Err(cause(std::io::Error::other("no threads here")))
    }
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Silent)))
    }
}

/// The app takes an entry without the flag for one whose agent looks into the
/// checkout itself, so a driver need not say that it does not.
#[tokio::test]
async fn every_entry_says_whether_its_agent_looks_into_the_checkout() {
    let machine = Machine::new();
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        instances.insert("kiro".to_owned(), json!({"driver": "kiro"}));
    });
    let settings = Arc::clone(&machine.settings);
    let drivers = DriverList(vec![Arc::new(SilentDriver)]);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        Want::absent(),
    );
    let flag = |list: &[Value], instance: &str| {
        let entry = list.iter().find(|one| one["instanceId"] == instance);
        entry.expect("listed")["investigatesCheckout"].clone()
    };
    for list in [providers.current(), providers.refresh(None).await] {
        assert_eq!(flag(&list, "kiro"), false);
        assert_eq!(flag(&list, "claudeAgent"), true);
    }
}

/// A script links a skill into a folder: the answer is held until the folder is
/// read again, and then the instance says so (`rescanWorkspace`).
#[tokio::test]
async fn a_folder_something_wrote_into_is_read_again() {
    let machine = Machine::new();
    machine.configure(|instances| instances.retain(|_, entry| entry["driver"] != "claudeAgent"));
    let clock = Arc::new(ManualClock::at(NOW));
    let providers = machine.providers(&clock, Timeouts::default());
    providers.refresh(None).await;
    let [tree, other] = ["tree", "other"].map(|name| machine.root.join(name));
    let link = |folder: &Path, name: &str| {
        let skill = folder.join(".claude/skills").join(name);
        std::fs::create_dir_all(&skill).unwrap();
        let text = format!("---\ndescription: {name}\n---\n");
        std::fs::write(skill.join("SKILL.md"), text).unwrap();
    };
    let rescan = async |folder: &Path| {
        providers.rescan_workspace(&folder.to_string_lossy()).await;
    };
    let ask = async || {
        let payload = json!({"instanceId": "claudeAgent", "cwd": tree});
        refresh(&providers, payload).await.unwrap()
    };
    let skills = |list: &[Value]| {
        let skills = claude(list)["workspaceSnapshots"][0]["skills"].clone();
        let mut names: Vec<String> = skills
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| skill["name"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };

    link(&tree, "own");
    assert_eq!(skills(&ask().await), ["own"]);
    link(&tree, "linked");
    assert_eq!(skills(&ask().await), ["own"]);
    rescan(&tree).await;
    let list = ask().await;
    assert_eq!(skills(&list), ["linked", "own"]);
    let rescanned = claude(&list)["workspaceRescannedAt"].clone();
    assert!(rescanned.is_string(), "{rescanned}");
    // One instance can say it for itself, as when a session of it has started
    // (`workspaceRescans`). The machine is not asked again for that.
    link(&tree, "hooked");
    let checked = claude(&list)["checkedAt"].clone();
    let path = tree.to_string_lossy();
    providers.rescan_instance_workspace("codex", &path).await;
    assert_eq!(skills(&providers.current()), ["linked", "own"]);
    providers
        .rescan_instance_workspace("claudeAgent", &path)
        .await;
    assert_eq!(skills(&providers.current()), ["hooked", "linked", "own"]);
    assert_eq!(claude(&providers.current())["checkedAt"], checked);
    // It stays through a check of the machine.
    providers.refresh(None).await;
    assert_eq!(
        claude(&providers.current())["workspaceRescannedAt"],
        rescanned
    );

    // Nothing is read where nobody has read, and nothing said where nothing
    // changed.
    clock.advance(FIVE_MINUTES).await;
    link(&other, "unseen");
    rescan(&other).await;
    rescan(&tree).await;
    let list = providers.current();
    let folders = claude(&list)["workspaceSnapshots"].as_array().unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(claude(&list)["workspaceRescannedAt"], rescanned);
}

/// A driver that learns its models in a session of its own.
#[derive(Default)]
struct Learner {
    learnt: Mutex<Vec<Value>>,
    fails: AtomicBool,
}

#[async_trait]
impl ProviderStatus for Learner {
    fn pending(&self, _now: i64) -> Value {
        json!({"enabled": true, "installed": true, "version": null, "status": "ready",
            "auth": {"status": "authenticated"}, "models": *self.learnt.lock().unwrap(),
            "slashCommands": [], "skills": []})
    }
    async fn check(&self, now: i64) -> Value {
        self.pending(now)
    }
    async fn refresh_models(&self) -> Option<Result<(), String>> {
        if self.fails.load(Ordering::Relaxed) {
            return Some(Err("Sign in first.".to_owned()));
        }
        let model = json!({"slug": "new", "name": "New", "isCustom": false});
        self.learnt.lock().unwrap().push(model);
        Some(Ok(()))
    }
}

struct LearnerDriver(Arc<Learner>);

impl DriverFactory for LearnerDriver {
    fn driver(&self) -> &'static str {
        "antigravity"
    }
    fn adapter(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Err(cause(std::io::Error::other("no threads here")))
    }
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::clone(&self.0) as Arc<dyn ProviderStatus>))
    }
}

/// `ws.ts` and `refreshModels`: a refresh that asks for the models anew has
/// the agent asked for them, and says when it could not.
#[tokio::test]
async fn models_asked_for_anew_are_learnt_before_the_answer() {
    learns_models(json!({"driver": "antigravity"})).await;
}

/// Also when the agent was made with a secret that its instance names.
#[tokio::test]
async fn models_are_learnt_by_an_instance_that_names_a_secret() {
    learns_models(json!({"driver": "antigravity", "environment": [
        {"name": "KEY", "value": "", "sensitive": true,
         "secret": {"provider": "vault", "reference": "key"}},
    ]}))
    .await;
}

async fn learns_models(entry: Value) {
    let machine = Machine::new();
    machine.configure(|instances| {
        instances.retain(|_, entry| entry["driver"] != "claudeAgent");
        instances.insert("antigravity".to_owned(), entry);
    });
    let learner = Arc::new(Learner::default());
    let drivers = DriverList(vec![Arc::new(LearnerDriver(Arc::clone(&learner)))]);
    let vault: Arc<dyn SecretReader> = Arc::new(Rotating(Mutex::new("made-up")));
    let settings = Arc::clone(&machine.settings);
    let providers = Arc::new(Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        Want::ready(vault),
    ));
    let models = |list: &[Value]| {
        let entry = list.iter().find(|one| one["instanceId"] == "antigravity");
        entry.expect("listed")["models"].as_array().unwrap().len()
    };
    providers.refresh(None).await;

    let plain = json!({"instanceId": "antigravity"});
    assert_eq!(models(&refresh(&providers, plain).await.unwrap()), 0);
    let anew = json!({"instanceId": "antigravity", "refreshModels": true});
    let list = refresh(&providers, anew.clone()).await.unwrap();
    assert_eq!(models(&list), 1);

    learner.fails.store(true, Ordering::Relaxed);
    let Err(RpcError::Fail(error)) = refresh(&providers, anew).await else {
        panic!("the refresh should fail");
    };
    let expected = json!({"_tag": "ProviderSetupError", "instanceId": "antigravity",
        "operation": "refresh-models", "detail": "Sign in first."});
    assert_eq!(error, expected);
}

/// A vault that hands out what the test last put there.
struct Rotating(Mutex<&'static str>);

#[async_trait]
impl SecretReader for Rotating {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = *self.0.lock().unwrap();
        references.iter().map(|_| Some(Secret::new(held))).collect()
    }
    async fn invalidate(&self, _: Option<&[SecretReference]>) {}
    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

/// An instance that names secrets shows what it showed until they are read
/// again, and its new check's failure takes no model away.
#[tokio::test]
async fn an_instance_with_a_secret_keeps_its_models_over_a_settings_change() {
    let machine = Machine::new();
    let configure = |config: Value| {
        machine.configure(|instances| {
            instances.retain(|_, entry| entry["driver"] != "claudeAgent");
            let entry = json!({"driver": "claudeAgent", "config": config, "environment": [
                {"name": "KEY", "value": "", "sensitive": true,
                 "secret": {"provider": "vault", "reference": "key"}},
            ]});
            instances.insert("claudeAgent".to_owned(), entry);
        });
    };
    configure(json!({}));
    let vault: Arc<dyn SecretReader> = Arc::new(Rotating(Mutex::new("made-up")));
    let settings = Arc::clone(&machine.settings);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(DriverList::default),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        Want::ready(vault),
    );
    let ready = claude(&providers.refresh(None).await).clone();
    assert_eq!(ready["status"], "ready");

    // A CLI that never gets to say what it has.
    let broken = machine.root.join("cases/init_fails/claude");
    configure(json!({"binaryPath": broken}));
    let reading = claude(&providers.current()).clone();
    assert_eq!(reading["status"], "ready");
    assert_eq!(reading["models"], ready["models"]);

    providers.settings_changed().await;
    let failed = claude(&providers.current()).clone();
    assert_eq!(failed["status"], "warning");
    assert_eq!(failed["models"], ready["models"]);
}

/// What each check was made with; a check waits for a permit of `gate`.
struct Noted {
    seen: Mutex<Vec<String>>,
    gate: Semaphore,
}

struct Noting(Arc<Noted>, String);

#[async_trait]
impl ProviderStatus for Noting {
    fn pending(&self, now: i64) -> Value {
        Silent.pending(now)
    }
    async fn check(&self, now: i64) -> Value {
        self.0.seen.lock().unwrap().push(self.1.clone());
        self.0.gate.acquire().await.unwrap().forget();
        // As an agent that repeats what it was given in an error.
        let mut entry = self.pending(now);
        entry["message"] = format!("Refused with '{}'.", self.1).into();
        entry
    }
}

struct NotingDriver(Arc<Noted>);

impl DriverFactory for NotingDriver {
    fn driver(&self) -> &'static str {
        "kiro"
    }
    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        let value = config["environment"][0]["value"].as_str();
        let built = format!("adapter {}", value.unwrap_or_default());
        self.0.seen.lock().unwrap().push(built);
        SilentDriver.adapter(instance, config)
    }
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        let value = config["environment"][0]["value"].as_str();
        let value = value.unwrap_or_default().to_owned();
        Ok(Some(Arc::new(Noting(Arc::clone(&self.0), value))))
    }
}

#[tokio::test]
async fn reloading_secrets_does_not_share_the_check_that_runs() {
    let machine = Machine::new();
    machine.configure(|instances| {
        // Kiro is off unless it says otherwise, and one that is off reads nothing.
        let entry = json!({"driver": "kiro", "enabled": true, "environment": [
            {"name": "KEY", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
        ]});
        instances.insert("named".to_owned(), entry);
    });
    let noted = Arc::new(Noted {
        seen: Mutex::default(),
        gate: Semaphore::new(0),
    });
    let vault = Arc::new(Rotating(Mutex::new("one")));
    let settings = Arc::clone(&machine.settings);
    let drivers = DriverList(vec![Arc::new(NotingDriver(Arc::clone(&noted)))]);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>),
    );

    let mut first = std::pin::pin!(providers.refresh(Some("named")));
    assert!(first.as_mut().now_or_never().is_none());
    *vault.0.lock().unwrap() = "two";
    let payload = json!({"instanceId": "named", "reloadSecrets": true});
    let mut reload = std::pin::pin!(refresh(&providers, payload));
    assert!(reload.as_mut().now_or_never().is_none());
    noted.gate.add_permits(2);
    let (_, answer) = tokio::join!(first, reload);
    answer.unwrap();

    assert_eq!(*noted.seen.lock().unwrap(), ["one", "two"]);
}

/// The list that is kept between runs holds no secret, also when what an agent
/// says repeats it: an instance that names one is not kept.
#[tokio::test]
async fn no_secret_gets_into_the_kept_list() {
    const SECRET: &str = "made-up-secret-quince";
    let machine = Machine::new();
    machine.configure(|instances| {
        let entry = json!({"driver": "kiro", "enabled": true, "environment": [
            {"name": "KEY", "value": "", "sensitive": true,
             "secret": {"provider": "vault", "reference": "key"}},
        ]});
        instances.insert("named".to_owned(), entry);
        // One without a secret, to see that the list is kept at all.
        let entry = json!({"driver": "kiro", "enabled": true});
        instances.insert("plain".to_owned(), entry);
    });
    let noted = Arc::new(Noted {
        seen: Mutex::default(),
        gate: Semaphore::new(Semaphore::MAX_PERMITS),
    });
    let vault = Arc::new(Rotating(Mutex::new(SECRET)));
    let settings = Arc::clone(&machine.settings);
    let drivers = DriverList(vec![Arc::new(NotingDriver(Arc::clone(&noted)))]);
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::new(move || Arc::clone(&settings.lock().unwrap())),
        Arc::new(move || drivers.clone()),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>),
    );
    let folder = tempfile::tempdir().unwrap();
    providers.keep_in(folder.path().to_owned());
    providers.refresh(Some("named")).await;
    providers.refresh(Some("plain")).await;

    // The check of the named one was made with the secret.
    assert!(noted.seen.lock().unwrap().iter().any(|with| with == SECRET));
    let files: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    assert!(
        files.contains(&folder.path().join("plain.json")),
        "{files:?}"
    );
    assert!(
        !files.contains(&folder.path().join("named.json")),
        "{files:?}"
    );
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(SECRET), "{}", file.display());
    }
}

/// A vault of which the test changes and locks one secret at a time.
struct Shelf(Mutex<HashMap<&'static str, &'static str>>);

#[async_trait]
impl SecretReader for Shelf {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = self.0.lock().unwrap();
        let value = |one: &SecretReference| {
            let name: &str = one.reference.as_ref();
            held.get(name).copied()
        };
        references
            .iter()
            .map(|one| value(one).map(Secret::new))
            .collect()
    }
    async fn invalidate(&self, _: Option<&[SecretReference]>) {}
    fn label(&self, provider: &str) -> String {
        provider.to_owned()
    }
}

#[tokio::test]
async fn a_checked_secret_reaches_an_instance_that_cannot_read_another() {
    let machine = Machine::new();
    let variable = |name: &str| {
        json!({"name": name, "value": "", "sensitive": true,
               "secret": {"provider": "vault", "reference": name}})
    };
    machine.configure(|instances| {
        let environment = [variable("first"), variable("second")];
        let entry = json!({"driver": "kiro", "enabled": true, "environment": environment});
        instances.insert("named".to_owned(), entry);
    });
    let noted = Arc::new(Noted {
        seen: Mutex::default(),
        gate: Semaphore::new(Semaphore::MAX_PERMITS),
    });
    let held = HashMap::from([("first", "one"), ("second", "b")]);
    let vault = Arc::new(Shelf(Mutex::new(held)));
    let reader = Want::ready(Arc::clone(&vault) as Arc<dyn SecretReader>);
    let settings = Arc::clone(&machine.settings);
    let settings: Settings = Arc::new(move || Arc::clone(&settings.lock().unwrap()));
    let drivers = DriverList(vec![Arc::new(NotingDriver(Arc::clone(&noted)))]);
    let drivers: Drivers = Arc::new(move || drivers.clone());
    let carried = Carried::default();
    let providers = Providers::new(
        machine.host(Timeouts::default()),
        Arc::clone(&settings),
        Arc::clone(&drivers),
        || Arc::new(ManualClock::at(NOW)) as Arc<dyn talia_prims::Clock>,
        reader.clone(),
    );
    providers.carries(carried.clone());
    let catalog = Adapters::new(settings, drivers, reader).carrying(carried);
    providers.refresh(Some("named")).await;

    *vault.0.lock().unwrap() = HashMap::from([("first", "two")]);
    let first = serde_json::from_value(variable("first")["secret"].clone()).unwrap();
    providers.secret_checked(&first, &Secret::new("two")).await;
    catalog
        .get(&ProviderInstanceId::new("named").unwrap())
        .await;

    assert_eq!(*noted.seen.lock().unwrap(), ["one", "two", "adapter two"]);
}
