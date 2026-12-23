//! Claude's sign-in with a scripted `claude`, as in upstream's
//! `ClaudeAuth.test.ts`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::testing::{CountingUuids, id};
use talia_prims::{Clock, ManualClock};
use talia_sign_ins::claude::{ClaudeSignIn, NewWatcher, system_watcher};
use talia_sign_ins::flow::{Callback, CallbackMode, Controls, Flow, Owner, Refused, States};
use tokio::sync::mpsc;

const PRINTED: &str = "https://claude.ai/oauth/authorize?abc123";
const OPENED: &str = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A40123%2Fcallback&state=s";
const OPENED_CODE: &str = "https://claude.ai/oauth/authorize?code=true&redirect_uri=https%3A%2F%2Fconsole.anthropic.com%2Foauth%2Fcode%2Fcallback&state=s";

/// Prints a link and asks for the code, or opens the browser and waits for its
/// return through the fifo `callback`. Writes down how it was called.
const CLAUDE: &str = r#"#!/bin/sh
dir="$HOME"
{ echo "$@"; env; } >> "$dir/called"
case "$1 $2" in
"auth login")
  echo "$3" > "$dir/method"
  echo $$ > "$dir/pid"
  echo "$BROWSER" > "$dir/browser"
  @before
  echo "Opening browser to sign in…"
  @open
  echo "If the browser didn't open, visit:" >&2
  printf '%s\n' '@printed'
  printf 'Paste code here if prompted > '
  if [ -e "$dir/callback" ]; then
    read -r done < "$dir/callback"
  else
    IFS= read -r code || exit 1
    printf '%s' "$code" > "$dir/received"
    if [ "$code" != good-code ]; then
      echo "Invalid code: $code"
      echo "Invalid code: $code" >&2
      exit 1
    fi
  fi
  @signed_in
  ;;
"auth status")
  if [ -e "$dir/hangs" ]; then read -r never < "$dir/hangs"; fi
  if [ -e "$dir/signed-in" ]; then echo '{"loggedIn":true,"email":"a@b.test"}'; exit 0; fi
  echo '{"loggedIn":false}'; exit 1
  ;;
"auth logout")
  if [ -e "$dir/stays" ]; then exit 1; fi
  rm -f "$dir/signed-in"
  ;;
esac
"#;

struct Script<'a> {
    before: &'a str,
    open: String,
    printed: &'a str,
    signed_in: &'a str,
    watcher: NewWatcher,
}

impl Default for Script<'_> {
    fn default() -> Self {
        Self {
            before: ":",
            open: format!(r#""$BROWSER" '{OPENED}'"#),
            printed: PRINTED,
            signed_in: r#"touch "$dir/signed-in""#,
            watcher: system_watcher,
        }
    }
}

/// Tells of every sleep, so that a test moves the time once it is waited for.
struct Told(ManualClock, mpsc::UnboundedSender<Duration>);

impl Clock for Told {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }
    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }
    fn sleep(&self, duration: Duration) -> talia_prims::clock::Sleep {
        let _ = self.1.send(duration);
        self.0.sleep(duration)
    }
}

