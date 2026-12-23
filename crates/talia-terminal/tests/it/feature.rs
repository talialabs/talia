//! The feature as the server assembles it: the method, the effect of a deleted
//! thread and the reaction to a settled one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{App, Feature, Need, Registry, RpcRequest, ServerOptions, assemble};
use talia_contracts::ServerSettings;
use talia_kernel::{
    Cause, EffectTable, Env, PendingEffect, ReactorList, ScriptTerminal, ScriptTerminals,
    SettingsReader, ShellEvent, ThreadDeviceClaims, cause,
};
use talia_model::{Event, EventBody, EventDraft, StoredEvent, ThreadId};
use talia_prims::{SeededRandom, SystemClock, Uuids};
use talia_terminal::TerminalFeature;
use tokio_util::sync::CancellationToken;

use crate::support::{PATIENCE, config, gone};

struct Reader(Arc<ServerSettings>);

impl SettingsReader for Reader {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        futures_util::stream::pending().boxed()
    }
}

/// What the engine would take from the registry.
type Tables = (
    Need<EffectTable>,
    Need<ReactorList>,
    Need<dyn ScriptTerminals>,
);

/// Stands in for the rest of the server.
struct Around {
    options: ServerOptions,
    settings: Arc<ServerSettings>,
    tables: std::sync::Mutex<Option<Tables>>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(SystemClock::new());
        let random = Arc::new(SeededRandom::from_text("feature"));
        app.provides(Arc::new(Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(random, clock)),
        }));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn SettingsReader>(Arc::new(Reader(Arc::clone(&self.settings))));
        app.slot::<EffectTable>();
        app.slot::<ReactorList>();
        let tables = (
            app.needs::<EffectTable>(),
            app.needs::<ReactorList>(),
            app.needs::<dyn ScriptTerminals>(),
        );
        if let Ok(mut taken) = self.tables.lock() {
            *taken = Some(tables);
        }
    }
}

struct Assembled {
    app: App,
    tables: Tables,
    home: tempfile::TempDir,
}

fn assembled() -> anyhow::Result<Assembled> {
    assembled_with(None)
}

/// With one more feature beside the terminals.
fn assembled_with(extra: Option<&dyn Feature>) -> anyhow::Result<Assembled> {
    let home = tempfile::tempdir()?;
    let around = Around {
        options: ServerOptions {
            host: None,
            port: 0,
            base_dir: home.path().to_owned(),
            state_dir: home.path().join("userdata"),
            cwd: home.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        },
        settings: Arc::new(serde_json::from_value(json!({}))?),
        tables: std::sync::Mutex::default(),
    };
    let environment = config(home.path()).base_env.into_iter().collect();
    let terminal = TerminalFeature { environment };
    let mut features: Vec<&dyn Feature> = vec![&around, &terminal];
    features.extend(extra);
    let app = assemble(&features).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
    let tables = around.tables.lock().ok().and_then(|mut taken| taken.take());
    Ok(Assembled {
        app,
        tables: tables.ok_or_else(|| anyhow::anyhow!("nothing registered"))?,
        home,
    })
}

impl Assembled {
    async fn call(&self, method: &str, payload: Value) -> anyhow::Result<Value> {
        let request = RpcRequest::local(method, payload);
        let answer = self.app.rpc.call(request).await;
        answer.map_err(|error| anyhow::anyhow!("{method}: {error:?}"))
    }

    /// Opens a shell and gives its process id.
    async fn open(&self, thread: &str) -> anyhow::Result<i32> {
        let cwd = self.home.path().display().to_string();
        let payload = json!({ "threadId": thread, "terminalId": "term-1", "cwd": cwd });
        let snapshot = self.call("terminal.open", payload).await?;
        let pid = snapshot["pid"].as_i64().and_then(|p| i32::try_from(p).ok());
        pid.ok_or_else(|| anyhow::anyhow!("no pid in {snapshot}"))
    }

    fn histories(&self) -> anyhow::Result<usize> {
        let logs = self.home.path().join("userdata/logs/terminals");
        Ok(std::fs::read_dir(logs)?.count())
    }

