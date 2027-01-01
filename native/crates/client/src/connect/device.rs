//! This device's key, for whoever signs with it: the account, and the servers that were paired by
//! their address. It is made the first time it is needed, is the same one for every service, and
//! stays when a sign-in ends. Only a sign-in that was ended from another device takes it along:
//! nothing takes this key any more, and the next sign-in makes another.

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::sync::OwnedMutexGuard;

use super::account::lock;
use super::proof::Key;
use super::reads::{Entry, Reads, Wish};
use super::refusal::{Kind, Refusal};
use super::{Place, World};
use crate::connection::WayOut;
use crate::failure::{Failure, Hop, Stop};
use crate::keys::Unopened;
use crate::store::Store;
use crate::store::connect::Trouble;

/// How long another running app may have the files to itself: longer than a renewal takes.
pub(super) const TURN: Duration = Duration::from_secs(20);
/// The same for somebody who has pressed "Sign in" and waits for their browser.
const SOON: Duration = Duration::from_secs(1);

/// Every clone is the same one.
#[derive(Clone)]
pub struct DeviceKey(Arc<Of>);

struct Of {
    store: Store,
    /// The service in use: an app from before had a key for each, and its is the one to take over.
    place: String,
    world: World,
    known: Mutex<Known>,
    /// One reads at a time. Held until the read is over, also when nobody waits for it any more.
    reading: Arc<tokio::sync::Mutex<()>>,
    reads: Reads,
}

/// The key as it was read last.
#[derive(Default)]
struct Known {
    key: Option<Arc<Key>>,
    /// Another running app may have made another since: it is read again before it is used.
    stale: bool,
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

fn made() -> io::Result<String> {
    let made = Key::make().map_err(io::Error::other)?;
    Ok(URL_SAFE_NO_PAD.encode(made))
}

/// There is none, and none is made.
fn none() -> io::Error {
    io::ErrorKind::NotFound.into()
}

fn is_none(why: &io::Error) -> bool {
    why.kind() == io::ErrorKind::NotFound
}

impl DeviceKey {
    pub(crate) fn new(store: Store, place: &Place, world: World) -> Self {
        Self(Arc::new(Of {
            store,
            place: place.name(),
            world,
            known: Mutex::default(),
            reading: Arc::default(),
            reads: Reads::default(),
        }))
    }

    /// What the Keychain is asked, for this key and for the account.
    pub(super) fn reads(&self) -> &Reads {
        &self.0.reads
    }

    /// Whether the Keychain did not give the key when it was last asked. See
    /// [`super::Machine::waits_for_a_press`].
    pub(crate) fn waits_for_a_press(&self) -> bool {
        self.reads().is_refused(Entry::Key)
    }

    /// See [`super::Machine::is_keychain_asked`].
    pub(crate) fn is_keychain_asked(&self) -> bool {
        self.reads().is_open()
    }

    /// The Keychain may be asked once more.
    pub(crate) fn hears_press(&self) {
        self.reads().forget();
    }

    pub(super) fn world(&self) -> &World {
        &self.0.world
    }

    /// The key, made the first time it is needed.
    pub(super) async fn key(&self) -> Result<Arc<Key>, Refusal> {
        let key = self.read(made).await;
        key.map_err(|error| Refusal::new(Kind::Later, unusable(&error)))
    }

    /// What the account service calls this device by. For tests with a real server.
    ///
    /// # Errors
    /// When the key cannot be read or made.
    #[cfg(feature = "testing")]
    pub async fn thumbprint(&self) -> Result<String, Refusal> {
        Ok(self.key().await?.thumbprint().to_owned())
    }

    /// The key to name in a sign-in, whose browser does not wait for long: while something else has
    /// the files, it is the one that was known before. None where none is known. Only the wait for
    /// the files is short: a question of the Keychain that this read asks has its time.
    pub(super) async fn key_soon(&self) -> Option<Arc<Key>> {
        self.read_again();
        let (_waits, wish) = self.reads().wish();
        let reading = Arc::clone(&self.0.reading).lock_owned();
        let read = match tokio::time::timeout(SOON, reading).await {
            Ok(one) => self.take(one, wish, SOON, made).await.ok(),
            Err(_) => None,
        };
        read.or_else(|| lock(&self.0.known).key.clone())
    }

