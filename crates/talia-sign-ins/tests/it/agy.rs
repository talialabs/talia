//! How Antigravity's sign-in runs `agy`, with a scripted one.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use talia_antigravity::catalog::Catalogs;
use talia_antigravity::launch::Instance;
use talia_antigravity::spawner::Marked;
use talia_kernel::testing::id;
use talia_prims::ManualClock;
use talia_sign_ins::antigravity::{Agy, Flow};
use talia_sign_ins::flow::{Callback, Controls, Given, Refused};
use tokio::sync::mpsc;

use crate::codex::random_ids;

const LINK: &str = "https://accounts.google.com/o/oauth2/auth?response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=s";
const CODE: &str = "4/the-secret";

/// Signs in with [`CODE`], and keeps the login as `token` in its profile.
/// `$dir/version` says what it is, `$dir/link` what it opens and `$dir/printed`
/// what it prints instead. It never answers the method that `$dir/stuck` names.
const AGY: &str = r#"#!/bin/sh
dir=$(dirname "$0")
{ echo "$@"; env; } >> "$dir/called"
token=$GEMINI_HOME/token
case "$*" in *" --login")
  echo $$ > "$dir/pid"
  echo "Open this link:"
  echo "  LINK  "
  read -r code || exit 9
  [ "$code" = 4/the-secret ] || { echo "bad $code" >&2; exit 1; }
  echo "$code" > "$token"
  exit 0;;
esac
option='{"id":"model","name":"Model","category":"model","type":"select","currentValue":"one","options":[{"value":"one","name":"One"},{"value":"two","name":"Two"}]}'
while read -r line; do
  id=$(echo "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9]*\),.*/\1/p')
  method=$(echo "$line" | sed -n 's/^{"jsonrpc":"2.0","id":[0-9]*,"method":"\([^"]*\)".*/\1/p')
  echo "$method" >> "$dir/asked"
  answer='"result":{}'
  [ "$method" = "$(cat "$dir/stuck" 2>/dev/null)" ] && continue
  case $method in
    initialize) answer='"result":{"protocolVersion":1,"agentInfo":{"version":"'$(cat "$dir/version")'"},"agentCapabilities":{"auth":{"logout":{}}}}';;
    authenticate)
      if [ -f "$dir/printed" ]; then
        cat "$dir/printed"
        cat "$dir/visited" > "$token"
      elif [ -f "$dir/link" ]; then
        # As Python opens a browser.
        eval "set -- $BROWSER"
        "$1" "$2" "$3" "$4" "$(cat "$dir/link")"
        cat "$dir/visited" > "$token"
      fi
      [ -f "$token" ] || answer='"error":{"code":-32000,"message":"nobody is signed in"}';;
    session/new) answer='"result":{"sessionId":"00000000-0000-4000-8000-000000000001","configOptions":['$option']}';;
    session/set_config_option) answer='"result":{"configOptions":['$option']}';;
    logout) rm "$token";;
  esac
  echo '{"jsonrpc":"2.0","id":'$id','$answer'}'
done
"#;

struct World {
    folder: tempfile::TempDir,
    profile: PathBuf,
    catalog: Arc<talia_antigravity::catalog::Catalog>,
    flow: Flow,
    states: mpsc::UnboundedReceiver<Value>,
    told: String,
    changes: Arc<AtomicUsize>,
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

impl World {
    async fn new(config: Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let agy = root.join("agy");
        write(&agy, &AGY.replace("LINK", LINK));
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).unwrap();
        write(&root.join("version"), "1.6.1");
        let path = format!("{}:/usr/bin:/bin", root.display());
        let env = [
            ("PATH", path.as_str()),
            ("DISPLAY", ":0"),
            ("BROWSER", "firefox"),
        ];
        let env = env
            .map(|(name, value)| (name.into(), value.into()))
            .into_iter()
            .collect();
        let entry = json!({"driver": "antigravity", "enabled": true, "config": config});
        let state = root.join("state");
        let instance = Instance::read("antigravity", &entry, &env, root, &state).unwrap();
        let instance = Arc::new(instance);
        std::fs::create_dir_all(&instance.profile).unwrap();
        let catalog = Catalogs::default().of("antigravity", &instance);
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changes);
        let env = talia_kernel::Env {
            clock: Arc::new(ManualClock::default()),
            uuids: random_ids(),
        };
        let agy = Agy {
            instance: Arc::clone(&instance),
            catalog: Arc::clone(&catalog),
            spawner: Arc::new(Marked(random_ids())),
            clock: Arc::clone(&env.clock),
            // Nobody waits for the check: it never ends here.
            on_changed: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                Box::pin(std::future::pending())
            }),
        };
        let flow = Flow::new(id("antigravity"), Arc::new(agy), env);
        let states = flow.subscribe("me").await;
        Self {
            profile: instance.profile.clone(),
            folder,
            catalog,
            flow,
            states,
            told: String::new(),
            changes,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    async fn start(&self) {
        let stop = Box::pin(std::future::ready(Ok(())));
        self.flow
            .start("me", None, Callback::default(), stop)
            .await
            .unwrap();
    }

    async fn phase(&mut self, phases: &[&str]) -> Value {
        loop {
            let state = self.states.recv().await.unwrap();
            self.told += &state.to_string();
            if phases.iter().any(|phase| state["phase"] == *phase) {
                return state;
            }
        }
    }

    async fn over(&mut self) -> Value {
        self.phase(&["succeeded", "failed", "cancelled"]).await
    }

    async fn enter(&self, waiting: &Value, code: &str) -> Result<Value, Refused> {
        let id = waiting["flowId"].as_str().unwrap();
        let given = Given::Credentials([("code".to_owned(), code.to_owned())].into());
        self.flow.respond("me", id, id, Some(given)).await
    }

    async fn sign_in(&mut self) {
        self.start().await;
        let waiting = self.phase(&["waiting"]).await;
        self.enter(&waiting, CODE).await.unwrap();
        let over = self.over().await;
        assert_eq!(over["message"], "Signed in with Google.", "{over}");
    }

    fn models(&self) -> Vec<Value> {
        let models = self.catalog.known().models;
        models
            .into_iter()
            .map(|model| model["slug"].clone())
            .collect()
    }
}

