//! What the server itself offers the features: its options, the database, time
//! and chance, and the names of all methods.

use std::sync::Arc;

use talia_app::{Desktop, DevWeb, Feature, HomeDoor, MethodKind, Registry, ServerOptions};
use talia_contracts::{ADDED_METHODS, METHODS};
use talia_kernel::Env;
use talia_store::Store;

pub struct Core {
    pub options: Arc<ServerOptions>,
    pub dev: Option<Arc<DevWeb>>,
    pub desktop: Option<Arc<Desktop>>,
    pub store: Store,
    pub env: Env,
    pub home: Arc<dyn HomeDoor>,
}

impl Feature for Core {
    fn name(&self) -> &'static str {
        "server"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::clone(&self.options));
        if let Some(dev) = &self.dev {
            app.provides(Arc::clone(dev));
        }
        if let Some(desktop) = &self.desktop {
            app.provides(Arc::clone(desktop));
        }
        app.provides(Arc::new(self.store.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides(Arc::clone(&self.home));
        app.known_methods(METHODS.iter().chain(ADDED_METHODS).map(|method| {
            let kind = if method.stream {
                MethodKind::Stream
            } else {
                MethodKind::Unary
            };
            (method.method.to_owned(), kind)
        }));
    }
}
