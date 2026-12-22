use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{
    Environment, EnvironmentCapabilities, Feature, Phase, Registry, RpcError, RpcRequest,
    ServerOptions,
};
use talia_auth::LinkSessions;
use talia_contracts_rpc::{
    PeerLinkClientPairingInput, PeerLinkCreateInput, PeerLinkLinkPairingInput, PeerLinkRemoveInput,
};
use talia_kernel::Env;
use talia_prims::{Random, SystemRandom};
use talia_settings::SecretFiles;
use talia_store::Store;

use crate::accept::{self, Accept};
use crate::links::For;
use crate::links::{Failure, Inner, PeerLinks};
use crate::threads::relay::Relay;
use crate::threads::serve::Serve;
use crate::transport::{Transport, encoded};

/// `peerLinks.*`, the routes of the sign-in of a link, and what a linked
/// environment may ask for beside `/mcp`.
pub struct PeersFeature {
    random: Arc<dyn Random>,
}

impl PeersFeature {
    /// `random` makes grants, states and the key of client ids. Anything but
    /// [`SystemRandom`] is for tests.
    pub fn new(random: Arc<dyn Random>) -> Self {
        Self { random }
    }
}

impl Default for PeersFeature {
    fn default() -> Self {
        Self::new(Arc::new(SystemRandom))
    }
}

/// The decoded payload. The server has checked it against the contract.
fn input<T: serde::de::DeserializeOwned>(request: &RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload.clone())
        .map_err(|error| RpcError::Die(error.to_string()))
}

fn answer(result: Result<impl serde::Serialize, Failure>) -> Result<Value, RpcError> {
    Ok(encoded(&result?))
}

fn methods(app: &mut Registry, links: &PeerLinks) {
    let sessions = app.needs::<dyn LinkSessions>();
    let of = |links: &PeerLinks| links.clone();
    let peers = of(links);
    app.unary("peerLinks.list", move |_| {
        let peers = peers.clone();
        async move { Ok(json!({ "links": encoded(&peers.list().await?) })) }
    });
    let peers = of(links);
    app.unary("peerLinks.names", move |_| {
        let peers = peers.clone();
        async move { Ok(json!({ "links": encoded(&peers.names().await?) })) }
    });
    let peers = of(links);
    app.unary("peerLinks.link", move |request: RpcRequest| {
        let peers = peers.clone();
        async move {
            let input: PeerLinkCreateInput = input(&request)?;
            answer(peers.link(&input, false).await.map(|(link, _)| link))
        }
    });
    let peers = of(links);
    app.unary("peerLinks.unlink", move |request: RpcRequest| {
        let peers = peers.clone();
        async move {
            let input: PeerLinkRemoveInput = input(&request)?;
            // Runs to its end when the client leaves: the row goes first, and
            // the session over there has to go too.
            let work = async move { peers.unlink(&input.environment_id).await };
            let done = tokio::spawn(work).await;
            answer(done.map_err(|error| RpcError::Die(error.to_string()))?)
        }
    });
    let (peers, labels) = (of(links), sessions.clone());
    app.unary("peerLinks.pairClient", move |request: RpcRequest| {
        let (peers, labels) = (peers.clone(), labels.clone());
        async move {
            let input: PeerLinkClientPairingInput = input(&request)?;
            let session = &request.session;
            let label = labels.get().client_label(&session.session_id).await;
            let scopes = session.scopes.iter().cloned().collect();
            let environment = input.environment_id.as_str();
            answer(
                peers
                    .ask_pairing(environment, &label, For::Client(scopes))
                    .await,
            )
        }
    });
    let peers = of(links);
    app.unary("peerLinks.pairLink", move |request: RpcRequest| {
        let (peers, labels) = (peers.clone(), sessions.clone());
        async move {
            let input: PeerLinkLinkPairingInput = input(&request)?;
            let label = labels.get().client_label(&request.session.session_id).await;
            let environment = input.environment_id.as_str();
            answer(
                peers
                    .ask_pairing(environment, &label, For::Link(input.access))
                    .await,
            )
        }
    });
}

fn threads(app: &mut Registry, links: &PeerLinks) {
    let peers = links.clone();
    app.unary("peerLinks.threadHistoryPage", move |request: RpcRequest| {
        let peers = peers.clone();
        async move { peers.thread_history(&request.payload).await }
    });
    let peers = links.clone();
    app.unary("peerLinks.threadItem", move |request: RpcRequest| {
        let peers = peers.clone();
        async move { peers.thread_item(&request.payload).await }
    });
    app.stream("peerLinks.subscribeThread", Relay(links.clone()));
    Serve::add_routes(app);
}

impl Feature for PeersFeature {
    fn name(&self) -> &'static str {
        "peers"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let env = app.needs::<Env>();
        let files = options.clone();
        let links = PeerLinks::new(Inner {
            store: app.needs::<Store>(),
            env: env.clone(),
            environment: app.needs::<dyn Environment>(),
            secrets: Box::new(move || SecretFiles::new(&files.get().state_dir)),
            random: Arc::clone(&self.random),
            transport: Transport::default(),
        });
        app.provides(Arc::new(links.clone()));
        methods(app, &links);
        threads(app, &links);

        let sessions = app.needs::<dyn LinkSessions>();
        let accept = Arc::new(Accept::new(env, sessions, Arc::clone(&self.random)));
        accept::http::add_routes(app, &accept);
        app.on_start(Phase::Configure, move |_| {
            let accept = Arc::clone(&accept);
            let files = SecretFiles::new(&options.get().state_dir);
            async move {
                let random = Arc::clone(&accept.random);
                let read =
                    tokio::task::spawn_blocking(move || accept::signing_key(&files, &*random));
                let _ = accept.key.set(read.await??);
                Ok(())
            }
        });
        // `/mcp` gives a link nothing yet, so its limits hold and its work
        // cannot leave the link.
        app.slot::<EnvironmentCapabilities>().announce(&[
            "peerLinks",
            "peerLinkPairingCodes",
            "mcpModeLimitHeader",
            "linkFence",
            "linkClientPairing",
            "linkPairingForLink",
        ]);
    }
}
