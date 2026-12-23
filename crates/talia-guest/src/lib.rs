//! Guest links: one browser that has no session here reads one thread and
//! proposes messages, which the owner sends or dismisses
//! (`apps/server/src/guest`). The link lives on the address the public tunnel
//! serves, for a day, and only while "Guest links" is switched on.
//!
//! What a guest may see and do is decided in [`service`]; what a share may
//! become in `talia_rules`' guest rules; which bytes a guest may send in
//! [`uploads`] and how much at once in [`limits`]; which pictures of this machine they may load in [`images`].

mod credentials;
mod http;
mod images;
mod limits;
mod refusal;
mod service;
mod uploads;

use std::sync::Arc;

use talia_app::{Feature, PublicHost, Registry, RpcRequest, ServerOptions};
use talia_kernel::{
    AttachmentTexts, Dispatcher, Env, EventSink, ProviderSnapshots, Reads, SettingsReader,
};
use talia_model::ThreadId;
use talia_prims::{Random, SystemRandom};
use talia_store::Store;
use talia_thread_stream::shared::SharedThreads;

use crate::credentials::Credentials;
use crate::images::SentReplies;
use crate::limits::Limits;
use crate::service::Shares;

pub struct GuestFeature {
    /// For the ids of shares and the key that signs their links.
    random: Arc<dyn Random>,
}

impl Default for GuestFeature {
    fn default() -> Self {
        Self::with(Arc::new(SystemRandom))
    }
}

impl GuestFeature {
    /// With made-up chance, for tests.
    #[must_use]
    pub fn with(random: Arc<dyn Random>) -> Self {
        Self { random }
    }
}

impl Feature for GuestFeature {
    fn name(&self) -> &'static str {
        "guest"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let shares = Arc::new(Shares {
            credentials: Credentials::new(options.clone(), self.random.clone()),
            options,
            env: app.needs::<Env>(),
            settings: app.needs::<dyn SettingsReader>(),
            public: app.needs::<dyn PublicHost>(),
            reads: app.needs::<dyn Reads>(),
            store: app.needs::<Store>(),
            sink: app.needs::<dyn EventSink>(),
            dispatcher: app.needs::<dyn Dispatcher>(),
            threads: app.needs::<SharedThreads>(),
            texts: app.needs::<dyn AttachmentTexts>(),
            providers: app.wants::<dyn ProviderSnapshots>(),
            random: self.random.clone(),
            sent: SentReplies::default(),
            limits: Limits::default(),
        });
        http::register(app, &shares);
        app.unary("guestShare.create", move |request: RpcRequest| {
            let shares = Arc::clone(&shares);
            async move {
                let thread_id =
                    serde_json::from_value::<ThreadId>(request.payload["threadId"].clone());
                shares.create(&thread_id.map_err(service::died)?).await
            }
        });
    }
}
