//! The machine stays awake while agents work (`background/KeepAwake.ts`):
//! while a run goes, background work is pending or the checks of a watched
//! pull request run, and `keepAwakeWhileAgentsWork` is on, a
//! `systemd-inhibit` or a `caffeinate` holds the machine awake, and for a
//! minute after. One that waits for a person does not: that can take days.

use std::ffi::OsString;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt as _;
use rustix::process::{Pid, Signal, kill_process_group};
use talia_kernel::{Env, EventFilter, EventSink, EventStream, SettingsReader, Subscription};
use talia_model::EventBody;
use talia_store::Store;
use talia_store::rusqlite::Connection;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

/// Bridges the gap between one run and the next.
const RELEASE_GRACE: Duration = Duration::from_secs(60);

/// A machine without an inhibitor (no logind) is asked ever less often.
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(600);

/// The command that holds the machine awake until it is ended (`inhibitorCommand`).
/// It writes a line once it holds, and ends by itself if the server dies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inhibitor {
    program: &'static str,
    args: Vec<String>,
    /// Ends when the server closes its standard input, which dying does too.
    piped_stdin: bool,
}

// Windows holds this until the script ends.
const WINDOWS_HOLD: &str = "$t = Add-Type -Name Power -Namespace T3 -PassThru -MemberDefinition \
'[DllImport(\"kernel32.dll\")] public static extern uint SetThreadExecutionState(uint f);'; \
[void]$t::SetThreadExecutionState([uint32]2147483649); [Console]::Out.WriteLine()";

impl Inhibitor {
    /// For this machine. `None` where upstream has none either.
    pub(crate) fn here() -> Option<Self> {
        // A service has no `WSL_DISTRO_NAME`; the kernel says it.
        let wsl = cfg!(target_os = "linux")
            && std::fs::read_to_string("/proc/sys/kernel/osrelease")
                .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"));
        Self::of(std::env::consts::OS, wsl, std::process::id())
    }

    fn of(os: &str, wsl: bool, server: u32) -> Option<Self> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        // logind inside the virtual machine of WSL cannot keep Windows awake,
        // and Windows cannot wait for a Linux process.
        if wsl {
            let script = format!("{WINDOWS_HOLD}; [void][Console]::In.ReadToEnd()");
            return Some(Self {
                program: "powershell.exe",
                args: words(&["-NoProfile", "-NonInteractive", "-Command", &script]),
                piped_stdin: true,
            });
        }
        let server = server.to_string();
        let (program, args) = match os {
            "macos" => (
                "sh",
                words(&["-c", "echo && exec caffeinate -i -w \"$0\"", &server]),
            ),
            // The script starts only once logind grants the lock.
            "linux" => (
                "systemd-inhibit",
                words(&[
                    "--what=sleep",
                    "--who=talia",
                    "--why=Agents are working",
                    "--mode=block",
                    "sh",
                    "-c",
                    "echo && while kill -0 \"$0\" 2>/dev/null; do sleep 5; done",
                    &server,
                ]),
            ),
            _ => return None,
        };
        Some(Self {
            program,
            args,
            piped_stdin: false,
        })
    }
}

/// Ends the whole group of the command, its shell with it, unless it has ended.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // It may be gone already.
            let _ = kill_process_group(group, Signal::TERM);
        }
    }
}

