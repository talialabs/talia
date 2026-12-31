use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::sync::{Arc, Once};
use std::time::Duration;

use talia_agent_scope::scripted::{PID, Scripted};
use talia_agent_scope::{AgentScopes, Env, Host, Launch, Launched};
use talia_prims::clock::Sleep;
use talia_prims::{Clock, ManualClock, SystemClock, SystemRandom, Uuids};
use tempfile::TempDir;
use tokio::sync::Semaphore;

/// Time stands still between the looks at a scope. What limits the scripts is
/// real, so that a machine with much to do does not fail a test.
#[derive(Clone)]
pub struct Looks {
    pub manual: ManualClock,
    real: SystemClock,
    /// One for each time that a scope which is still stopping is left for a second.
    pub waits: Arc<Semaphore>,
}

impl Clock for Looks {
    fn now_millis(&self) -> i64 {
        self.manual.now_millis()
    }
    fn monotonic(&self) -> Duration {
        self.manual.monotonic()
    }
    fn sleep(&self, duration: Duration) -> Sleep {
        if duration >= Duration::from_secs(3) {
            self.real.sleep(duration)
        } else {
            let sleep = self.manual.sleep(duration);
            if duration == Duration::from_secs(1) {
                self.waits.add_permits(1);
            }
            sleep
        }
    }
}

pub struct World {
    /// Gone with the world.
    _dir: TempDir,
    pub systemd: Scripted,
    pub scopes: AgentScopes,
    pub clock: Looks,
}

impl World {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let systemd = Scripted::new(dir.path()).unwrap();
        systemd.program("agent", "#!/bin/sh\n").unwrap();
        let clock = Looks {
            manual: ManualClock::default(),
            real: SystemClock::new(),
            waits: Arc::new(Semaphore::new(0)),
        };
        let shared: Arc<dyn Clock> = Arc::new(clock.clone());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::clone(&shared)));
        let host = systemd.host(shared, uuids);
        Self {
            _dir: dir,
            systemd,
            scopes: AgentScopes::on(move || host.clone()),
            clock,
        }
    }

    /// The same machine for the next server.
    pub fn restarted(&self) -> AgentScopes {
        self.server(|_| {})
    }

    /// A server with this runtime directory, one that there is.
    pub fn in_runtime(&self, runtime: &Path) -> AgentScopes {
        self.in_runtime_as(runtime, PID)
    }

    pub fn in_runtime_as(&self, runtime: &Path, pid: u32) -> AgentScopes {
        self.server(|host| {
            host.pid = pid;
            host.env.insert("XDG_RUNTIME_DIR".into(), runtime.into());
        })
    }

    pub fn server(&self, change: impl FnOnce(&mut Host)) -> AgentScopes {
        let shared: Arc<dyn Clock> = Arc::new(self.clock.clone());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::clone(&shared)));
        let mut host = self.systemd.host(shared, uuids);
        change(&mut host);
        AgentScopes::on(move || host.clone())
    }

    pub async fn agent(&self, thread: &str) -> Launched {
        self.scopes.wrap(launch(&self.systemd.env(), thread)).await
    }

    /// Calls with this verb of systemctl.
    pub fn verbs(&self, verb: &str) -> Vec<Vec<String>> {
        let mut calls = self.systemd.calls().unwrap();
        calls.retain(|call| call[0] == "systemctl" && call[2] == verb);
        calls
    }

    /// Calls that end something.
    pub fn ends(&self) -> Vec<Vec<String>> {
        ["stop", "kill", "reset-failed"]
            .iter()
            .flat_map(|verb| self.verbs(verb))
            .collect()
    }
}

pub fn launch<'a>(env: &'a Env, thread: &'a str) -> Launch<'a> {
    Launch {
        command: "agent",
        args: &[],
        name: "claude",
        thread: Some(thread),
        env,
        survives_restart: false,
        shared: false,
    }
}

thread_local! {
    static LOGGED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Where the log of this test's thread goes.
struct Lines;

impl io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        LOGGED.with(|logged| logged.borrow_mut().extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Keeps what this test's thread logs from here on, at the level a server
/// writes by itself.
pub fn listen() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(|| Lines)
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("the only one");
    });
    drop(logged());
}

/// The lines since the last call.
pub fn logged() -> Vec<String> {
    let logged = String::from_utf8_lossy(&LOGGED.with(|logged| logged.take())).into_owned();
    logged.lines().map(str::to_owned).collect()
}
