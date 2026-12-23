//! Signing in by an agent's own login command in a terminal: a made-up agent
//! (`agent.sh`) in real processes, beside what upstream's `auth.ts` shows of
//! the same (`tests/upstream/terminal.mjs`, `tests/terminal.json`).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_acp_registry::settings::Instance;
use talia_acp_registry::spawner::Marked;
use talia_claude_cli::{Command, Spawner};
use talia_kernel::Env;
use talia_prims::{Clock, ManualClock, SystemClock};
use talia_sign_ins::acp::{AcpSignIn, Agents};
use talia_sign_ins::flow::{Callback, Controls, Flow, Given, Owner};
use tokio::sync::mpsc;

use crate::codex::random_ids;

const AGENT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/it/agent.sh");
const UPSTREAM: &str = include_str!("../terminal.json");

/// The made-up agent, run by `sh`, in a folder of its own.
struct MadeUp {
    home: PathBuf,
    signed: Mutex<Vec<bool>>,
}

#[async_trait]
impl Agents for MadeUp {
    fn instance(&self, entry: &Value) -> Option<Arc<Instance>> {
        let host = std::collections::BTreeMap::new();
        Instance::read(entry, &host, &self.home).ok().map(Arc::new)
    }
    async fn ready(&self, _: &Arc<Instance>) -> bool {
        true
    }
    async fn command(&self, _: &Arc<Instance>) -> Option<Command> {
        let env = [
            ("PATH", Path::new("/usr/bin:/bin")),
            ("HOME", &self.home),
            ("FROM_INSTANCE", Path::new("yes")),
        ];
        Some(Command {
            program: "/bin/sh".to_owned(),
            args: vec![AGENT.to_owned(), "acp".to_owned()],
            env: env.map(|(name, value)| (name.into(), value.into())).into(),
            cwd: Some(self.home.clone()),
        })
    }
    fn cwd(&self) -> PathBuf {
        self.home.clone()
    }
    fn spawner(&self) -> Arc<dyn Spawner> {
        Arc::new(Marked::new(random_ids()))
    }
    fn signed_in(&self, _: &str, _: &Instance, signed_in: bool) {
        self.signed.lock().unwrap().push(signed_in);
    }
}

struct World {
    home: tempfile::TempDir,
    agent: Arc<MadeUp>,
    flow: Flow,
    own: mpsc::UnboundedReceiver<Value>,
    other: mpsc::UnboundedReceiver<Value>,
}

impl World {
    async fn new(clock: Arc<dyn Clock>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let agent = Arc::new(MadeUp {
            home: home.path().to_owned(),
            signed: Mutex::default(),
        });
        let env = Env {
            clock,
            uuids: random_ids(),
        };
        let entry = json!({"driver": "acpRegistry", "config": {"source": "local"}});
        let sign_in = AcpSignIn {
            accounts: Arc::clone(&agent) as _,
            id: "made-up".to_owned(),
            instance: agent.instance(&entry).unwrap(),
            entry,
            secrets: None,
            env: env.clone(),
            on_changed: Arc::new(|| Box::pin(async {})),
        };
        let id = "made-up".parse().unwrap();
        let flow = Flow::new(id, Owner::Provider, Arc::new(sign_in), env);
        let own = flow.subscribe("own").await;
        let other = flow.subscribe("other").await;
        Self {
            home,
            agent,
            flow,
            own,
            other,
        }
    }

    async fn start(&self, method: &str) -> String {
        let method = Some(method.to_owned());
        let stop = Box::pin(async { Ok(()) });
        let started = self
            .flow
            .start("own", method, Callback::default(), stop)
            .await;
        started.unwrap()["flowId"].as_str().unwrap().to_owned()
    }

    async fn respond(
        &self,
        client: &str,
        flow: &str,
        data: &str,
        binary: bool,
        size: Option<(u16, u16)>,
    ) -> Result<Value, String> {
        let given = Given::Terminal {
            data: data.to_owned(),
            binary,
            size,
        };
        let answered = self
            .flow
            .respond(client, flow, "terminal", Some(given))
            .await;
        answered.map_err(|refused| refused.detail)
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.path().join(name)).unwrap()
    }
}

