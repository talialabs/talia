//! Codex's sign-in with a scripted `codex app-server`, as in upstream's
//! `CodexCliAuth.test.ts`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex::settings::{Instance, parse_instance};
use talia_kernel::testing::id;
use talia_prims::{ManualClock, SystemRandom, UuidSource, Uuids};
use talia_sign_ins::codex::CodexSignIn;
use talia_sign_ins::flow::{Callback, CallbackMode, Controls, Flow, Given, Owner, Refused};
use tokio::sync::mpsc;

const BROWSER: &str = "https://auth.openai.com/oauth/authorize?state=s";
const DEVICE: &str = "https://auth.openai.com/codex/device";
const KEY: &str = "sk-test-secret-value";

/// Answers what it is asked, one line each. A file named like a method says
/// what it does then: `<result or error>`, a line of its own after it, or
/// nothing at all. Writes down what it was asked and how it was called.
const CODEX: &str = r#"#!/bin/sh
dir="$HOME"
echo $$ > "$dir/pid"
{ echo "$@"; env; } >> "$dir/called"
login="$CODEX_HOME/auth.json"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$dir/requests"
  id=${line#*\"id\":}; id=${id%%,*}
  method=${line#*\"method\":\"}; method=${method%%\"*}
  case "$method" in
  initialized) continue ;;
  account/login/start)
    kind=${line#*\"type\":\"}; kind=${kind%%\"*}
    method="account/login/$kind" ;;
  esac
  name=$(echo "$method" | tr / -)
  if [ -e "$dir/$name" ]; then
    while IFS= read -r say; do
      case "$say" in
      exit) exit 1 ;;
      save) (umask 077; echo "the new login" > "$login") ;;
      remove) rm -f "$login" ;;
      '{"method"'*) printf '%s\n' "$say" ;;
      *) printf '{"id":%s,%s}\n' "$id" "$say" ;;
      esac
    done < "$dir/$name"
  else
    printf '{"id":%s,"result":{}}\n' "$id"
  fi
done
"#;

/// A Codex is marked with one, and all that carry the mark are killed with it,
/// so tests that run at once may not count from one.
pub fn random_ids() -> Arc<dyn UuidSource> {
    let clock = Arc::new(ManualClock::default());
    Arc::new(Uuids::new(Arc::new(SystemRandom), clock))
}

struct World {
    home: tempfile::TempDir,
    clock: ManualClock,
    flow: Flow,
    states: mpsc::UnboundedReceiver<Value>,
    /// Everything a client has been told.
    told: Mutex<String>,
    changes: Arc<AtomicUsize>,
}

impl World {
    /// An account with a home of its own beside the shared one.
    async fn new() -> Self {
        Self::of(&json!({"shadowHomePath": "~/.codex-work"})).await
    }

