//! The limits and the account of an instance, through the driver: what
//! upstream's probe makes of the same profile and the same `agy`
//! (`tests/oracle/usage.mjs`), and when `agy` is asked.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_acp::error::AcpError;
use talia_acp::flavor::Flavor as _;
use talia_acp::testing::soon;
use talia_antigravity::AntigravityFeature;
use talia_antigravity::catalog::{Catalog, Catalogs};
use talia_antigravity::flavor::Antigravity;
use talia_antigravity::launch::Instance;
use talia_app::{App, Feature, Need, Phase, Registry, ServerOptions, Want, assemble};
use talia_kernel::{DriverList, Env, ProviderSnapshot, ProviderSnapshots, ProviderStatus};
use talia_model::ProviderInstanceId;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const SCRIPT: &str = include_str!("../fixtures/agy-usage.sh");
const SESSIONS: &str = include_str!("../fixtures/agy-session.sh");
const NOW: i64 = 1_800_000_000_000;

/// Hears when an entry of the list is to be restated.
struct Told(mpsc::UnboundedSender<String>);

#[async_trait]
impl ProviderSnapshots for Told {
    fn current(&self) -> Vec<ProviderSnapshot> {
        Vec::new()
    }

    async fn refresh(&self, instance: &ProviderInstanceId) -> Vec<ProviderSnapshot> {
        let _ = self.0.send(format!("check {instance}"));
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
    drivers: Need<DriverList>,
    app: App,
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
        let app = assemble(&[&server, &AntigravityFeature]).unwrap();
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
            drivers,
            app,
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

    /// The folders that hold a copy of the login.
    fn copies(&self) -> usize {
        let folders = std::fs::read_dir(self.profile().join("talia-usage"));
        folders.map_or(0, Iterator::count)
    }

    fn instance(&self) -> Instance {
        Instance::read(
            "antigravity",
            &self.config,
            &std::env::vars_os().collect(),
            Path::new("/"),
            &self.path("userdata"),
        )
        .unwrap()
    }

    fn catalog(&self) -> Arc<Catalog> {
        let catalogs = self.catalogs.get().unwrap();
        catalogs.of("antigravity", &self.instance())
    }

    /// Another release has taken the program's place.
    fn put_version(&self, version: &str) {
        std::fs::write(self.path("fake/version"), version).unwrap();
        let program = self.path("bin/agy");
        let script = std::fs::read(&program).unwrap();
        std::fs::write(&program, [script, b"\n".to_vec()].concat()).unwrap();
    }

    /// From now on `agy` opens sessions, and answers `session/new` with
    /// `answer`.
    fn opens_sessions(&self, answer: &str) {
        std::fs::write(self.path("fake/session"), answer).unwrap();
        std::fs::write(self.path("bin/agy"), SESSIONS).unwrap();
    }

    /// From now on `agy` does not end by itself.
    fn hang(&self) {
        let script = "echo $$ > \"$AGY_FAKE/pid\"\nexec tail -f /dev/null\n";
        std::fs::write(self.path("fake/during"), script).unwrap();
    }

    /// The process id of the `agy` that hangs, once it does.
    async fn hanging(&self) -> String {
        let file = self.path("fake/pid");
        soon("agy to start", async {
            loop {
                if let Some(pid) = read(&file).filter(|pid| pid.ends_with('\n')) {
                    std::fs::remove_file(&file).unwrap();
                    return pid.trim().to_owned();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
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
    // A Mac's temporary folders are behind a link, which `pwd` resolves.
    let resolved = format!("/private{home}");
    let place = |text: &str| {
        let text = text.replace(&resolved, "<home>");
        text.replace(&home, "<home>").replace(&user, "<user>")
    };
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

/// `AntigravityDriver.test.ts`: who asks for the models anew gets a session of
/// its own, and one that finds nobody signed in clears the account.
#[tokio::test]
async fn a_refresh_of_the_models_asks_agy_anew() {
    let world = World::new(&case("the login names the account"), false);
    let slugs = |shown: &Value| -> Vec<String> {
        let models = shown["models"].as_array().unwrap().iter();
        models
            .map(|model| model["slug"].as_str().unwrap().to_owned())
            .collect()
    };
    world.opens_sessions(concat!(
        r#""result":{"sessionId":"s","configOptions":[{"id":"model","category":"model","#,
        r#""type":"select","name":"Model","currentValue":"gemini-9","#,
        r#""options":[{"value":"gemini-9","name":"Gemini 9"}]}]}"#,
    ));
    // Somebody is signed in: a check asks no session.
    let before = world.check().await;
    assert!(!slugs(&before).contains(&"gemini-9".to_owned()), "{before}");

    let asked = soon("the refresh", world.status.refresh_models()).await;
    assert_eq!(asked, Some(Ok(())));
    let after = world.check().await;
    assert!(slugs(&after).contains(&"gemini-9".to_owned()), "{after}");
    assert_eq!(after["status"], "ready");

    // An `agy` that is too old to be served is asked for no session.
    let new = std::fs::read_to_string(world.path("fake/version")).unwrap();
    world.put_version("1.5.0\n");
    let asked = soon("the refresh", world.status.refresh_models()).await;
    let why = asked.expect("asked").expect_err("too old");
    assert!(
        why.starts_with("Antigravity 1.5.0 only serves allowlisted editors"),
        "{why}"
    );
    world.put_version(&new);

    // The login was withdrawn meanwhile.
    world.opens_sessions(r#""error":{"code":-32000,"message":"Authentication required"}"#);
    let asked = soon("the refresh", world.status.refresh_models()).await;
    let why = "Sign in to Antigravity in provider settings before refreshing models.";
    assert_eq!(asked, Some(Err(why.to_owned())));
    let signed_out = world.check().await;
    assert_eq!(signed_out["auth"]["status"], "unauthenticated");
    assert_eq!(signed_out["models"], json!([]));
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
    let catalog = world.catalog();
    catalog.signed_out();
    let shown = world.check().await;
    assert_eq!(shown.get("usageLimits"), None);
    assert_eq!(shown["auth"]["email"], Value::Null);
}

/// Running, not merely waiting to be reaped.
fn runs(pid: &str) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", pid.trim()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

fn signed_in() -> World {
    World::new(&case("the login names the account"), true)
}

#[tokio::test]
async fn a_server_that_stops_ends_the_reading_and_leaves_no_copy() {
    let world = signed_in();
    world.hang();
    world.check().await;
    let pid = world.hanging().await;
    assert_eq!(world.copies(), 1);
    for (feature, hook) in &world.app.stop {
        if *feature == "antigravity" {
            soon("the reading to be given up", hook()).await.unwrap();
        }
    }
    assert_eq!(world.copies(), 0);
    assert!(!runs(&pid));
}

#[tokio::test]
async fn a_start_removes_what_a_killed_server_left() {
    let world = signed_in();
    let left = world
        .profile()
        .join("talia-usage/talia-agy-usage-x/.gemini");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("antigravity-oauth-token"), "a login").unwrap();
    for (phase, feature, hook) in &world.app.start {
        if *feature == "antigravity" {
            assert_eq!(*phase, Phase::Recover);
            hook(CancellationToken::new()).await.unwrap();
        }
    }
    assert!(!world.profile().join("talia-usage").exists());
}

#[tokio::test]
async fn a_reading_that_takes_too_long_ends_agy_and_then_removes_the_copy() {
    let mut world = signed_in();
    world.hang();
    world.check().await;
    let pid = world.hanging().await;
    world.clock.advance(Duration::from_secs(30)).await;
    world.reading().await;
    assert_eq!(world.copies(), 0);
    assert!(!runs(&pid));
    let failed = limits(&world.check().await);
    assert_eq!(failed["unavailable"]["reason"], "probeFailed");
}

#[tokio::test]
async fn withdrawn_access_and_a_sign_out_end_a_reading_that_somebody_asked_for() {
    // The settings change: the server makes the instance's status anew.
    let world = signed_in();
    world.hang();
    let status = Arc::clone(&world.status);
    let asked = tokio::spawn(async move { status.limits(NOW).await });
    let pid = world.hanging().await;
    let mut config = world.config.clone();
    config.as_object_mut().unwrap().remove("usageAccess");
    let id = "antigravity".to_owned().try_into().unwrap();
    let _without = world.drivers.get().0[0].status(&id, &config).unwrap();
    soon("the answer", asked).await.unwrap();
    assert_eq!(world.copies(), 0);
    assert!(!runs(&pid));

    // A sign-out, another sign-in: whoever looks at the account ends it.
    for change in [Catalog::signed_out, Catalog::new_login] {
        let world = signed_in();
        world.hang();
        let status = Arc::clone(&world.status);
        let asked = tokio::spawn(async move { status.limits(NOW).await });
        let pid = world.hanging().await;
        change(&world.catalog());
        let mut shown = json!({"installed": true, "auth": {}});
        world.status.restate(&mut shown);
        assert_eq!(shown.get("usageLimits"), None);
        soon("the answer", asked).await.unwrap();
        assert_eq!(world.copies(), 0);
        assert!(!runs(&pid));
    }
}

#[tokio::test]
async fn another_sign_in_drops_the_old_accounts_limits() {
    let mut world = World::new(&case("a business account"), true);
    world.check().await;
    world.reading().await;
    assert!(world.check().await.get("usageLimits").is_some());
    world.catalog().new_login();
    let shown = world.check().await;
    assert_eq!(shown.get("usageLimits"), None);
    world.reading().await;
    assert_eq!(world.runs(), 2);
}

#[tokio::test]
async fn a_client_that_asks_of_itself_waits_for_nothing() {
    let mut world = signed_in();
    world.hang();
    assert_eq!(world.status.recent_limits(NOW).await, None);
    let pid = world.hanging().await;
    assert_eq!(world.status.recent_limits(NOW).await, None);
    assert_eq!(world.runs(), 1);
    world.clock.advance(Duration::from_secs(30)).await;
    world.reading().await;
    assert!(!runs(&pid));

    // What a person asked for counts as a reading: no check follows it at once.
    std::fs::remove_file(world.path("fake/during")).unwrap();
    world.clock.set_millis(NOW + 4 * 60_000).await;
    world.status.limits(NOW).await.unwrap();
    world.reading().await;
    world.clock.set_millis(NOW + 8 * 60_000).await;
    assert_eq!(world.status.recent_limits(NOW).await, None);
    world.check().await;
    assert_eq!(world.runs(), 2);
}

#[tokio::test]
async fn an_agy_that_is_gone_has_no_limits_and_upstreams_old_copy_goes() {
    let mut world = signed_in();
    let old = world.profile().join("usage-home/.gemini/antigravity-cli");
    std::fs::create_dir_all(&old).unwrap();
    let old = old.join("antigravity-oauth-token");
    std::fs::write(&old, "a login").unwrap();
    world.check().await;
    world.reading().await;
    assert!(!old.exists());
    let mut shown = json!({"installed": false, "auth": {}});
    world.status.restate(&mut shown);
    assert_eq!(shown, json!({"installed": false, "auth": {}}));

    std::fs::write(&old, "a login").unwrap();
    world.catalog().signed_out();
    world
        .status
        .restate(&mut json!({"installed": true, "auth": {}}));
    assert!(!old.exists());
}

#[tokio::test]
async fn a_session_that_finds_the_login_no_good_has_the_instance_checked() {
    let mut world = signed_in();
    let flavor = Antigravity {
        instance: Arc::new(world.instance()),
        catalog: world.catalog(),
        attachments_dir: world.path("attachments"),
        random: Arc::new(SystemRandom),
        theirs: Default::default(),
    };
    // `AUTH_REQUIRED` of the protocol.
    let refused = AcpError::Request {
        code: -32000,
        message: "Authentication required".to_owned(),
        data: None,
    };
    assert!(flavor.failure(&refused).is_some());
    let told = soon("the check to be asked for", world.told.recv()).await;
    assert_eq!(told.unwrap(), "check antigravity");
}

#[tokio::test]
async fn an_instance_says_whether_it_writes_texts() {
    let world = signed_in();
    assert_eq!(world.check().await["supportsTextGeneration"], true);
    // A hook of the profile would run beside the question.
    let config = world.profile().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("hooks.json"), r#"{"hooks":{"a":[]}}"#).unwrap();
    assert_eq!(world.check().await["supportsTextGeneration"], false);
    std::fs::remove_file(config.join("hooks.json")).unwrap();
    world.catalog().signed_out();
    assert_eq!(world.check().await["supportsTextGeneration"], false);
}