/// The next state that `wanted` takes, with those before it.
async fn until(
    states: &mut mpsc::UnboundedReceiver<Value>,
    mut wanted: impl FnMut(&Value) -> bool,
) -> Value {
    let found = async {
        loop {
            let state = states.recv().await.unwrap();
            if wanted(&state) {
                return state;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(60), found)
        .await
        .expect("the state never came")
}

fn shows(text: &'static str) -> impl Fn(&Value) -> bool {
    move |state| {
        let output = state["interaction"]["output"].as_str();
        output.is_some_and(|output| output.ends_with(text))
    }
}

fn phase(phase: &'static str) -> impl Fn(&Value) -> bool {
    move |state| state["phase"] == phase
}

fn real() -> Arc<dyn Clock> {
    Arc::new(SystemClock::new())
}

/// A state without what differs from run to run.
fn comparable(mut state: Value) -> Value {
    for key in ["flowId", "expiresAt", "instanceId"] {
        if !state[key].is_null() {
            state[key] = json!("set");
        }
    }
    state.as_object_mut().unwrap().shift_remove("methods");
    state
}

fn recorded() -> Value {
    serde_json::from_str(UPSTREAM).unwrap()
}

#[tokio::test]
async fn a_word_typed_into_the_terminal_signs_in() {
    let mut world = World::new(real()).await;
    let upstream = &recorded()["right"];
    let flow = world.start("word").await;
    let asked = until(&mut world.own, shows("Word: ")).await;
    assert_eq!(asked["methods"], upstream["methods"]);
    assert_eq!(comparable(asked), comparable(upstream["asked"].clone()));
    let args: Vec<&str> = upstream["spawned"]["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(world.file("args"), format!("{}\n", args.join(" ")));
    assert_eq!(world.file("env"), "word xterm-256color yes\n");

    // Another client sees that it goes on and nothing of the terminal, and
    // cannot type into it, even with the attempt's id.
    let seen = until(&mut world.other, phase("waiting")).await;
    assert_eq!(comparable(seen), comparable(upstream["other"].clone()));
    let typed = world.respond("other", &flow, "guess\r", false, None).await;
    let inactive = "This sign-in is no longer active in this client.";
    assert_eq!(typed.unwrap_err(), inactive);

    let sized = world
        .respond("own", &flow, "", false, Some((100, 30)))
        .await;
    sized.unwrap();
    world
        .respond("own", &flow, "swordfish\r", false, None)
        .await
        .unwrap();
    let mut last = Value::Null;
    let checking = until(&mut world.own, |state| {
        if state["phase"] == "waiting" {
            last = state["interaction"].clone();
        }
        state["phase"] == "verifying"
    })
    .await;
    assert_eq!(comparable(checking), comparable(upstream["checking"].clone()));
    let done = until(&mut world.own, phase("succeeded")).await;
    assert_eq!(comparable(done), comparable(upstream["done"].clone()));
    assert_eq!(*world.agent.signed.lock().unwrap(), [true]);
    // The terminal may be gone before its last words were shown.
    let output = last["output"].as_str().unwrap();
    assert!(upstream["output"].as_str().unwrap().starts_with(output));
    assert!(!output.contains("swordfish"), "the word was echoed");
    let other = until(&mut world.other, phase("succeeded")).await;
    assert!(other["interaction"].is_null());
}

#[tokio::test]
async fn a_command_that_fails_says_what_it_printed_last() {
    let mut world = World::new(real()).await;
    let flow = world.start("word").await;
    until(&mut world.own, shows("Word: ")).await;
    world
        .respond("own", &flow, "trout\r", false, None)
        .await
        .unwrap();
    let failed = until(&mut world.own, phase("failed")).await;
    assert_eq!(comparable(failed), comparable(recorded()["wrong"].clone()));
    assert!(world.agent.signed.lock().unwrap().is_empty());
    assert!(!world.home.path().join("word").exists());
}

#[tokio::test]
async fn binary_input_is_one_byte_in_each_unit() {
    let mut world = World::new(real()).await;
    let flow = world.start("bytes").await;
    until(&mut world.own, shows("Bytes: ")).await;
    let typed = world
        .respond("own", &flow, "\u{ff}\u{80}a", true, None)
        .await;
    typed.unwrap();
    until(&mut world.own, phase("succeeded")).await;
    // What came of it went by before the terminal was gone, or not at all.
    assert!(world.home.path().join("word").exists());
}

#[cfg(target_os = "linux")]
mod ends {
    use super::*;

    /// Whether the process is there and not only waiting to be collected.
    fn runs(pid: &str) -> bool {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        stat.is_ok_and(|stat| !stat.rsplit_once(") ").unwrap().1.starts_with('Z'))
    }

    /// The command, its child and one that left its session, all of which
    /// refuse to go.
    async fn waiting(world: &mut World) -> (String, Vec<String>) {
        let flow = world.start("wait").await;
        until(&mut world.own, shows("Waiting\r\n")).await;
        let pids: Vec<String> = world
            .file("pids")
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        assert_eq!(pids.len(), 3);
        assert!(pids.iter().all(|pid| runs(pid)), "{pids:?}");
        (flow, pids)
    }

    async fn gone(pids: &[String]) {
        let all = async {
            while pids.iter().any(|pid| runs(pid)) {
                tokio::task::yield_now().await;
            }
        };
        let within = tokio::time::timeout(Duration::from_secs(10), all).await;
        within.expect("a process of the sign-in still runs");
    }

    /// Far more is pasted than a terminal holds, into a command that goes on
    /// printing and never reads: no paste waits for it, and it still ends. The
    /// test has one thread, so a write that waited would stop it.
    #[tokio::test]
    async fn pasting_at_a_command_that_does_not_read_blocks_nothing() {
        let mut world = World::new(real()).await;
        let flow = world.start("deaf").await;
        until(&mut world.own, shows("tick\n")).await;
        let pids = [world.file("pids").trim().to_owned()];
        let paste = "a".repeat(4096);
        let pasted = async {
            for _ in 0..256 {
                let typed = world.respond("own", &flow, &paste, false, None).await;
                typed.unwrap();
            }
        };
        let pasted = tokio::time::timeout(Duration::from_secs(30), pasted).await;
        pasted.expect("a paste waited for the command");
        while world.own.try_recv().is_ok() {}
        until(&mut world.own, shows("tick\n")).await;
        let cancelled = world.flow.cancel("own", &flow);
        let cancelled = tokio::time::timeout(Duration::from_secs(30), cancelled).await;
        cancelled.expect("cancelling waited for the command").unwrap();
        gone(&pids).await;
    }

    #[tokio::test]
    async fn a_cancelled_attempt_leaves_no_process() {
        let mut world = World::new(real()).await;
        let (flow, pids) = waiting(&mut world).await;
        let state = world.flow.cancel("own", &flow).await.unwrap();
        assert!(state["interaction"].is_null());
        gone(&pids).await;
    }

    #[tokio::test]
    async fn a_server_that_stops_leaves_no_process() {
        let mut world = World::new(real()).await;
        let (_, pids) = waiting(&mut world).await;
        world.flow.close().await;
        gone(&pids).await;
    }

    #[tokio::test]
    async fn an_attempt_that_runs_out_of_time_leaves_no_process() {
        // Its own clock: the five minutes pass at once, and so does the time the
        // command has to go.
        let clock = ManualClock::default();
        let mut world = World::new(Arc::new(clock.clone())).await;
        let (_, pids) = waiting(&mut world).await;
        clock.advance(talia_sign_ins::flow::TIMEOUT).await;
        let failed = async {
            loop {
                match world.own.try_recv() {
                    Ok(state) if state["phase"] == "failed" => return state,
                    Ok(_) => {}
                    Err(_) => clock.advance(Duration::from_millis(50)).await,
                }
            }
        };
        let failed = tokio::time::timeout(Duration::from_secs(60), failed).await;
        let failed = failed.expect("it did not run out of time");
        assert_eq!(failed["message"], "Sign-in expired. Start again.");
        assert!(failed["interaction"].is_null());
        gone(&pids).await;
    }
}