    async fn of(account: &Value) -> Self {
        let home = tempfile::tempdir().unwrap();
        let binary = home.path().join("codex");
        std::fs::write(&binary, CODEX).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = json!({"driver": "codex", "config": account});
        config["config"]["binaryPath"] = json!(binary);
        let (settings, variables) = parse_instance(&config).unwrap();
        let host = [
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), home.path().into()),
        ];
        let instance = Instance::new(settings, &variables, &host.into(), home.path());
        let clock = ManualClock::default();
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changes);
        let env = talia_kernel::Env {
            clock: Arc::new(clock.clone()),
            uuids: random_ids(),
        };
        let sign_in = CodexSignIn {
            instance,
            env: env.clone(),
            on_changed: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                Box::pin(std::future::ready(()))
            }),
        };
        let flow = Flow::new(id("codex"), Owner::Provider, Arc::new(sign_in), env);
        let states = flow.subscribe("me").await;
        let world = Self {
            home,
            clock,
            flow,
            states,
            told: Mutex::default(),
            changes,
        };
        std::fs::create_dir(world.path(".codex")).unwrap();
        world.write(".codex/auth.json", "the first login");
        world.write(
            "account-read",
            r#""result":{"account":{"type":"chatgpt","email":"a@b.test","planType":"pro"},"requiresOpenaiAuth":true}"#,
        );
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.path(name), format!("{text}\n")).unwrap();
    }

    fn read(&self, name: &str) -> String {
        let text = std::fs::read_to_string(self.path(name));
        text.unwrap_or_default().trim().to_owned()
    }

    /// Codex starts a login of this kind and then says `more`.
    fn login(&self, kind: &str, more: &[&str]) {
        let started = match kind {
            "chatgpt" => json!({"type": kind, "loginId": "browser-1", "authUrl": BROWSER}),
            _ => json!({
                "type": kind, "loginId": "device-1", "verificationUrl": DEVICE,
                "userCode": " ABCD-1234 ",
            }),
        };
        let started = format!("\"result\":{started}");
        let lines = [&[started.as_str()], more].concat();
        self.write(&format!("account-login-{kind}"), &lines.join("\n"));
    }

    fn hear<T: std::fmt::Debug>(&self, result: Result<Value, T>) -> Result<Value, T> {
        self.told.lock().unwrap().push_str(&format!("{result:?}"));
        result
    }

    async fn start(&self, method: Option<&str>, mode: Option<CallbackMode>) {
        let callback = Callback {
            mode,
            return_url: None,
        };
        let stop = Box::pin(async { Ok(()) });
        let method = method.map(str::to_owned);
        let started = self.flow.start("me", method, callback, stop).await;
        self.hear(started).unwrap();
    }

    /// The next state in one of these phases.
    async fn phase(&mut self, phases: &[&str]) -> Value {
        loop {
            let state = self.states.recv().await.unwrap();
            self.told.lock().unwrap().push_str(&state.to_string());
            if phases.contains(&state["phase"].as_str().unwrap()) {
                return state;
            }
        }
    }

    async fn failed(&mut self) -> String {
        let state = self.phase(&["succeeded", "failed", "cancelled"]).await;
        assert_eq!(state["phase"], "failed", "{state}");
        state["message"].as_str().unwrap().to_owned()
    }

    async fn enter(&self, prompt: &Value, key: &str) -> Result<Value, Refused> {
        let flow = prompt["flowId"].as_str().unwrap();
        let given = Given::Credentials([("apiKey".to_owned(), key.to_owned())].into());
        let answer = self.flow.respond("me", flow, "apiKey", Some(given)).await;
        self.hear(answer)
    }

    /// What Codex was asked after it had been started, with its parameters.
    fn asked(&self) -> Vec<Value> {
        let requests = self.read("requests");
        let requests = requests.lines().map(|line| {
            let mut request: Value = serde_json::from_str(line).unwrap();
            json!([request["method"], request["params"].take()])
        });
        let ours = |request: &Value| {
            let method = request[0].as_str().unwrap();
            !method.starts_with("initialize")
        };
        requests.filter(ours).collect()
    }

    fn changes(&self) -> usize {
        self.changes.load(Ordering::Relaxed)
    }

    fn runs(&self) -> bool {
        // As long as `ps` has it, ended or not.
        std::process::Command::new("ps")
            .args(["-o", "pid=", "-p", self.read("pid").trim()])
            .output()
            .expect("ps")
            .status
            .success()
    }
}

const OTHER: &str = r#"{"method":"account/login/completed","params":{"loginId":"another","success":false,"error":"x"}}"#;

fn completed(login: &str) -> String {
    let params = json!({"loginId": login, "success": true, "error": null});
    json!({"method": "account/login/completed", "params": params}).to_string()
}

#[tokio::test]
async fn the_browser_on_this_machine_returns_to_codex() {
    let mut world = World::new().await;
    world.login("chatgpt", &[OTHER, "save", &completed("browser-1")]);
    world.start(None, Some(CallbackMode::Server)).await;
    let prompt = world.phase(&["waiting"]).await;
    let browser = json!({
        "type": "browser", "id": "browser", "url": BROWSER, "requiresConsent": false,
        "acceptsCallback": false,
    });
    assert_eq!(prompt["interaction"], browser);
    let done = world.phase(&["succeeded", "failed"]).await;
    assert_eq!(done["phase"], "succeeded", "{done}");
    let asked = [
        json!(["account/login/start", {"type": "chatgpt"}]),
        json!(["account/read", {"refreshToken": false}]),
    ];
    assert_eq!(world.asked(), asked);
    assert_eq!(world.changes(), 1);
    assert!(!world.runs());

    // The login is this account's; the others keep theirs.
    let own = world.path(".codex-work/auth.json");
    assert!(!own.is_symlink());
    assert_eq!(world.read(".codex-work/auth.json"), "the new login");
    assert_eq!(world.read(".codex/auth.json"), "the first login");
    assert!(world.path(".codex-work/sessions").is_symlink());
}