    async fn stop(self) -> anyhow::Result<()> {
        for (_, hook) in self.app.stop {
            hook().await.map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn a_deleted_threads_effect_takes_its_terminals_and_history() -> anyhow::Result<()> {
    let server = assembled()?;
    let pid = server.open("t1").await?;
    let kept = server.open("t2").await?;
    let effect = PendingEffect {
        id: "effect:c1:terminal.cleanup".into(),
        command_id: serde_json::from_value(json!("c1"))?,
        thread_id: serde_json::from_value(json!("t1"))?,
        request: talia_kernel::EffectRequest::TerminalCleanup,
        available_at: None,
    };
    let effects = server.tables.0.get();
    let cleanup = effects.get("terminal.cleanup");
    let cleanup = cleanup.ok_or_else(|| anyhow::anyhow!("no handler"))?;
    cleanup
        .execute(&effect, true, CancellationToken::new())
        .await?;
    gone(&[pid])?;
    assert!(crate::support::alive(kept));
    // Only the other thread's history is left, if it was written at all.
    assert!(server.histories()? <= 1);
    server.stop().await?;
    gone(&[kept])
}

/// The devices of a made-up thread: whether they can be released, and who was
/// asked for.
#[derive(Clone, Default)]
struct Claimed {
    held: Arc<AtomicBool>,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl ThreadDeviceClaims for Claimed {
    async fn release(&self, thread_id: &ThreadId) -> Result<(), Cause> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push(thread_id.to_string());
        }
        match self.held.load(Ordering::Relaxed) {
            true => Err(cause("the device host does not answer")),
            false => Ok(()),
        }
    }
}

impl Feature for Claimed {
    fn name(&self) -> &'static str {
        "claimed devices"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ThreadDeviceClaims>(Arc::new(self.clone()));
    }
}

#[tokio::test]
async fn a_claim_that_is_not_released_keeps_the_cleanup_to_be_tried_again() -> anyhow::Result<()> {
    let claimed = Claimed::default();
    claimed.held.store(true, Ordering::Relaxed);
    let server = assembled_with(Some(&claimed))?;
    let pid = server.open("t1").await?;
    let effect = PendingEffect {
        id: "effect:c1:terminal.cleanup".into(),
        command_id: serde_json::from_value(json!("c1"))?,
        thread_id: serde_json::from_value(json!("t1"))?,
        request: talia_kernel::EffectRequest::TerminalCleanup,
        available_at: None,
    };
    let effects = server.tables.0.get();
    let cleanup = effects.get("terminal.cleanup");
    let cleanup = cleanup.ok_or_else(|| anyhow::anyhow!("no handler"))?;
    let error = cleanup
        .execute(&effect, true, CancellationToken::new())
        .await
        .expect_err("a claim is still held");
    assert!(error.retry);
    assert_eq!(error.message, "the device host does not answer");
    // The terminals are closed whatever the devices say.
    gone(&[pid])?;

    claimed.held.store(false, Ordering::Relaxed);
    cleanup
        .execute(&effect, true, CancellationToken::new())
        .await?;
    let asked = claimed.asked.lock().map(|asked| asked.clone());
    assert_eq!(asked.ok(), Some(vec!["t1".to_owned(), "t1".to_owned()]));
    server.stop().await
}

fn settled(thread: &str, how: Value) -> anyhow::Result<StoredEvent> {
    let record = json!({
        "createdBy": "user", "creationSource": "web", "id": thread, "projectId": "p",
        "title": "T", "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "m" },
        "runtimeMode": "full-access", "interactionMode": "default",
        "branch": null, "worktreePath": null, "activeProviderThreadId": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": thread },
        "forkedFrom": null,
        "createdAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
        "archivedAt": null, "settledOverride": how, "settledAt": null,
        "lastVisitedAt": null, "deletedAt": null,
    });
    let body = EventBody::ThreadSettled(Box::new(serde_json::from_value(record)?));
    let at = serde_json::from_value(json!("1970-01-01T00:00:00.000Z"))?;
    let draft = EventDraft::new(serde_json::from_value(json!(thread))?, at, body);
    Ok(StoredEvent {
        sequence: 1,
        command_id: None,
        event: Event {
            id: serde_json::from_value(json!("event:1"))?,
            draft,
        },
    })
}

#[tokio::test]
async fn a_settled_thread_loses_its_idle_terminal() -> anyhow::Result<()> {
    let server = assembled()?;
    let pid = server.open("t1").await?;
    let reactors = server.tables.1.get();
    let reactor = reactors.0.first();
    let reactor = reactor.ok_or_else(|| anyhow::anyhow!("no reactor"))?;

    let active = settled("t1", json!("active"))?;
    assert!(reactor.wants(&active));
    reactor
        .handle(&active)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    assert!(crate::support::alive(pid));

    let done = settled("t1", json!("settled"))?;
    // A shell that prints while it is looked at is kept, and this one has yet
    // to print its prompt.
    let start = std::time::Instant::now();
    while crate::support::alive(pid) && start.elapsed() < PATIENCE {
        reactor
            .handle(&done)
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
    }
    gone(&[pid])?;
    // Closing keeps the history.
    server.stop().await
}

/// Reads the shell's events until one matches, keeping the output.
async fn until(
    events: &mut BoxStream<'static, ShellEvent>,
    output: &mut String,
    matches: impl Fn(&ShellEvent, &str) -> bool,
) -> anyhow::Result<()> {
    loop {
        let next = tokio::time::timeout(PATIENCE, events.next()).await;
        let event = next.map_err(|_| anyhow::anyhow!("nothing came; output {output:?}"))?;
        let event = event.ok_or_else(|| anyhow::anyhow!("the stream ended"))?;
        if let ShellEvent::Output(data) = &event {
            output.push_str(data);
        }
        if matches(&event, output) {
            return Ok(());
        }
    }
}

#[tokio::test]
async fn a_script_is_typed_into_a_terminal_and_its_shell_watched() -> anyhow::Result<()> {
    let server = assembled()?;
    let port = server.tables.2.get();
    let mut events = port.watch("t1", "setup-x");
    let terminal = ScriptTerminal {
        thread_id: "t1".into(),
        terminal_id: "setup-x".into(),
        cwd: server.home.path().display().to_string(),
        env: [("GREETING".to_owned(), "hello".to_owned())].into(),
        ..ScriptTerminal::default()
    };
    let shell = port.open(terminal).await.map_err(|e| anyhow::anyhow!(e))?;
    let shell = shell.ok_or_else(|| anyhow::anyhow!("no shell"))?;
    assert_eq!(shell.shell, "/bin/sh");
    let mut output = String::new();
    until(&mut events, &mut output, |event, _| {
        *event == ShellEvent::Started
    })
    .await?;

    let refuse: talia_kernel::MayWrite = Arc::new(|| Box::pin(async { false }));
    let line = "echo $GREETING-$((40+2))\r".to_owned();
    let written = port
        .write("t1", "setup-x", line.clone(), Some(shell.pid), Some(refuse))
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    assert!(!written);
    let wrong = port
        .write("t1", "setup-x", line.clone(), Some(shell.pid + 1), None)
        .await;
    assert!(wrong.is_err(), "{wrong:?}");
    let written = port
        .write("t1", "setup-x", line, Some(shell.pid), None)
        .await
        .map_err(|e| anyhow::anyhow!(e))?;
    assert!(written);
    until(&mut events, &mut output, |_, output| {
        output.contains("hello-42")
    })
    .await?;

    let start = std::time::Instant::now();
    while crate::support::alive(shell.pid) && start.elapsed() < PATIENCE {
        port.close_idle("t1", "setup-x", Some(shell.pid)).await;
    }
    gone(&[shell.pid])?;
    until(&mut events, &mut output, |event, _| {
        *event == ShellEvent::Closed
    })
    .await?;
    server.stop().await
}