/// Runs the command once; why it ended.
async fn held(inhibitor: &Inhibitor, path: Option<&OsString>) -> String {
    let mut command = Command::new(inhibitor.program);
    command
        .args(&inhibitor.args)
        .stdin(if inhibitor.piped_stdin {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return format!("{}: {error}", inhibitor.program),
    };
    // Dropped before the child, so the group goes while its id is its own.
    let pid = child.id().and_then(|pid| Pid::from_raw(pid.cast_signed()));
    let mut group = Group(pid);
    let (Some(stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return "it has no output".to_owned();
    };
    let holding = async {
        let mut line = String::new();
        if BufReader::new(stdout)
            .read_line(&mut line)
            .await
            .is_ok_and(|read| read > 0)
        {
            tracing::info!(pid = child.id(), "keep-awake holding sleep inhibitor");
        }
    };
    let mut said = Vec::new();
    let (_, _) = tokio::join!(holding, stderr.read_to_end(&mut said));
    let status = child.wait().await;
    group.0 = None;
    let said = String::from_utf8_lossy(&said);
    let said = said.trim();
    match status {
        Ok(status) if said.is_empty() => format!("sleep inhibitor ended: {status}"),
        Ok(status) => format!("sleep inhibitor ended: {status}: {said}"),
        Err(error) => error.to_string(),
    }
}

/// Holds until it is dropped, starting the command again when it ends.
async fn hold(inhibitor: Inhibitor, env: Env, path: Option<OsString>) {
    let mut wait = FIRST_RETRY;
    loop {
        let why = held(&inhibitor, path.as_ref()).await;
        tracing::warn!("keep-awake sleep inhibitor stopped: {why}");
        env.clock.sleep(wait).await;
        wait = (wait * 2).min(LAST_RETRY);
    }
}

/// Whether anything works that the machine must stay awake for
/// (`hasActiveWork`). The query is upstream's, on its partial indexes.
pub(crate) fn has_active_work(conn: &Connection) -> talia_store::Result<bool> {
    const SQL: &str = include_str!("keep_awake.sql");
    Ok(conn.query_row(SQL, [], |row| row.get::<_, bool>(0))?)
}

/// The events that can change that.
fn may_change_work(body: &EventBody) -> bool {
    matches!(
        body,
        EventBody::RunCreated(_)
            | EventBody::RunUpdated(_)
            | EventBody::ProviderThreadUpdated(_)
            | EventBody::ThreadPullRequestSynced(_)
            | EventBody::ThreadPullRequestLinkUpdated(_)
            // Unlinking a pull request comes through it.
            | EventBody::ThreadMetadataUpdated(_)
            | EventBody::ThreadArchived(_)
            | EventBody::ThreadUnarchived(_)
            | EventBody::ThreadSettled(_)
            | EventBody::ThreadDeleted(_)
    )
}

pub(crate) struct Keeper {
    pub inhibitor: Inhibitor,
    pub settings: Arc<dyn SettingsReader>,
    pub store: Store,
    pub sink: Arc<dyn EventSink>,
    pub env: Env,
    /// Where the command is looked for, when not the server's own `PATH`.
    pub path: Option<OsString>,
}

impl Keeper {
    async fn busy(&self) -> Option<bool> {
        match self.store.read(has_active_work).await {
            Ok(busy) => Some(busy),
            Err(error) => {
                tracing::warn!(%error, "keep-awake could not read active work");
                None
            }
        }
    }

    pub(crate) async fn run(self, stop: CancellationToken) {
        let mut changes = self.settings.changes();
        let mut listening = true;
        let mut holding: Option<AbortOnDropHandle<()>> = None;
        let mut release = None;
        let mut retry = FIRST_RETRY;
        // The cursor before the look, so that what changes between is seen again.
        let mut after = self.sink.latest_sequence(None).await.unwrap_or_default();
        let mut events = self.follow(after);
        let mut busy = self.busy().await.unwrap_or(false);
        loop {
            let wanted = busy && self.settings.current().keep_awake_while_agents_work;
            if wanted {
                release = None;
                holding.get_or_insert_with(|| {
                    let held = hold(self.inhibitor.clone(), self.env.clone(), self.path.clone());
                    AbortOnDropHandle::new(tokio::spawn(held))
                });
            } else if holding.is_some() && release.is_none() {
                release = Some(self.env.clock.sleep(RELEASE_GRACE));
            }
            tokio::select! {
                () = stop.cancelled() => return,
                change = changes.next(), if listening => listening = change.is_some(),
                () = async {
                    match release.as_mut() {
                        Some(release) => release.await,
                        None => std::future::pending().await,
                    }
                } => {
                    release = None;
                    holding = None;
                    tracing::info!("keep-awake released sleep inhibitor");
                }
                event = events.next() => match event {
                    Some(Ok(event)) => {
                        after = event.sequence;
                        retry = FIRST_RETRY;
                        if may_change_work(&event.event.body) {
                            busy = self.busy().await.unwrap_or(busy);
                        }
                    }
                    failed => {
                        if let Some(Err(error)) = failed {
                            tracing::warn!(%error, "keep-awake event stream failed");
                        }
                        tokio::select! {
                            () = stop.cancelled() => return,
                            () = self.env.clock.sleep(retry) => {}
                        }
                        retry = (retry * 2).min(LAST_RETRY);
                        events = self.follow(after);
                        busy = self.busy().await.unwrap_or(busy);
                    }
                },
            }
        }
    }

    fn follow(&self, after_sequence: i64) -> EventStream {
        self.sink.subscribe(Subscription {
            thread_id: None,
            after_sequence,
            through_sequence: None,
            kind: None,
            // Text streaming in does not queue here.
            filter: EventFilter::Lifecycle,
            bounded: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use futures_util::stream::{self, BoxStream};
    use serde_json::{Value, json};
    use talia_contracts::ServerSettings;
    use talia_kernel::testing::FakeSink;
    use talia_prims::{ManualClock, UuidSource};
    use talia_store::StateDir;
    use tokio::net::unix::pipe;
    use tokio::sync::watch;

    use super::*;

    #[test]
    fn each_machine_has_upstream_s_command() {
        let program = |os, wsl| Inhibitor::of(os, wsl, 7).map(|found| found.program);
        assert_eq!(program("linux", false), Some("systemd-inhibit"));
        assert_eq!(program("linux", true), Some("powershell.exe"));
        assert_eq!(program("macos", false), Some("sh"));
        assert_eq!(program("freebsd", false), None);
        let linux = Inhibitor::of("linux", false, 7).unwrap();
        assert_eq!(linux.args.first().map(String::as_str), Some("--what=sleep"));
        assert_eq!(linux.args.last().map(String::as_str), Some("7"));
        assert!(!linux.piped_stdin);
    }

    async fn database(folder: &Path) -> Store {
        let state = StateDir::new(folder.join("userdata"));
        Store::open(talia_store::Options::new(state)).await.unwrap()
    }

    async fn run(store: &Store, sql: &'static str) {
        store
            .write::<_, talia_store::Error>(move |tx| {
                talia_store::Result::Ok(tx.execute_batch(sql)?)
            })
            .await
            .unwrap();
    }

    const CLEAR: &str = "DELETE FROM orchestration_v2_projection_runs; \
        DELETE FROM orchestration_v2_projection_threads; \
        DELETE FROM orchestration_v2_projection_provider_threads;";

    #[tokio::test]
    async fn runs_background_work_and_watched_checks_are_work() {
        let folder = tempfile::tempdir().unwrap();
        let store = database(folder.path()).await;
        let busy = async || store.read(has_active_work).await.unwrap();
        assert!(!busy().await);
        for (status, works) in [
            ("preparing", true),
            ("starting", true),
            ("running", true),
            // These can last for days: a person is asked.
            ("waiting", false),
            ("queued", false),
            ("completed", false),
        ] {
            run(&store, CLEAR).await;
            store
                .write::<_, talia_store::Error>(move |tx| {
                    let sql = "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, \
                        ordinal, provider, status, requested_at, payload_json) \
                        VALUES ('r', 't', 1, 'codex', ?1, 'now', '{}')";
                    talia_store::Result::Ok(tx.execute(sql, [status])?)
                })
                .await
                .unwrap();
            assert_eq!(busy().await, works, "{status}");
        }
        let pending = |tasks: Value, deleted: bool| {
            let store = store.clone();
            async move {
                run(&store, CLEAR).await;
                let payload = json!({ "pendingBackgroundTasks": tasks }).to_string();
                store
                    .write::<_, talia_store::Error>(move |tx| {
                        let sql = "INSERT INTO orchestration_v2_projection_provider_threads \
                            (provider_thread_id, thread_id, provider, status, updated_at, \
                            payload_json) VALUES ('p', 't', 'codex', 'idle', 'now', ?1)";
                        tx.execute(sql, [payload])?;
                        if deleted {
                            tx.execute_batch(
                                "INSERT INTO orchestration_v2_projection_threads (thread_id, \
                                project_id, title, default_provider, runtime_mode, \
                                interaction_mode, created_at, updated_at, deleted_at, \
                                payload_json) VALUES ('t', 'p', 't', 'codex', 'full-access', \
                                'default', 'now', 'now', 'now', '{}')",
                            )?;
                        }
                        talia_store::Result::Ok(())
                    })
                    .await
                    .unwrap();
                store.read(has_active_work).await.unwrap()
            }
        };
        assert!(pending(json!([{ "kind": "subagent" }]), false).await);
        assert!(pending(json!([{ "kind": "background_task" }]), false).await);
        assert!(pending(json!([{ "kind": "command", "awaited": true }]), false).await);
        assert!(!pending(json!([{ "kind": "command" }]), false).await);
        assert!(!pending(json!([]), false).await);
        assert!(!pending(json!([{ "kind": "subagent" }]), true).await);
        for (link, works) in [
            (json!({ "watch": {} }), true),
            (json!({ "watch": { "checksPending": true } }), true),
            (json!({ "watch": { "checksPending": false } }), false),
            (json!({ "watch": {}, "source": "stack-dismissed" }), false),
            (json!({}), false),
        ] {
            run(&store, CLEAR).await;
            let payload = json!({ "pullRequests": [link] }).to_string();
            store
                .write::<_, talia_store::Error>(move |tx| {
                    let sql = "INSERT INTO orchestration_v2_projection_threads (thread_id, \
                        project_id, title, default_provider, runtime_mode, interaction_mode, \
                        created_at, updated_at, payload_json) VALUES ('t', 'p', 't', 'codex', \
                        'full-access', 'default', 'now', 'now', ?1)";
                    talia_store::Result::Ok(tx.execute(sql, [payload])?)
                })
                .await
                .unwrap();
            assert_eq!(busy().await, works, "{link}");
        }
        store.close().await;
    }

    /// Settings whose changes a test makes.
    struct Settings {
        current: Mutex<Arc<ServerSettings>>,
        changed: watch::Sender<()>,
    }

    impl Settings {
        fn set(&self, value: Value) {
            let settings = serde_json::from_value(value).unwrap();
            *self.current.lock().unwrap() = Arc::new(settings);
            self.changed.send_replace(());
        }
    }

    impl SettingsReader for Settings {
        fn current(&self) -> Arc<ServerSettings> {
            Arc::clone(&self.current.lock().unwrap())
        }

        fn changes(&self) -> BoxStream<'static, ()> {
            let changed = self.changed.subscribe();
            Box::pin(stream::unfold(changed, |mut changed| async move {
                changed.changed().await.ok()?;
                Some(((), changed))
            }))
        }
    }

    struct Ids;

    impl UuidSource for Ids {
        fn v4(&self) -> String {
            "v4".to_owned()
        }
        fn v7(&self) -> String {
            "v7".to_owned()
        }
    }

    /// The next line of the pipe, or `None` once nothing holds it open.
    async fn line(pipe: &mut pipe::Receiver) -> Option<String> {
        let mut read = Vec::new();
        loop {
            pipe.readable().await.unwrap();
            let mut buffer = [0; 512];
            match pipe.try_read(&mut buffer) {
                Ok(0) => return None,
                Ok(n) => {
                    read.extend_from_slice(&buffer[..n]);
                    if read.ends_with(b"\n") {
                        return Some(String::from_utf8(read).unwrap());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("{error}"),
            }
        }
    }

    #[tokio::test]
    async fn holds_while_work_and_the_setting_last_and_a_minute_longer() {
        let folder = tempfile::tempdir().unwrap();
        let pipe_at = folder.path().join("inhibitor");
        let made = std::process::Command::new("mkfifo").arg(&pipe_at).status();
        assert!(made.unwrap().success());
        let mut held = pipe::OpenOptions::new().open_receiver(&pipe_at).unwrap();
        // The stand-in for systemd-inhibit: what it was asked goes into the pipe,
        // which stays open as long as anything it started lives.
        let script = format!(
            "#!/bin/sh\nexec 9>'{}'\necho \"$*\" >&9\n\
             while [ \"${{1#--}}\" != \"$1\" ]; do shift; done\nexec \"$@\"\n",
            pipe_at.display()
        );
        let program = folder.path().join("systemd-inhibit");
        std::fs::write(&program, script).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let store = database(folder.path()).await;
        run(
            &store,
            "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, \
             status, requested_at, payload_json) VALUES ('r', 't', 1, 'codex', 'running', 'now', \
             '{}')",
        )
        .await;
        let settings = Arc::new(Settings {
            current: Mutex::new(Arc::new(serde_json::from_value(json!({})).unwrap())),
            changed: watch::Sender::new(()),
        });
        let clock = ManualClock::at(0);
        let keeper = Keeper {
            inhibitor: Inhibitor::of("linux", false, std::process::id()).unwrap(),
            settings: Arc::clone(&settings) as Arc<dyn SettingsReader>,
            store: store.clone(),
            sink: Arc::new(FakeSink::default()),
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(Ids),
            },
            path: Some(format!("{}:/usr/bin:/bin", folder.path().display()).into()),
        };
        let stop = CancellationToken::new();
        let running = tokio::spawn(keeper.run(stop.clone()));
        let asked = line(&mut held).await.expect("the inhibitor starts");
        assert!(
            asked.starts_with("--what=sleep --who=talia --why=Agents are working --mode=block sh"),
            "{asked}"
        );

        settings.set(json!({ "keepAwakeWhileAgentsWork": false }));
        while clock.sleepers() == 0 {
            tokio::task::yield_now().await;
        }
        clock.advance(RELEASE_GRACE).await;
        assert_eq!(line(&mut held).await, None, "released after the grace");

        stop.cancel();
        running.await.unwrap();
        store.close().await;
    }
}