#[tokio::test]
async fn another_device_gets_a_code_and_cancelling_gives_the_login_up() {
    for mode in [Some(CallbackMode::Client), None] {
        let mut world = World::new().await;
        world.login("chatgptDeviceCode", &[]);
        world.start(Some("chatgpt"), mode).await;
        let prompt = world.phase(&["waiting"]).await;
        let device = json!({
            "type": "deviceCode", "id": "deviceCode", "url": DEVICE, "userCode": "ABCD-1234",
        });
        assert_eq!(prompt["interaction"], device);
        assert_eq!(prompt["authorizationUrl"], DEVICE);
        assert!(world.runs());
        let flow = prompt["flowId"].as_str().unwrap();
        world.flow.cancel("me", flow).await.unwrap();
        let cancel = json!(["account/login/cancel", {"loginId": "device-1"}]);
        assert_eq!(world.asked().last(), Some(&cancel));
        assert!(!world.runs());
        // Codex may have stored the login just before.
        assert_eq!(world.changes(), 1);
    }
}

/// Codex writes the login first and answers then.
#[tokio::test]
async fn a_login_that_was_stored_before_the_cancel_is_noticed() {
    let mut world = World::new().await;
    world.write("account-login-apiKey", "save\n{\"method\":\"nothing\"}");
    world.start(Some("apiKey"), None).await;
    let prompt = world.phase(&["waiting"]).await;
    world.enter(&prompt, KEY).await.unwrap();
    while world.read(".codex-work/auth.json").is_empty() {
        tokio::task::yield_now().await;
    }
    let flow = prompt["flowId"].as_str().unwrap();
    world.flow.cancel("me", flow).await.unwrap();
    assert_eq!(world.changes(), 1);
}

/// Nothing was asked of Codex, so nothing can have changed.
#[tokio::test]
async fn a_key_that_is_never_entered_changes_nothing() {
    let mut world = World::new().await;
    world.start(Some("apiKey"), None).await;
    let prompt = world.phase(&["waiting"]).await;
    let flow = prompt["flowId"].as_str().unwrap();
    world.flow.cancel("me", flow).await.unwrap();
    assert_eq!(world.changes(), 0);
}

