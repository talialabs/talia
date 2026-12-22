//! The server's side: it follows what `talia tunnel` has set up, also while it
//! runs, and says how the tunnel is.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_app::{Feature, Phase, PublicHost, Registry, ServerOptions};
use talia_kernel::Env;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::calls;
use crate::connector::{Connector, NO_CONNECTION, State};
use crate::files::{Chosen, Files, Told, Word};
use crate::relay_client::{RelayClient, Variables};
use crate::setting::Setting;

/// How often the setting is looked at.
const LOOK: Duration = Duration::from_secs(2);

/// Runs the tunnel that is set up, and provides [`PublicHost`].
pub struct TunnelFeature {
    allowed: bool,
    variables: Variables,
}

impl Default for TunnelFeature {
    fn default() -> Self {
        Self {
            allowed: true,
            variables: Arc::new(variable),
        }
    }
}

impl TunnelFeature {
    /// Never opens one: for a server that somebody else may sign in to without
    /// a pairing code, as with a test session.
    #[must_use]
    pub fn closed() -> Self {
        Self {
            allowed: false,
            ..Self::default()
        }
    }

    /// Takes the environment from `variables`, for tests.
    #[must_use]
    pub fn reading(mut self, variables: Variables) -> Self {
        self.variables = variables;
        self
    }
}

#[derive(Clone, Default)]
struct Now {
    host: Option<String>,
    connected: bool,
}

#[derive(Default)]
struct Public(Mutex<Now>);

impl Public {
    fn now(&self) -> Now {
        let now = self.0.lock();
        now.unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set(&self, now: Now) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }
}

impl PublicHost for Public {
    fn configured(&self) -> Option<String> {
        self.now().host
    }

    fn serving(&self) -> Option<String> {
        let now = self.now();
        now.host.filter(|_| now.connected)
    }
}

/// Whether 127.0.0.1 leads to a server that listens on `host`.
fn is_local(host: Option<&str>) -> bool {
    matches!(
        host,
        None | Some("" | "0.0.0.0" | "::" | "127.0.0.1" | "localhost")
    )
}

struct Keeper {
    files: Files,
    options: Arc<ServerOptions>,
    env: Env,
    variables: Variables,
    public: Arc<Public>,
}

impl Keeper {
    /// The tunnel that is set up now. One that cannot be read is none.
    fn setting(&self, last: &mut String) -> Option<(Chosen, Setting)> {
        match self.files.setting() {
            Ok(setting) => {
                last.clear();
                setting
            }
            Err(error) => {
                let error = error.to_string();
                if *last != error {
                    tracing::error!("There is no tunnel. {error}");
                    *last = error;
                }
                None
            }
        }
    }

    fn tell(&self, chosen: &Chosen, state: &State) {
        let (word, why) = match state {
            State::Starting => (Word::Starting, None),
            State::NoConnection => (Word::Starting, Some(NO_CONNECTION.to_owned())),
            State::Unrouted => (Word::Unrouted, None),
            State::Connected => (Word::Connected, None),
            State::Failed(failure) => (Word::Failed, Some(failure.to_string())),
        };
        self.public.set(Now {
            host: Some(chosen.host.clone()),
            connected: word == Word::Connected,
        });
        self.files.tell(Some(&Told {
            pid: std::process::id(),
            chosen: chosen.clone(),
            state: word,
            why,
            since: self.env.now().to_string(),
        }));
    }

    /// Until `stop`: one tunnel at a time, the one that is set up.
    async fn keep(self, stop: CancellationToken) {
        let clock = Arc::clone(&self.env.clock);
        let client = Arc::new(RelayClient::new(
            &self.options.base_dir,
            Arc::clone(&self.variables),
            Arc::clone(&clock),
        ));
        let mut last = String::new();
        self.files.tell(None);
        while !stop.is_cancelled() {
            if let Some((chosen, setting)) = self.setting(&mut last) {
                self.hold(&client, &chosen, setting, &stop).await;
                self.public.set(Now::default());
                self.files.tell(None);
                continue;
            }
            tokio::select! {
                () = clock.sleep(LOOK) => {}
                () = stop.cancelled() => {}
            }
        }
    }