#[tokio::test]
async fn a_pasted_code_signs_in_and_the_models_are_known() {
    let mut world = World::new(json!({})).await;
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    assert_eq!(waiting["authorizationUrl"], LINK);
    world.enter(&waiting, CODE).await.unwrap();
    let over = world.over().await;
    assert_eq!(over["message"], "Signed in with Google.", "{over}");
    assert_eq!(world.models(), ["one", "two"]);
    assert_eq!(world.catalog.known().signed_in, Some(true));
    assert_eq!(world.changes.load(Ordering::Relaxed), 1);
    let asked = world.read("asked");
    assert!(
        asked.starts_with("initialize\nauthenticate\nsession/new\n"),
        "{asked}"
    );
    // Others can see a command line, and everybody with a link the state.
    assert!(!world.read("called").contains(CODE));
    assert!(!world.told.contains(CODE));
    let login = world.read("called");
    let login = login.split("\nacp ").next().unwrap();
    assert!(login.starts_with("acp --gemini-dir ") && login.contains(" --login\n"));
    assert!(!login.contains("\nDISPLAY="), "no browser opens there");
}

#[tokio::test]
async fn a_code_that_is_not_taken_changes_nothing() {
    let mut world = World::new(json!({})).await;
    world.sign_in().await;
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    world.enter(&waiting, "4/other").await.unwrap();
    let over = world.over().await;
    assert_eq!(
        over["message"],
        "Antigravity could not finish Google sign-in. Start sign-in again."
    );
    assert_eq!(world.models(), ["one", "two"]);
    assert_eq!(world.catalog.known().signed_in, Some(true));
}

/// A session shows that the account works, so the page no longer says what went
/// wrong with a sign-in before.
#[tokio::test]
async fn a_session_that_opens_ends_the_talk_of_a_failure() {
    let mut world = World::new(json!({})).await;
    world.catalog.on_session(world.flow.session_opened());
    world.start().await;
    let prompt = world.phase(&["waiting"]).await;
    let flow = prompt["flowId"].as_str().unwrap();
    world.catalog.learn(&[], &[], false, false);
    assert_eq!(world.phase(&["waiting"]).await["flowId"], prompt["flowId"]);
    world.flow.cancel("me", flow).await.unwrap();
    world.phase(&["cancelled"]).await;
    world.catalog.learn(&[], &[], false, false);
    let idle = world.states.recv().await.unwrap();
    assert_eq!(
        (&idle["phase"], &idle["message"]),
        (&json!("idle"), &Value::Null)
    );
}

#[tokio::test]
async fn giving_up_ends_the_login() {
    let mut world = World::new(json!({})).await;
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    let pid = world.read("pid");
    let running = || {
        std::process::Command::new("ps")
            .args(["-o", "pid=", "-p", pid.trim()])
            .output()
            .expect("ps")
            .status
            .success()
    };
    assert!(running());
    let id = waiting["flowId"].as_str().unwrap();
    let left = world.flow.cancel("me", id).await.unwrap();
    assert_eq!(left["message"], "Google sign-in was cancelled.");
    assert!(!running());
    assert_eq!(world.read("asked"), "", "it was not tried out");
}

/// The login is in the profile already when the attempt is given up.
#[tokio::test]
async fn a_login_that_is_not_tried_out_is_looked_at_again() {
    let mut world = World::new(json!({})).await;
    world.catalog.signed_out();
    write(&world.file("stuck"), "session/new");
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    world.enter(&waiting, CODE).await.unwrap();
    while !world.read("asked").contains("session/new") {
        tokio::task::yield_now().await;
    }
    let id = waiting["flowId"].as_str().unwrap();
    world.flow.cancel("me", id).await.unwrap();
    assert_eq!(world.catalog.known().signed_in, None);
}