#[tokio::test]
async fn a_codex_that_does_not_give_the_login_up_is_ended() {
    let mut world = World::new().await;
    world.login("chatgpt", &[]);
    world.write("account-login-cancel", r#"{"method":"nothing"}"#);
    world.start(None, Some(CallbackMode::Server)).await;
    let prompt = world.phase(&["waiting"]).await;
    let flow = prompt["flowId"].as_str().unwrap();
    let cancel = world.flow.cancel("me", flow);
    tokio::pin!(cancel);
    loop {
        tokio::select! {
            biased;
            cancelled = &mut cancel => break assert!(cancelled.is_ok()),
            () = world.clock.advance(Duration::from_secs(5)) => tokio::task::yield_now().await,
        }
    }
    assert!(!world.runs());
}

#[tokio::test]
async fn an_api_key_goes_to_codex_and_nowhere_else() {
    for accepted in [true, false] {
        let mut world = World::new().await;
        let refusal = format!(r#""error":{{"code":-32603,"message":"bad key {KEY}"}}"#);
        let answer = if accepted {
            "save\n\"result\":{\"type\":\"apiKey\"}"
        } else {
            &refusal
        };
        world.write("account-login-apiKey", answer);
        world.start(Some("apiKey"), None).await;
        let prompt = world.phase(&["waiting"]).await;
        let fields = json!([{"name": "apiKey", "label": "OpenAI API key", "secret": true}]);
        assert_eq!(
            prompt["interaction"],
            json!({"type": "credentials", "id": "apiKey", "fields": fields})
        );
        assert_eq!(prompt["authorizationUrl"], Value::Null);
        let empty = world.enter(&prompt, "  ").await.unwrap_err();
        assert_eq!(empty.detail, "Enter an OpenAI API key.");
        world.enter(&prompt, &format!(" {KEY} ")).await.unwrap();
        if accepted {
            let done = world.phase(&["succeeded", "failed"]).await;
            assert_eq!(done["phase"], "succeeded", "{done}");
        } else {
            assert_eq!(world.failed().await, "Codex did not accept the API key.");
        }
        assert_eq!(world.changes(), 1);
        let login = json!(["account/login/start", {"type": "apiKey", "apiKey": KEY}]);
        assert_eq!(world.asked()[0], login);
        // Others can see a command line.
        assert!(!world.read("called").contains(KEY));
        assert!(!world.told.lock().unwrap().contains(KEY));
    }
}

#[tokio::test]
async fn a_login_that_fails_says_why_in_fixed_words() {
    let again = "Codex could not finish ChatGPT sign-in. Start again.";
    let no_code = "ChatGPT refused device code sign-in. Turn on device code sign-in for Codex in ChatGPT security settings, or use an API key.";
    let error = |message: &str| format!(r#""error":{{"code":-32603,"message":"{message}"}}"#);
    let started = |rest: &str| format!(r#""result":{{"loginId":"1",{rest}}}"#);
    let device = |url: &str, code: &str| {
        started(&format!(
            r#""type":"chatgptDeviceCode","verificationUrl":"{url}","userCode":"{code}""#
        ))
    };
    let failed = r#"{"method":"account/login/completed","params":{"loginId":"1","success":false,"error":"secret"}}"#;
    let cases = [
        (error("secret"), again),
        (
            error("failed: Device code login is not enabled for this"),
            no_code,
        ),
        (
            error("device code request failed with status 403 secret"),
            no_code,
        ),
        (error("device code request failed with status 500"), again),
        (
            started(r#""type":"chatgptAuthTokens""#),
            "Codex returned an unexpected sign-in response.",
        ),
        (
            device("file:///secret", "A"),
            "Codex returned an invalid sign-in link.",
        ),
        (
            device(DEVICE, " "),
            "Codex returned an invalid device code.",
        ),
        (
            device(DEVICE, &"9".repeat(257)),
            "Codex returned an invalid device code.",
        ),
        (format!("{}\n{failed}", device(DEVICE, "A")), again),
        (
            format!("{}\nexit", device(DEVICE, "A")),
            "Codex stopped before sign-in finished. Start again.",
        ),
    ];
    for (answer, expected) in cases {
        let mut world = World::new().await;
        world.write("account-login-chatgptDeviceCode", &answer);
        world.start(None, None).await;
        assert_eq!(world.failed().await, expected, "{answer}");
        assert!(!world.runs(), "{answer}");
        assert!(!world.told.lock().unwrap().contains("secret"), "{answer}");
        assert_eq!(world.changes(), 1, "{answer}");
    }
}

/// Codex has stored something by then, so the account is looked at again.
#[tokio::test]
async fn a_login_that_codex_does_not_confirm_has_failed() {
    for (read, expected) in [
        (
            r#""result":{"account":null,"requiresOpenaiAuth":true}"#,
            "Codex did not report a signed-in account. Start again.",
        ),
        (
            r#""error":{"code":-32603,"message":"secret"}"#,
            "Codex could not confirm the sign-in. Try again.",
        ),
    ] {
        let mut world = World::new().await;
        world.login("chatgpt", &["save", &completed("browser-1")]);
        world.write("account-read", read);
        world.start(None, Some(CallbackMode::Server)).await;
        assert_eq!(world.failed().await, expected);
        assert_eq!(world.changes(), 1);
    }
}

#[tokio::test]
async fn a_codex_that_does_not_start_is_told_from_one_that_is_missing() {
    let mut world = World::new().await;
    world.write("initialize", "exit");
    world.start(None, None).await;
    assert_eq!(world.failed().await, "Could not start Codex. Try again.");
    std::fs::remove_file(world.path("codex")).unwrap();
    world.start(None, None).await;
    let missing = "Codex is not installed. Install Codex, then sign in.";
    assert_eq!(world.failed().await, missing);
}

/// Through the link Codex would write the login of another account.
#[tokio::test]
async fn a_login_that_is_a_link_is_not_written_through() {
    let mut world = World::new().await;
    world.login("chatgpt", &["save", &completed("browser-1")]);
    world.start(None, Some(CallbackMode::Server)).await;
    world.phase(&["succeeded"]).await;
    let own = world.path(".codex-work/auth.json");
    std::fs::remove_file(&own).unwrap();
    std::os::unix::fs::symlink(world.path(".codex/auth.json"), &own).unwrap();
    let before = world.asked().len();
    world.start(None, Some(CallbackMode::Server)).await;
    let message = world.failed().await;
    assert!(
        message.contains("must be a real file, not a symlink"),
        "{message}"
    );
    let logout = world.flow.logout(Box::pin(async { Ok(()) })).await;
    assert!(logout.is_err());
    assert_eq!(world.asked().len(), before);
    assert_eq!(world.read(".codex/auth.json"), "the first login");
}

/// Also in a home that is not beside a shared one.
#[tokio::test]
async fn nor_is_one_in_a_home_of_its_own() {
    let mut world = World::of(&json!({"homePath": "~/.codex-work"})).await;
    std::fs::create_dir(world.path(".codex-work")).unwrap();
    let own = world.path(".codex-work/auth.json");
    std::os::unix::fs::symlink("../.codex/auth.json", &own).unwrap();
    world.login("chatgpt", &["save", &completed("browser-1")]);
    world.start(None, Some(CallbackMode::Server)).await;
    let message = world.failed().await;
    assert!(message.contains("is a link to another file"), "{message}");
    let logout = world.flow.logout(Box::pin(async { Ok(()) })).await;
    assert!(logout.is_err());
    assert!(world.asked().is_empty());
    assert!(own.is_symlink());
    assert_eq!(world.read(".codex/auth.json"), "the first login");

    std::fs::remove_file(&own).unwrap();
    world.start(None, Some(CallbackMode::Server)).await;
    world.phase(&["succeeded"]).await;
    assert_eq!(world.read(".codex-work/auth.json"), "the new login");
}

/// Two accounts could write one thread with it. Signing out writes none.
#[tokio::test]
async fn an_account_with_thread_locks_of_its_own_can_only_sign_out() {
    let mut world = World::new().await;
    std::fs::create_dir_all(world.path(".codex-work/thread-writer-locks")).unwrap();
    world.write(".codex-work/auth.json", "the second login");
    world.write("account-logout", "remove\n\"result\":{}");
    world.start(None, None).await;
    let message = world.failed().await;
    assert!(message.contains("thread locks of its own"), "{message}");
    let logout = world.flow.logout(Box::pin(async { Ok(()) })).await;
    assert_eq!(logout.unwrap()["message"], "Signed out of Codex.");
    assert!(!world.path(".codex-work/auth.json").exists());
}

#[tokio::test]
async fn signing_out_is_codexs_own() {
    let world = World::new().await;
    std::fs::create_dir(world.path(".codex-work")).unwrap();
    world.write(".codex-work/auth.json", "the second login");
    world.write("account-logout", "remove\n\"result\":{}");
    let done = world.flow.logout(Box::pin(async { Ok(()) })).await.unwrap();
    assert_eq!(done["message"], "Signed out of Codex.");
    assert_eq!(world.asked(), [json!(["account/logout", null])]);
    assert!(!world.path(".codex-work/auth.json").exists());
    assert_eq!(world.read(".codex/auth.json"), "the first login");
    assert_eq!(world.changes(), 1);

    world.write("account-logout", r#""error":{"code":1,"message":"secret"}"#);
    let refused = world.flow.logout(Box::pin(async { Ok(()) })).await;
    let detail = "Codex could not sign out. Try again.";
    assert_eq!(refused.unwrap_err().detail, detail);

    world.write("account-logout", r#"{"method":"nothing"}"#);
    let logout = world.flow.logout(Box::pin(async { Ok(()) }));
    tokio::pin!(logout);
    let refused = loop {
        tokio::select! {
            biased;
            refused = &mut logout => break refused,
            () = async {
                tokio::task::yield_now().await;
                if world.asked().len() == 3 {
                    world.clock.advance(Duration::from_secs(30)).await;
                }
            } => {}
        }
    };
    let detail = "Codex did not finish signing out in time.";
    assert_eq!(refused.unwrap_err().detail, detail);
    assert!(!world.runs());
}
