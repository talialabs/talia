//! The limits and the account of an instance, through the driver: what
//! upstream's probe makes of the same profile and the same `agy`
//! (`tests/oracle/usage.mjs`), and when `agy` is asked.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_acp::testing::soon;
use talia_antigravity::AntigravityFeature;
use talia_antigravity::catalog::Catalogs;
use talia_antigravity::launch::Instance;
use talia_app::{Feature, Need, Registry, ServerOptions, Want, assemble};
use talia_kernel::{DriverList, Env, ProviderSnapshot, ProviderSnapshots, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use tokio::sync::mpsc;

const SCRIPT: &str = include_str!("../fixtures/agy-usage.sh");
const NOW: i64 = 1_800_000_000_000;

/// Hears when an entry of the list is to be restated.
struct Told(mpsc::UnboundedSender<String>);

#[async_trait]
impl ProviderSnapshots for Told {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    async fn refresh(&self, _instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    fn restate(&self, instance: &ProviderInstanceId) {
        let _ = self.0.send(instance.to_string());
    }
}

struct Server {
    options: ServerOptions,
    clock: ManualClock,
    told: Arc<Told>,
    needs: Mutex<Option<(Need<DriverList>, Want<Catalogs>)>>,
}

impl Feature for Server {
    fn name(&self) -> &'static str {
        "test"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(self.clock.clone());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        app.provides(Arc::new(Env { clock, uuids }));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn ProviderSnapshots>(self.told.clone());
        app.slot::<DriverList>();
        let needs = (app.needs::<DriverList>(), app.wants::<Catalogs>());
        *self.needs.lock().unwrap() = Some(needs);
    }
}

/// A home with a profile, the folder that `agy` answers from, and the driver's
/// entry for it.
pub(crate) struct World {
    folder: tempfile::TempDir,
    clock: ManualClock,
    config: Value,
    told: mpsc::UnboundedReceiver<String>,
    status: Arc<dyn ProviderStatus>,
    catalogs: Want<Catalogs>,
}

impl World {
    pub(crate) fn new(case: &Value, usage_access: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let state = root.join("userdata");
        let key: String = Sha256::digest(b"antigravity")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let profile = state.join("providers/antigravity").join(key);
        for part in ["user", "fake", "bin"] {
            std::fs::create_dir_all(root.join(part)).unwrap();
        }
        std::fs::create_dir_all(profile.join("antigravity-acp")).unwrap();
        for (name, text) in case["files"].as_object().unwrap() {
            let file = profile.join("antigravity-acp").join(name);
            std::fs::write(file, text.as_str().unwrap()).unwrap();
        }
        let method = case["method"].as_str().unwrap();
        // Somebody is signed in, so no check opens a session to find out.
        let known = json!({"signed_in": true, "auth_method": method});
        std::fs::write(profile.join("talia-catalog.json"), known.to_string()).unwrap();
        let fake = root.join("fake");
        for (name, value) in case["agy"].as_object().unwrap() {
            match value {
                Value::Null => {}
                Value::String(text) => std::fs::write(fake.join(name), text).unwrap(),
                other => std::fs::write(fake.join(name), other.to_string()).unwrap(),
            }
        }
        let program = root.join("bin/agy");
        std::fs::write(&program, SCRIPT).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut environment = vec![
            ("HOME", root.join("user").display().to_string()),
            ("AGY_FAKE", fake.display().to_string()),
            ("AGY_PROFILE", profile.display().to_string()),
        ];
        let empty = [
            "SSH_CONNECTION",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "MISE_CONFIG_DIR",
            "MISE_DATA_DIR",
            "AGY_UNIFIED_LOGIN",
        ];
        environment.extend(empty.map(|name| (name, String::new())));
        for (name, value) in case["env"].as_object().unwrap() {
            environment.retain(|(known, _)| known != name);
            let value = value.as_str().unwrap();
            let value = value.replace("{root}", &root.display().to_string());
            environment.push((name, value));
        }
        let environment: Vec<Value> = environment
            .iter()
            .map(|(name, value)| json!({"name": name, "value": value}))
            .collect();
        let mut config = json!({
            "enabled": true,
            "environment": environment,
            "config": {
                "binaryPath": program.display().to_string(),
                "authMethod": method,
                "apiKey": "key",
                "gcpProject": "project",
                "gcpLocation": "global",
            },
        });
        if usage_access {
            config["usageAccess"] = json!("allowed");
        }

        let (tell, told) = mpsc::unbounded_channel();
        let clock = ManualClock::at(NOW);
        let server = Server {
            options: ServerOptions {
                host: None,
                port: 0,
                base_dir: root.to_owned(),
                state_dir: state,
                cwd: root.to_owned(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            clock: clock.clone(),
            told: Arc::new(Told(tell)),
            needs: Mutex::default(),
        };
        assemble(&[&server, &AntigravityFeature]).unwrap();
        let (drivers, catalogs) = server.needs.lock().unwrap().take().unwrap();
        let id = "antigravity".to_owned().try_into().unwrap();
        let status = drivers.get().0[0].status(&id, &config).unwrap().unwrap();
        Self {
            folder,
            clock,
            config,
            told,
            status,
            catalogs,
        }
    }

    pub(crate) fn path(&self, part: &str) -> PathBuf {
        self.folder.path().join(part)
    }

    pub(crate) fn status(&self) -> &dyn ProviderStatus {
        &*self.status
    }

    /// The instance's profile, `GEMINI_HOME`.
    pub(crate) fn profile(&self) -> PathBuf {
        let folders = self.path("userdata/providers/antigravity");
        let mut folders = std::fs::read_dir(folders).unwrap();
        folders.next().unwrap().unwrap().path()
    }

    fn login(&self, name: &str, text: &str) {
        let file = self.profile().join("antigravity-acp").join(name);
        std::fs::write(file, text).unwrap();
    }

    fn runs(&self) -> usize {
        let runs = std::fs::read_to_string(self.path("fake/runs")).unwrap_or_default();
        runs.lines().count()
    }

    pub(crate) async fn check(&self) -> Value {
        self.status.check(NOW).await
    }

    /// Waits for the reading to be told, and for all that it started to end.
    async fn reading(&mut self) {
        let told = soon("the reading to end", self.told.recv()).await;
        assert_eq!(told.unwrap(), "antigravity");
        let tasks = || {
            tokio::runtime::Handle::current()
                .metrics()
                .num_alive_tasks()
        };
        soon("its tasks to end", async {
            while tasks() > 0 {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }
}

/// As JavaScript writes it, so that `70` and `70.0` are one number.
fn written(value: &Value) -> Value {
    serde_json::from_str(&talia_json::stringify(value)).unwrap()
}

/// The limits an entry shows, without the time of the reading.
fn limits(shown: &Value) -> Value {
    let mut limits = shown["usageLimits"].clone();
    if let Some(limits) = limits.as_object_mut() {
        limits.remove("checkedAt");
    }
    written(&limits)
}

fn read(file: &Path) -> Option<String> {
    std::fs::read_to_string(file).ok()
}

/// What `agy` was given, as `usage.mjs` writes it down.
fn seen(world: &World, watched: &Value) -> Value {
    let fake = world.path("fake");
    let Some(args) = read(&fake.join("seen-args")) else {
        return Value::Null;
    };
    let env = read(&fake.join("seen-env")).unwrap();
    let env: std::collections::HashMap<&str, &str> = env
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    let home = env["HOME"].to_owned();
    let user = world.path("user").display().to_string();
    let place = |text: &str| text.replace(&home, "<home>").replace(&user, "<user>");
    let args: Vec<String> = args.trim().lines().map(&place).collect();
    let env: serde_json::Map<String, Value> = watched
        .as_object()
        .unwrap()
        .keys()
        .chain([&"BROWSER".to_owned(), &"GEMINI_HOME".to_owned()])
        .filter_map(|name| Some((name.clone(), json!(place(env.get(name.as_str())?)))))
        .collect();
    let files = read(&fake.join("seen-files")).unwrap();
    let files: Vec<&str> = files
        .trim()
        .lines()
        .map(|line| match line.split_once(' ') {
            Some((_, name)) if name.ends_with("-session") => name,
            _ => line,
        })
        .collect();
    json!({
        "args": args,
        "cwd": place(read(&fake.join("seen-cwd")).unwrap().trim()),
        "env": env,
        "files": files,
        "login": read(&fake.join("seen-login")).unwrap(),
    })
}

#[tokio::test]
async fn an_instance_shows_what_upstreams_probe_finds() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/usage.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let expected = &case["expected"];
        let mut world = World::new(case, true);
        let first = world.check().await;
        assert_eq!(first.get("usageLimits"), None, "{name}: no check waits");
        world.reading().await;
        if expected["seen"].is_null() {
            assert_eq!(world.runs(), 0, "{name}: agy is not asked");
        } else {
            let given = seen(&world, &expected["seen"]["env"]);
            assert_eq!(given, expected["seen"], "{name}");
        }
        let mut restated = first;
        world.status.restate(&mut restated);
        let shown = world.check().await;
        assert_eq!(limits(&shown), written(&expected["limits"]), "{name}");
        assert_eq!(limits(&restated), limits(&shown), "{name}");
        assert_eq!(shown["auth"]["email"], expected["email"], "{name}");
        assert_eq!(restated["auth"]["email"], expected["email"], "{name}");
        // The copy of the login is gone with its folder.
        if let Some(home) = read(&world.path("fake/seen-cwd")) {
            assert!(!Path::new(home.trim()).exists(), "{name}");
        }
    }
}

fn case(name: &str) -> Value {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/usage.json")).unwrap();
    let cases = cases.as_array().unwrap();
    cases.iter().find(|it| it["name"] == name).unwrap().clone()
}

#[tokio::test]
async fn without_access_nothing_of_the_login_is_read_or_shown() {
    let world = World::new(&case("the login names the account"), false);
    let denied = json!({"windows": [], "needsUsageAccess": true});
    let shown = world.check().await;
    assert_eq!(limits(&shown), denied);
    assert_eq!(shown["auth"]["email"], Value::Null);
    assert_eq!(world.check().await["usageLimits"], shown["usageLimits"]);
    let refreshed = world.status.limits(NOW).await.unwrap();
    assert_eq!(refreshed, shown["usageLimits"]);
    assert_eq!(world.runs(), 0);
}

#[tokio::test]
async fn agy_is_asked_again_after_five_minutes_a_new_account_or_a_person() {
    let mut world = World::new(&case("the login names the account"), true);
    world.check().await;
    world.reading().await;
    world.clock.set_millis(NOW + 5 * 60_000 - 1).await;
    world.check().await;
    let tasks = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    assert_eq!((tasks, world.runs()), (0, 1), "not due yet");
    world.clock.set_millis(NOW + 5 * 60_000).await;
    world.check().await;
    world.reading().await;
    assert_eq!(world.runs(), 2);

    // Somebody who asks does not wait for the time.
    let refreshed = world.status.limits(NOW).await.unwrap();
    assert_eq!(world.runs(), 3);
    let auth = json!({"email": "file@example.com", "label": "Google account"});
    assert_eq!(refreshed["auth"], auth);
    assert_eq!(refreshed["windows"].as_array().unwrap().len(), 4);
    world.reading().await;

    // Another account: the windows of the old one go at once.
    let other = json!({"id_token_email": "other@example.com"});
    world.login("antigravity-oauth-token", &other.to_string());
    let shown = world.check().await;
    assert_eq!(shown["auth"]["email"], "other@example.com");
    assert_eq!(shown.get("usageLimits"), None);
    world.reading().await;
    assert_eq!(world.runs(), 4);

    // After a sign-out neither is shown, though the check reads again.
    let instance = Instance::read(
        "antigravity",
        &world.config,
        &std::env::vars_os().collect(),
        Path::new("/"),
        &world.path("userdata"),
    )
    .unwrap();
    let catalog = world.catalogs.get().unwrap().of("antigravity", &instance);
    catalog.signed_out();
    let shown = world.check().await;
    assert_eq!(shown.get("usageLimits"), None);
    assert_eq!(shown["auth"]["email"], Value::Null);
}