struct World {
    home: tempfile::TempDir,
    clock: ManualClock,
    sleeps: mpsc::UnboundedReceiver<Duration>,
    flow: Flow,
    states: States,
    /// Everything a client has been told.
    told: Mutex<String>,
    changes: Arc<AtomicUsize>,
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl World {
    async fn new(script: Script<'_>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let text = CLAUDE
            .replace("@before", script.before)
            .replace("@open", &script.open)
            .replace("@printed", script.printed)
            .replace("@signed_in", script.signed_in);
        let binary = home.path().join("claude");
        executable(&binary, &text);
        let clock = ManualClock::default();
        let (sender, sleeps) = mpsc::unbounded_channel();
        let told: Arc<dyn Clock> = Arc::new(Told(clock.clone(), sender));
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changes);
        let sign_in = ClaudeSignIn {
            binary: binary.to_str().unwrap().to_owned(),
            env: [
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("HOME".into(), home.path().into()),
            ]
            .into_iter()
            .collect(),
            home: home.path().to_owned(),
            clock: Arc::clone(&told),
            on_changed: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                Box::pin(std::future::ready(()))
            }),
            watcher: script.watcher,
        };
        let env = talia_kernel::Env {
            clock: told,
            uuids: Arc::new(CountingUuids::default()),
        };
        let flow = Flow::new(id("claudeAgent"), Owner::Provider, Arc::new(sign_in), env);
        let states = flow.subscribe("me").await;
        Self {
            home,
            clock,
            sleeps,
            flow,
            states,
            told: Mutex::default(),
            changes,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    fn fifo(&self, name: &str) {
        let made = std::process::Command::new("mkfifo")
            .arg(self.path(name))
            .status();
        assert!(made.unwrap().success());
    }

    fn hear<T: std::fmt::Debug>(&self, result: Result<Value, T>) -> Result<Value, T> {
        self.told.lock().unwrap().push_str(&format!("{result:?}"));
        result
    }

    async fn start(&self, method: Option<&str>, mode: CallbackMode) {
        let callback = Callback {
            mode: Some(mode),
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

    async fn finished(&mut self) -> Value {
        self.phase(&["succeeded", "failed", "cancelled"]).await
    }

    async fn paste(&self, prompt: &Value, code: &str) -> Result<Value, Refused> {
        let flow = prompt["flowId"].as_str().unwrap();
        let answer = self.flow.complete("me", flow, code.to_owned()).await;
        self.hear(answer)
    }

    /// Lets `duration` pass once something waits that long.
    async fn pass(&mut self, duration: Duration) {
        while self.sleeps.recv().await.unwrap() != duration {}
        self.clock.advance(duration).await;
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

fn interaction(url: &str, takes_code: bool) -> Value {
    json!({
        "type": "browser", "id": "v4-1", "url": url, "requiresConsent": false,
        "acceptsCallback": takes_code, "callbackKind": "code",
    })
}

#[tokio::test]
async fn the_pasted_code_goes_to_the_cli_and_its_status_decides() {
    let mut world = World::new(Script::default()).await;
    world.start(Some("console"), CallbackMode::Client).await;
    let prompt = world.phase(&["waiting"]).await;
    assert_eq!(prompt["interaction"], interaction(PRINTED, true));
    // Only this user can enter the directory of the stand-in for the browser.
    let browser = PathBuf::from(world.read("browser").trim());
    let directory = browser.parent().unwrap().to_owned();
    let mode = std::fs::metadata(&directory).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");

    world.paste(&prompt, " good-code ").await.unwrap();
    let done = world.finished().await;
    assert_eq!(done["phase"], "succeeded", "{done}");
    assert_eq!(world.read("received"), "good-code");
    assert_eq!(world.read("method").trim(), "--console");
    assert_eq!(world.changes(), 1);
    assert!(!directory.exists());
    // Others can see a command line.
    assert!(!world.read("called").contains("good-code"));
}

#[tokio::test]
async fn the_browser_on_this_machine_returns_to_the_cli() {
    let mut world = World::new(Script::default()).await;
    world.fifo("callback");
    world.start(None, CallbackMode::Server).await;
    let prompt = world.phase(&["waiting"]).await;
    assert_eq!(prompt["interaction"], interaction(OPENED, false));
    let refusal = world.paste(&prompt, "good-code").await.unwrap_err();
    assert_eq!(
        refusal.detail,
        "This sign-in does not accept a redirect URL."
    );
    let callback = world.path("callback");
    tokio::task::spawn_blocking(move || std::fs::write(callback, "done\n"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(world.finished().await["phase"], "succeeded");
    assert_eq!(world.read("method").trim(), "--claudeai");
}

/// As on a machine whose watchers are all taken.
fn no_watcher(_: mpsc::Sender<()>) -> notify::Result<notify::RecommendedWatcher> {
    Err(notify::Error::io(std::io::Error::from_raw_os_error(24)))
}

#[tokio::test]
async fn a_link_that_cannot_be_watched_for_is_looked_for_at_intervals() {
    // The link is printed before the browser is opened here, so that a sign-in
    // that does not look again has nothing but the printed one.
    let open = format!(
        r#"echo "Visit: {PRINTED}"; read -r go < "$dir/open"; "$BROWSER" '{OPENED}'; echo > "$dir/opened""#
    );
    let mut world = World::new(Script {
        open,
        watcher: no_watcher,
        ..Script::default()
    })
    .await;
    for name in ["open", "opened", "callback"] {
        world.fifo(name);
    }
    world.start(None, CallbackMode::Server).await;
    let look = Duration::from_millis(200);
    loop {
        tokio::select! {
            sleep = world.sleeps.recv() => if sleep == Some(look) { break },
            state = world.states.recv() => assert_ne!(state.unwrap()["phase"], "waiting"),
        }
    }
    let (open, opened) = (world.path("open"), world.path("opened"));
    tokio::task::spawn_blocking(move || {
        std::fs::write(open, "go\n")?;
        std::fs::read(opened)
    })
    .await
    .unwrap()
    .unwrap();
    world.clock.advance(look).await;
    let prompt = world.phase(&["waiting"]).await;
    assert_eq!(prompt["interaction"], interaction(OPENED, false));
    let callback = world.path("callback");
    tokio::task::spawn_blocking(move || std::fs::write(callback, "done\n"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(world.finished().await["phase"], "succeeded");
}

#[tokio::test]
async fn a_page_that_shows_a_code_takes_one_on_this_machine_too() {
    let mut world = World::new(Script {
        open: format!(r#""$BROWSER" --new-tab '{OPENED_CODE}'"#),
        ..Script::default()
    })
    .await;
    world.start(None, CallbackMode::Server).await;
    let prompt = world.phase(&["waiting"]).await;
    assert_eq!(prompt["interaction"], interaction(OPENED_CODE, true));
    world.paste(&prompt, "good-code").await.unwrap();
    assert_eq!(world.finished().await["phase"], "succeeded");
}

#[tokio::test]
async fn a_cli_that_opens_nothing_has_its_printed_link_shown() {
    let printed = format!("\x1b[36mVisit: {PRINTED}\x1b[0m");
    let mut world = World::new(Script {
        open: ":".to_owned(),
        printed: &printed,
        ..Script::default()
    })
    .await;
    world.start(None, CallbackMode::Server).await;
    world.pass(Duration::from_secs(1)).await;
    let prompt = world.phase(&["waiting"]).await;
    assert_eq!(prompt["interaction"], interaction(PRINTED, true));
    world.paste(&prompt, "good-code").await.unwrap();
    assert_eq!(world.finished().await["phase"], "succeeded");
}

#[tokio::test]
async fn a_rejected_code_is_not_repeated() {
    let mut world = World::new(Script::default()).await;
    world.start(None, CallbackMode::Client).await;
    let prompt = world.phase(&["waiting"]).await;
    let long = "s".repeat(4097);
    for malformed in ["secret code-123", "  ", &long] {
        let refusal = world.paste(&prompt, malformed).await.unwrap_err();
        assert_eq!(refusal.operation, "complete");
        let detail = "Paste the code that claude.ai shows, then try again.";
        assert_eq!(refusal.detail, detail);
    }
    world.paste(&prompt, "secret-code-123").await.unwrap();
    let done = world.finished().await;
    assert_eq!(done["phase"], "failed");
    let detail = "Claude Code could not finish sign-in. Start sign-in again.";
    assert_eq!(done["message"], detail);
    // It ran to its end, so the account may be another one.
    assert_eq!(world.changes(), 1);
    assert!(!world.told.lock().unwrap().contains("secret"));
}

#[tokio::test]
async fn a_cli_that_is_done_but_signed_out_has_failed() {
    let mut world = World::new(Script {
        signed_in: ":",
        ..Script::default()
    })
    .await;
    world.start(None, CallbackMode::Client).await;
    let prompt = world.phase(&["waiting"]).await;
    world.paste(&prompt, "good-code").await.unwrap();
    let done = world.finished().await;
    let detail = "Claude Code did not report a signed-in account. Start sign-in again.";
    assert_eq!(
        (&done["phase"], &done["message"]),
        (&json!("failed"), &json!(detail))
    );
}

#[tokio::test]
async fn a_cli_without_a_link_has_failed() {
    let mut world = World::new(Script {
        before: "echo https://evil.test/login; exit 0",
        ..Script::default()
    })
    .await;
    world.start(None, CallbackMode::Client).await;
    let detail = "Claude Code stopped before it showed a sign-in link.";
    assert_eq!(world.finished().await["message"], detail);

    std::fs::remove_file(world.path("claude")).unwrap();
    world.start(None, CallbackMode::Client).await;
    let detail = "Could not start Claude Code sign-in.";
    assert_eq!(world.finished().await["message"], detail);
}

#[tokio::test]
async fn cancelling_ends_the_cli() {
    let mut world = World::new(Script::default()).await;
    world.start(None, CallbackMode::Client).await;
    let prompt = world.phase(&["waiting"]).await;
    assert!(world.runs());
    let flow = prompt["flowId"].as_str().unwrap();
    let state = world.flow.cancel("me", flow).await.unwrap();
    assert_eq!(state["phase"], "cancelled");
    assert!(!world.runs());
    // It may have saved an account.
    assert_eq!(world.changes(), 1);
}

#[tokio::test]
async fn a_cli_that_does_not_end_is_killed() {
    let mut world = World::new(Script {
        before: "trap '' TERM",
        ..Script::default()
    })
    .await;
    world.start(None, CallbackMode::Client).await;
    world.phase(&["waiting"]).await;
    world.clock.advance(Duration::from_secs(300)).await;
    world.pass(Duration::from_secs(3)).await;
    let done = world.finished().await;
    assert_eq!(done["message"], "Sign-in expired. Start again.");
    assert!(!world.runs());
}

#[tokio::test]
async fn a_status_that_does_not_come_is_none() {
    let mut world = World::new(Script::default()).await;
    world.fifo("hangs");
    world.start(None, CallbackMode::Client).await;
    let prompt = world.phase(&["waiting"]).await;
    world.paste(&prompt, "good-code").await.unwrap();
    world.pass(Duration::from_secs(30)).await;
    assert_eq!(world.finished().await["phase"], "failed");
}

#[tokio::test]
async fn signing_out_is_the_clis_own() {
    let world = World::new(Script::default()).await;
    std::fs::write(world.path("signed-in"), "").unwrap();
    std::fs::write(world.path("stays"), "").unwrap();
    let logout = || world.flow.logout(Box::pin(async { Ok(()) }));
    let refusal = logout().await.unwrap_err();
    assert_eq!(refusal.detail, "Could not sign out of Claude Code.");
    std::fs::remove_file(world.path("stays")).unwrap();
    let state = logout().await.unwrap();
    assert_eq!(state["message"], "Signed out of Claude Code.");
    assert!(!world.path("signed-in").exists());
    assert_eq!(world.changes(), 2);
}
