//! This server on the tailnet for as long as it runs: published with Tailscale
//! Serve, and told to the web app as a direct endpoint once the https address
//! answers (upstream's `server.ts` and `environment/DirectEndpoints.ts`).

use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, BoxStream};
use talia_app::{Feature, Registry, ServedAddress};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::Tailscale;
use crate::serve::{Publication, manage};

/// `TAILSCALE_SERVE_ENDPOINT_ATTEMPTS`: the first https request may take
/// seconds to provision a certificate.
const ATTEMPTS: u32 = 5;
/// `TAILSCALE_SERVE_ENDPOINT_RETRY_DELAY`.
const RETRY: Duration = Duration::from_secs(1);
/// How often the address is asked again: it can break and be repaired.
const RECHECK: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default)]
struct State {
    /// The start is over: published or not, answering or not.
    settled: bool,
    /// The https address, while it answers as this server.
    origin: Option<String>,
}

/// Publishing this server; the feature tells its https address.
#[derive(Clone)]
pub struct Serving {
    tailscale: Tailscale,
    publication: Publication,
    environment_id: String,
    state: Arc<watch::Sender<State>>,
}

impl Serving {
    #[must_use]
    pub fn new(tailscale: Tailscale, publication: Publication, environment_id: String) -> Self {
        Self {
            tailscale,
            publication,
            environment_id,
            state: Arc::new(watch::Sender::new(State::default())),
        }
    }

    /// Publishes until `stop`, then takes the route down if it is still ours.
    /// Await the handle for that.
    pub fn start(&self, stop: CancellationToken) -> JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move { this.run(stop).await })
    }

    /// The https address under which this server answers, once the start is
    /// over.
    pub async fn origin(&self) -> Option<String> {
        let mut state = self.state.subscribe();
        let settled = state.wait_for(|state| state.settled).await.ok()?;
        settled.origin.clone()
    }

    async fn run(&self, stop: CancellationToken) {
        let (published, up) = oneshot::channel();
        let managed = manage(
            &self.tailscale,
            self.publication.clone(),
            published,
            stop.clone(),
        );
        let watched = async {
            // A start that published nothing is over at once; a repair may
            // still take the port later.
            let mut origin = None;
            if up.await.unwrap_or(false) {
                for attempt in 0..ATTEMPTS {
                    if attempt > 0 {
                        self.tailscale.clock.sleep(RETRY).await;
                    }
                    origin = self.answering().await;
                    if origin.is_some() {
                        break;
                    }
                }
            }
            loop {
                self.settle(origin);
                self.tailscale.clock.sleep(RECHECK).await;
                origin = self.answering().await;
            }
        };
        let watched = async {
            tokio::select! {
                () = watched => {}
                () = stop.cancelled() => self.settle(None),
            }
        };
        tokio::join!(managed, watched);
    }

    async fn answering(&self) -> Option<String> {
        self.tailscale
            .served_origin(self.publication.serve_port, &self.environment_id)
            .await
    }

    fn settle(&self, origin: Option<String>) {
        self.state.send_replace(State {
            settled: true,
            origin,
        });
    }
}

/// `buildTailscaleHttpsBaseUrl` writes the address with its slash.
fn base_url(origin: Option<&str>) -> Option<String> {
    origin.map(|origin| format!("{origin}/"))
}

impl ServedAddress for Serving {
    fn current(&self) -> Option<String> {
        base_url(self.state.borrow().origin.as_deref())
    }

    fn changes(&self) -> BoxStream<'static, Option<String>> {
        let state = self.state.subscribe();
        Box::pin(stream::unfold(
            (state, None::<Option<String>>),
            |(mut state, told)| async move {
                loop {
                    let now = {
                        let state = state.borrow_and_update();
                        state.settled.then(|| base_url(state.origin.as_deref()))
                    };
                    if let Some(now) = now
                        && told.as_ref() != Some(&now)
                    {
                        return Some((now.clone(), (state, Some(now))));
                    }
                    state.changed().await.ok()?;
                }
            },
        ))
    }
}

impl Feature for Serving {
    fn name(&self) -> &'static str {
        "tailscale"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ServedAddress>(Arc::new(self.clone()));
    }
}

#[cfg(test)]
mod tests {
    use futures_util::{FutureExt as _, StreamExt as _};
    use talia_prims::ManualClock;

    use super::*;

    #[test]
    fn each_new_address_is_told_once() {
        let serving = Serving::new(
            Tailscale::new(Arc::new(ManualClock::at(0))),
            Publication {
                url_host: "127.0.0.1".to_owned(),
                local_port: 3773,
                serve_port: 8443,
                note: "tailscale-serve.json".into(),
            },
            "environment".to_owned(),
        );
        let mut changes = serving.changes();
        let mut next = || changes.next().now_or_never();
        // Nothing is said before the start is over.
        assert_eq!(next(), None);
        assert_eq!(serving.current(), None);
        serving.settle(None);
        assert_eq!(next(), Some(Some(None)));
        let origin = "https://desktop.tail.ts.net:8443".to_owned();
        serving.settle(Some(origin.clone()));
        let told = "https://desktop.tail.ts.net:8443/".to_owned();
        assert_eq!(next(), Some(Some(Some(told.clone()))));
        assert_eq!(serving.current(), Some(told));
        // Every look ends in a settle; the same answer is not said again.
        serving.settle(Some(origin));
        assert_eq!(next(), None);
        serving.settle(None);
        assert_eq!(next(), Some(Some(None)));
    }
}
