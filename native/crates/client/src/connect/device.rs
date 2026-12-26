//! This device's key, for whoever signs with it: the account, and the servers that were paired by
//! their address. It is made the first time it is needed, is the same one for every service, and
//! stays when a sign-in ends.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::sync::OnceCell;

use super::proof::Key;
use super::refusal::{Kind, Refusal};
use super::{Place, World};
use crate::connection::WayOut;
use crate::failure::{Failure, Hop, Stop};
use crate::keys::Unopened;
use crate::store::Store;
use crate::store::connect::Trouble;

/// How long another running app may have the files to itself: longer than a renewal takes.
pub(super) const TURN: Duration = Duration::from_secs(20);

/// Every clone is the same one.
#[derive(Clone)]
pub struct DeviceKey(Arc<Of>);

struct Of {
    store: Store,
    /// The service in use: an app from before had a key for each, and its is the one to take over.
    place: String,
    world: World,
    key: OnceCell<Arc<Key>>,
}

/// It says nothing of the key.
impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceKey(..)")
    }
}

fn damaged() -> Trouble {
    Trouble::Io(io::Error::other("it is damaged."))
}

/// There is none, and none is made.
fn none() -> io::Error {
    io::ErrorKind::NotFound.into()
}

impl DeviceKey {
    pub(crate) fn new(store: Store, place: &Place, world: World) -> Self {
        Self(Arc::new(Of {
            store,
            place: place.name(),
            world,
            key: OnceCell::new(),
        }))
    }

    pub(super) fn world(&self) -> &World {
        &self.0.world
    }

    /// The key, made the first time it is needed.
    pub(super) async fn key(&self) -> Result<Arc<Key>, Refusal> {
        let made = || {
            let made = Key::make().map_err(io::Error::other)?;
            Ok(URL_SAFE_NO_PAD.encode(made))
        };
        let key = self.read(made).await;
        key.map_err(|error| Refusal::new(Kind::Later, unusable(&error)))
    }

    /// The key that something was bound to before. Another one would not open it.
    pub(super) async fn known_key(&self) -> Result<Arc<Key>, Unopened> {
        let key = self.read(|| Err(none())).await;
        let here = |words| Failure::new(words, Stop::at(Hop::Device));
        key.map_err(|error| match &error {
            Trouble::Busy => Unopened::Failed(here(unusable(&error))),
            Trouble::Io(why) if why.kind() == io::ErrorKind::NotFound => Unopened::Blocked(
                here("This device's key is not there any more. Pair this server again.".to_owned()),
                WayOut::Pair,
            ),
            // It may give it when it is asked again, which the person decides.
            Trouble::Io(_) => Unopened::Blocked(here(unusable(&error)), WayOut::None),
            Trouble::Elsewhere | Trouble::Damaged => {
                Unopened::Blocked(here(unusable(&error)), WayOut::Pair)
            }
        })
    }

    async fn read(
        &self,
        make: impl FnOnce() -> io::Result<String> + Send + 'static,
    ) -> Result<Arc<Key>, Trouble> {
        let key = self.0.key.get_or_try_init(|| async {
            let of = Arc::clone(&self.0);
            let kept = tokio::task::spawn_blocking(move || {
                of.store.hold_connect(TURN)?.key(&of.place, make)
            });
            let kept = kept.await.map_err(io::Error::other)??;
            let kept = URL_SAFE_NO_PAD.decode(kept).map_err(|_| damaged())?;
            Ok(Arc::new(Key::read(&kept).map_err(|_| damaged())?))
        });
        key.await.map(Arc::clone)
    }
}

fn unusable(why: &Trouble) -> String {
    format!("This device's key for Talia Connect cannot be used: {why}")
}