#[tokio::test]
async fn a_server_that_stops_does_not_wait_for_a_sign_out() {
    let mut world = World::new(json!({})).await;
    world.sign_in().await;
    write(&world.file("stuck"), "logout");
    let stop = Box::pin(std::future::ready(Ok(())));
    let (left, ()) = tokio::join!(world.flow.logout(stop), async {
        while !world.read("asked").contains("logout") {
            tokio::task::yield_now().await;
        }
        world.flow.close().await;
    });
    let left = left.unwrap_err();
    assert_eq!(left.detail, "Antigravity sign-out failed. Try again.");
}

#[tokio::test]
async fn a_business_account_comes_back_through_the_browser() {
    a_business_account("link", "").await;
}

/// It ignores the stand-in for a browser.
#[tokio::test]
async fn a_business_account_whose_link_is_printed() {
    let before = "Open the following link to authenticate the ACP server: ";
    a_business_account("printed", before).await;
}

async fn a_business_account(file: &str, before: &str) {
    let config = json!({"authMethod": "oauth-business", "gcpProject": "p", "gcpLocation": "l"});
    let mut world = World::new(config).await;
    let agent = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = agent.local_addr().unwrap().port();
    let link = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A{port}%2F&state=s"
    );
    write(&world.file(file), &format!("{before}{link}\n"));
    let visited = world.file("visited");
    let made = std::process::Command::new("mkfifo").arg(&visited).status();
    assert!(made.unwrap().success());
    // The part of the agent that waits for the browser.
    let listening = std::thread::spawn(move || {
        let (mut browser, _) = agent.accept().unwrap();
        let mut request = [0; 1024];
        let read = browser.read(&mut request).unwrap();
        browser
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
        write(&visited, "signed in");
        // The connection stays open: the length says that this is all.
        (
            String::from_utf8_lossy(&request[..read]).into_owned(),
            browser,
        )
    });
    let logins = world.catalog.logins();
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    assert_eq!(waiting["authorizationUrl"], link);
    assert_eq!(waiting["interaction"]["type"], "browser");
    let id = waiting["flowId"].as_str().unwrap();
    let address = format!("http://127.0.0.1:{port}/?state=s&code={CODE}");
    world.flow.complete("me", id, address).await.unwrap();
    let (request, _browser) = listening.join().unwrap();
    assert!(
        request.starts_with(&format!("GET /?state=s&code={CODE} HTTP/1.1\r\n")),
        "{request}"
    );
    let over = world.over().await;
    assert_eq!(over["message"], "Signed in with Google.", "{over}");
    assert!(!world.told.contains(CODE));
    // Whatever was read of an account before may be another one's.
    assert!(world.catalog.logins() > logins);
}

#[tokio::test]
async fn signing_out_is_the_agents_own_and_forgets_the_models() {
    let mut world = World::new(json!({})).await;
    world.sign_in().await;
    assert!(world.profile.join("token").exists());
    let stop = Box::pin(std::future::ready(Ok(())));
    let state = world.flow.logout(stop).await.unwrap();
    assert_eq!(state["message"], "Signed out of Google.");
    assert!(!world.profile.join("token").exists());
    assert_eq!(world.models(), Vec::<Value>::new());
    assert_eq!(world.catalog.known().signed_in, Some(false));
}

#[tokio::test]
async fn an_agent_that_cannot_run_says_why() {
    let mut world = World::new(json!({})).await;
    write(&world.file("version"), "1.4.0");
    world.start().await;
    let waiting = world.phase(&["waiting"]).await;
    world.enter(&waiting, CODE).await.unwrap();
    let over = world.over().await;
    let told = over["message"].as_str().unwrap();
    assert!(
        told.starts_with("Antigravity 1.4.0 only serves allowlisted editors"),
        "{told}"
    );
    let stop = Box::pin(std::future::ready(Ok(())));
    let left = world.flow.logout(stop).await.unwrap();
    assert_eq!(left["message"], "Signed out of Google.");
    std::fs::remove_file(world.file("agy")).unwrap();
    world.start().await;
    let over = world.over().await;
    let told = over["message"].as_str().unwrap();
    assert!(told.starts_with("Antigravity ACP runtime is not installed."));
}

#[tokio::test]
async fn a_key_of_the_settings_is_tried_out() {
    let config = json!({"authMethod": "gemini-api-key", "apiKey": "the-key"});
    let mut world = World::new(config).await;
    world.start().await;
    let over = world.over().await;
    assert_eq!(
        over["message"],
        "Antigravity could not authenticate with the configured credentials."
    );
    write(&world.profile.join("token"), "");
    world.start().await;
    let over = world.over().await;
    assert_eq!(over["message"], "Connected to Antigravity.");
    assert_eq!(world.models(), ["one", "two"]);
    let missing = World::new(json!({"authMethod": "gemini-api-key"}));
    let mut missing = missing.await;
    missing.start().await;
    let over = missing.over().await;
    let told = "Enter a Gemini API key in the Antigravity provider settings.";
    assert_eq!(over["message"], told);
}