    /// Returns when `stop` says so or another tunnel, or none, is set up; the
    /// program is gone then.
    async fn hold(
        &self,
        client: &Arc<RelayClient>,
        chosen: &Chosen,
        setting: Setting,
        stop: &CancellationToken,
    ) {
        let connector = Connector::new(
            setting,
            self.options.port,
            &self.options.state_dir,
            Arc::clone(client),
            Arc::clone(&self.variables),
            Arc::clone(&self.env.clock),
        );
        let mut state: watch::Receiver<State> = connector.state();
        let end = stop.child_token();
        let run = async {
            if is_local(self.options.host.as_deref()) {
                connector.run(end.clone()).await;
            } else {
                connector.cannot_be_reached();
                end.cancelled().await;
            }
        };
        let watch = async {
            self.tell(chosen, &state.borrow_and_update().clone());
            loop {
                tokio::select! {
                    changed = state.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        let now = state.borrow_and_update().clone();
                        self.tell(chosen, &now);
                    }
                    () = self.env.clock.sleep(LOOK) => {
                        if self.files.chosen().ok().flatten().as_ref() != Some(chosen) {
                            tracing::info!("The tunnel is ended: it is no longer set up");
                            end.cancel();
                            return;
                        }
                    }
                }
            }
        };
        tokio::pin!(run, watch);
        tokio::select! {
            () = &mut run => {}
            () = &mut watch => run.await,
        }
    }
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl Feature for TunnelFeature {
    fn name(&self) -> &'static str {
        "tunnel"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let public = Arc::new(Public::default());
        app.provides::<dyn PublicHost>(public.clone());
        calls::register(app, Arc::clone(&self.variables));
        if !self.allowed {
            app.on_start(Phase::Welcome, move |_| {
                let clock = Arc::clone(&env.get().clock);
                let options = Arc::clone(options.get());
                async move {
                    end_leftover(&options.state_dir, clock).await;
                    Ok(())
                }
            });
            return;
        }

        let running: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
        let stop = CancellationToken::new();
        let (task, token) = (Arc::clone(&running), stop.clone());
        let variables = Arc::clone(&self.variables);
        app.on_start(Phase::Welcome, move |_| {
            let options = Arc::clone(options.get());
            let files = Files::of(&options.state_dir);
            // Known at once: the way in is printed soon.
            public.set(Now {
                host: files.chosen().ok().flatten().map(|chosen| chosen.host),
                connected: false,
            });
            let keeper = Keeper {
                files,
                options,
                env: (**env.get()).clone(),
                variables: Arc::clone(&variables),
                public: Arc::clone(&public),
            };
            let (task, token) = (Arc::clone(&task), token.clone());
            async move {
                // Before the first request is answered, and whatever is set up
                // now: one that a killed talia left still leads here, and
                // without a setting its requests would count as local ones.
                end_leftover(&keeper.options.state_dir, Arc::clone(&keeper.env.clock)).await;
                let run = tokio::spawn(keeper.keep(token));
                *task.lock().unwrap_or_else(PoisonError::into_inner) = Some(run);
                Ok(())
            }
        });
        app.on_stop(move || {
            stop.cancel();
            let run = running.lock();
            let run = run.unwrap_or_else(PoisonError::into_inner).take();
            async move {
                if let Some(run) = run {
                    run.await?;
                }
                Ok(())
            }
        });
    }
}

/// Ends a program that a killed server left in `state_dir`, when none runs.
pub(crate) async fn end_leftover(state_dir: &Path, clock: Arc<dyn talia_prims::Clock>) {
    crate::connector::ledger(state_dir, clock).reap().await;
}
