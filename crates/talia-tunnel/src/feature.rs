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
use crate::connector::{Connector, GIVES_UP, Program, State};
use crate::files::{Chosen, Files, Told, Word};
use crate::lent::{Held, Lent, Loan};
use crate::relay_client::{RelayClient, Variables};
use crate::setting::Setting;

/// How often the setting is looked at.
const LOOK: Duration = Duration::from_secs(2);

/// Runs the tunnel that is set up, or else the one that is lent, and provides
/// [`PublicHost`] and [`Lent`].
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

/// Whose tunnel is held open.
#[derive(Clone, PartialEq, Eq)]
enum Whose {
    /// The one of `talia tunnel`.
    Own(Chosen),
    /// Of [`Lent`], by its id.
    Lent(String),
}

struct Keeper {
    files: Files,
    options: Arc<ServerOptions>,
    env: Env,
    variables: Variables,
    public: Arc<Public>,
    lent: Arc<Lent>,
    wanted: watch::Receiver<Option<Loan>>,
}

impl Keeper {
    /// The user's own tunnel. A setting that cannot be read is none.
    fn own(&self, last: &mut String) -> Option<(Chosen, Setting)> {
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

    /// The tunnel to hold open now, where `own` is the user's.
    fn wanted(&self, own: Option<(Chosen, Setting)>) -> Option<(Whose, Setting)> {
        if let Some((chosen, setting)) = own {
            return Some((Whose::Own(chosen), setting));
        }
        let loan = self.wanted.borrow().clone()?;
        Some((Whose::Lent(loan.id), loan.setting))
    }

    fn tell(&self, whose: &Whose, host: &str, state: &State, program: Option<Program>) {
        self.public.set(Now {
            host: Some(host.to_owned()),
            connected: *state == State::Connected,
        });
        let chosen = match whose {
            Whose::Own(chosen) => chosen.clone(),
            Whose::Lent(id) => {
                let (id, state) = (id.clone(), state.clone());
                self.lent.tell(Some(Held { id, state, program }));
                return;
            }
        };
        let word = match state {
            State::Starting | State::NoConnection => Word::Starting,
            State::Unrouted => Word::Unrouted,
            State::Connected => Word::Connected,
            State::Failed(_) => Word::Failed,
        };
        self.files.tell(Some(&Told {
            pid: std::process::id(),
            chosen,
            state: word,
            why: state.why(),
            since: self.env.now().to_string(),
        }));
    }

    /// Until `stop`: one tunnel at a time, the one that is wanted.
    async fn keep(mut self, stop: CancellationToken) {
        let clock = Arc::clone(&self.env.clock);
        let client = Arc::new(RelayClient::new(
            &self.options.base_dir,
            Arc::clone(&self.variables),
            Arc::clone(&clock),
        ));
        let mut last = String::new();
        self.files.tell(None);
        while !stop.is_cancelled() {
            self.wanted.mark_unchanged();
            let own = self.own(&mut last);
            if let Some((whose, setting)) = self.wanted(own) {
                self.hold(&client, &whose, setting, &stop).await;
                self.public.set(Now::default());
                match whose {
                    Whose::Own(_) => self.files.tell(None),
                    Whose::Lent(_) => self.lent.tell(None),
                }
                continue;
            }
            tokio::select! {
                () = clock.sleep(LOOK) => {}
                Ok(()) = self.wanted.changed() => {}
                () = stop.cancelled() => {}
            }
        }
    }

    /// Returns when the tunnel to hold open is not `whose` any more.
    async fn wants_another(&self, whose: &Whose, lent: &mut watch::Receiver<Option<Loan>>) {
        loop {
            tokio::select! {
                () = self.env.clock.sleep(LOOK) => {}
                Ok(()) = lent.changed() => {}
            }
            let own = self.files.setting().ok().flatten();
            if self.wanted(own).is_none_or(|(now, _)| now != *whose) {
                return;
            }
        }
    }

    /// Returns when `stop` says so or another tunnel, or none, is wanted; the
    /// program is gone then.
    async fn hold(
        &self,
        client: &Arc<RelayClient>,
        whose: &Whose,
        setting: Setting,
        stop: &CancellationToken,
    ) {
        let host = setting.host.to_string();
        let mut connector = Connector::new(
            setting,
            self.options.port,
            &self.options.state_dir,
            Arc::clone(client),
            Arc::clone(&self.variables),
            Arc::clone(&self.env.clock),
        );
        if matches!(whose, Whose::Lent(_)) {
            connector = connector.lent(self.lent.restarts());
        }
        let mut state: watch::Receiver<State> = connector.state();
        let mut program = connector.running();
        let mut lent = self.wanted.clone();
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
            let is_lent = matches!(whose, Whose::Lent(_));
            loop {
                let now = state.borrow_and_update().clone();
                let running = program.borrow_and_update().clone();
                self.tell(whose, &host, &now, running);
                tokio::select! {
                    changed = state.changed() => match changed {
                        Ok(()) => continue,
                        Err(_) => return,
                    },
                    // What is said of the user's own is only its state.
                    Ok(()) = program.changed(), if is_lent => continue,
                    () = self.wants_another(whose, &mut lent) => {
                        tracing::info!("The tunnel is ended: it is no longer set up");
                        end.cancel();
                        return;
                    }
                }
            }
        };
        let ends = async {
            tokio::pin!(run, watch);
            tokio::select! {
                () = &mut run => {}
                () = &mut watch => run.await,
            }
        };
        // What does not end stays written down for the next start.
        let gives_up = async {
            stop.cancelled().await;
            self.env.clock.sleep(GIVES_UP).await;
        };
        tokio::select! {
            () = ends => {}
            () = gives_up => {}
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
        let lent = Arc::new(Lent::default());
        app.provides(Arc::clone(&lent));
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
                lent: Arc::clone(&lent),
                wanted: lent.wanted(),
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

/// Ends the program that a killed server left for `state_dir`, a lent tunnel's
/// too. For when no server runs: what takes its port then would be public.
pub async fn end_leftover(state_dir: &Path, clock: Arc<dyn talia_prims::Clock>) {
    crate::connector::ledger(state_dir, clock).reap().await;
}