    /// The key that something was bound to before. Another one would not open it.
    pub(crate) async fn known_key(&self) -> Result<Arc<Key>, Unopened> {
        let key = self.read(|| Err(none())).await;
        let here = |words| Failure::new(words, Stop::at(Hop::Device));
        key.map_err(|error| match &error {
            Trouble::Busy => Unopened::Failed(here(unusable(&error))),
            Trouble::Io(why) | Trouble::Keychain(why) if is_none(why) => Unopened::Blocked(
                here("This device's key is not there any more. Pair this server again.".to_owned()),
                WayOut::Pair,
            ),
            // It may give it when it is asked again, which the person decides.
            Trouble::Io(_) | Trouble::Keychain(_) => {
                Unopened::Blocked(here(unusable(&error)), WayOut::None)
            }
            Trouble::Elsewhere | Trouble::Damaged => {
                Unopened::Blocked(here(unusable(&error)), WayOut::Pair)
            }
        })
    }

    async fn read(
        &self,
        make: impl FnOnce() -> io::Result<String> + Send + 'static,
    ) -> Result<Arc<Key>, Trouble> {
        let (_waits, wish) = self.reads().wish();
        let one = Arc::clone(&self.0.reading).lock_owned().await;
        let known = {
            let known = lock(&self.0.known);
            known.key.clone().filter(|_| !known.stale)
        };
        match known {
            Some(key) => Ok(key),
            None => self.take(one, wish, TURN, make).await,
        }
    }

    /// Reads it from the files, and waits `patience` for whoever else has them. `one`: of
    /// [`Of::reading`].
    async fn take(
        &self,
        one: OwnedMutexGuard<()>,
        wish: Wish,
        patience: Duration,
        make: impl FnOnce() -> io::Result<String> + Send + 'static,
    ) -> Result<Arc<Key>, Trouble> {
        let of = Arc::clone(&self.0);
        let kept = tokio::task::spawn_blocking(move || {
            let _one = one;
            let held = of.store.hold_connect(patience)?;
            let read = || held.key(&of.place, make);
            let kept = of.reads.read_for(&wish, &of.store, Entry::Key, read)?;
            let key = Arc::new(opened(&kept)?);
            // Here, as the person may have been asked for it longer than anybody waits.
            *lock(&of.known) = Known {
                key: Some(Arc::clone(&key)),
                stale: false,
            };
            Ok(key)
        });
        kept.await.map_err(io::Error::other)?
    }

    /// The key is read again at its next use: another running app may have made another.
    pub(super) fn read_again(&self) {
        lock(&self.0.known).stale = true;
    }

    /// Forgets the key that is called `thumbprint`. False when there is another one instead, which
    /// stays: another running app has made it since.
    pub(super) async fn forget(&self, thumbprint: &str) -> Result<bool, Trouble> {
        let _one = self.0.reading.lock().await;
        *lock(&self.0.known) = Known::default();
        let (of, refused) = (Arc::clone(&self.0), thumbprint.to_owned());
        let gone = tokio::task::spawn_blocking(move || -> Result<bool, Trouble> {
            let held = of.store.hold_connect(TURN)?;
            let kept = match held.key(&of.place, || Err(none())) {
                Err(Trouble::Io(why) | Trouble::Keychain(why)) if is_none(&why) => return Ok(true),
                kept => kept?,
            };
            let same = opened(&kept)?.thumbprint() == refused;
            if same {
                held.forget_key(&of.place, &kept)?;
            }
            Ok(same)
        });
        gone.await.map_err(io::Error::other)?
    }
}

/// The key as it is kept.
fn opened(kept: &str) -> Result<Key, Trouble> {
    let kept = URL_SAFE_NO_PAD.decode(kept).map_err(|_| damaged())?;
    Key::read(&kept).map_err(|_| damaged())
}

fn unusable(why: &Trouble) -> String {
    format!("This device's key for Talia Connect cannot be used: {why}")
}
