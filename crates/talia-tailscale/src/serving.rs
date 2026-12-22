//! This server on the tailnet for as long as it runs: published with Tailscale
//! Serve, and told to the web app as a direct endpoint once the https address
//! answers (upstream's `server.ts` and `environment/DirectEndpoints.ts`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart, ConfigParts, Feature, Registry};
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

/// Publishing this server; the feature shows its https address to the web app.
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

/// The keys of the server's config that say where it is reached. Nothing
/// while the address does not answer, which leaves the config's empty list.
fn endpoints(origin: Option<&str>) -> Map<String, Value> {
    let mut config = Map::new();
    if let Some(origin) = origin {
        let endpoint = json!({ "kind": "tailnet", "httpBaseUrl": format!("{origin}/") });
        config.insert("directEndpoints".to_owned(), json!([endpoint]));
    }
    config
}

impl ConfigPart for Serving {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        endpoints(self.state.borrow().origin.as_deref())
    }
}

impl Feature for Serving {
    fn name(&self) -> &'static str {
        "tailscale"
    }

    fn register(&self, app: &mut Registry) {
        let part: Arc<dyn ConfigPart> = Arc::new(self.clone());
        app.slot::<ConfigParts>().0.push(part);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_a_tailnet_endpoint() {
        let endpoints = endpoints(Some("https://desktop.tail.ts.net:8443"));
        assert_eq!(
            Value::Object(endpoints),
            json!({ "directEndpoints": [
                { "kind": "tailnet", "httpBaseUrl": "https://desktop.tail.ts.net:8443/" }
            ] })
        );
        assert!(super::endpoints(None).is_empty());
    }
}
