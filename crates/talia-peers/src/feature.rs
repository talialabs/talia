use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{
    Environment, EnvironmentCapabilities, Feature, Need, Phase, Registry, RpcError, RpcRequest,
    ServerOptions,
};
use talia_auth::LinkSessions;
use talia_contracts_rpc::{
    PeerLinkClientPairingInput, PeerLinkCreateInput, PeerLinkLinkPairingInput, PeerLinkRemoveInput,
};
use talia_kernel::{Env, LinkedEnvironments, OrchestrationRegistry, RemoteTasks};
use talia_prims::{Random, SystemRandom};
use talia_settings::SecretFiles;
use talia_store::Store;

use crate::accept::{self, Accept};
use crate::calls::Forward;
use crate::calls::client::Client;
use crate::links::For;
use crate::links::{Failure, Inner, PeerLinks};
use crate::requests::{Requests, card};
use crate::tasks::{TaskServices, Tasks};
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

/// What agents reach over the links, and the cards that ask for one.
fn agents(app: &mut Registry, links: &PeerLinks, env: Need<Env>) {
    let requests = Requests::new(links.clone(), env, app.wants(), app.wants());
    let requests = Arc::new(requests);
    app.command(card::COMMAND, Arc::new(card::Card));
    app.provides::<dyn LinkedEnvironments>(Arc::new(Forward {
        client: Arc::new(Client::new(links.clone())),
        requests: Arc::clone(&requests),
    }));
    let tasks = Tasks::new(TaskServices {
        env: app.needs(),
        environment: app.needs(),
        reads: app.needs(),
        sink: app.needs(),
        dispatcher: app.needs(),
        linked: app.needs(),
    });
    app.provides::<dyn RemoteTasks>(Arc::new(tasks.clone()));
    app.reactor(Arc::new(tasks.clone()));
    app.on_start(Phase::StartWorkers, move |stop| {
        let tasks = tasks.clone();
        tokio::spawn(async move { tasks.start(stop).await });
        async { Ok(()) }
    });
    app.unary("peerLinks.answerRequest", move |request: RpcRequest| {
        let requests = Arc::clone(&requests);
        async move {
            let input = input(&request)?;
            // The code is spent once, so what was begun is finished.
            let work = async move { requests.answer(input).await };
            let done = tokio::spawn(work).await;
            done.map_err(|error| RpcError::Die(error.to_string()))?
        }
    });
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
            transport: Transport::new(|name| std::env::var(name).ok()),
        });
        app.provides(Arc::new(links.clone()));
        methods(app, &links);
        threads(app, &links);
        agents(app, &links, env.clone());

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
        // `mcpModeLimitHeader` and `linkFence`, without which no upstream server
        // links here, are announced by `talia-mcp`, which keeps them.
        app.slot::<EnvironmentCapabilities>().announce(&[
            "peerLinks",
            "peerLinkPairingCodes",
            "linkClientPairing",
            "linkPairingForLink",
            "mcpApprovalCodes",
        ]);
    }
}
