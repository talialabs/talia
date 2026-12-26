//! The person's account in this app: signing in and out, and the token that opens the service.
//!
//! It lives as long as the app and has a thread of its own, so that no window and no machine's
//! connection that goes away takes a renewal with it: the token that renews is good once, and one
//! that was spent and whose successor nobody kept is a lost sign-in.
//!
//! Whoever uses the account holds the number of the sign-in they started under (`turn`). It changes
//! when a person signs out, or somebody signs in, here or in another running app; what comes back
//! late under an old number is dropped.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::runtime::Runtime;
use tokio::sync::{Notify, OnceCell, watch};
use tokio::task::AbortHandle;

use super::proof::Key;
use super::refusal::{Kind, Refusal};
use super::service::Bound;
use super::sign_in::{Asker, Browse, CALLBACK_PORT, Failure, Step, Tokens, Who};
use super::{Place, World};
use crate::store::Store;
use crate::store::connect::Kept;
use crate::transport::Trust;

/// A token this close to its end is renewed first, in milliseconds.
const EARLY: i64 = 5 * 60 * 1000;
/// One this close to its end is not sent any more.
const SPENT: i64 = 5 * 1000;

/// Whether somebody is signed in, for a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// The files are being read.
    Loading,
    Out {
        /// Why, when the person did not ask for it.
        why: Option<String>,
    },
    /// The person is signing in.
    Under(Step),
    In {
        user: Option<String>,
        /// For people to read.
        identity: Option<String>,
    },
}

/// The person's account. Every clone is the same one.
#[derive(Clone)]
pub struct Account(Arc<Inner>);

pub(super) struct Inner {
    store: Store,
    pub(super) asker: Asker,
    /// None once the last clone is gone.
    runtime: Option<Runtime>,
    view: watch::Sender<SignIn>,
    wake: Box<dyn Fn() + Send + Sync>,
    turn: watch::Sender<u64>,
    /// Held while the token is read or renewed: once at a time.
    live: tokio::sync::Mutex<Option<Live>>,
    key: OnceCell<Arc<Key>>,
    /// What the service gave for this device's key, by its scopes.
    pub(super) bound: Mutex<HashMap<&'static str, Bound>>,
    /// Held while the service is asked for one of these: once at a time.
    pub(super) binding: tokio::sync::Mutex<()>,
    attempt: Mutex<Option<Attempt>>,
    attempts: AtomicU64,
    /// What writes a file and must not be cut off.
    jobs: watch::Sender<usize>,
}

/// The tokens in use.
struct Live {
    kept: Kept,
    /// None until they are needed: then the Keychain is asked.
    tokens: Option<Tokens>,
    /// They could not be written yet, so the file has older ones.
    unsaved: bool,
}

impl Live {
    fn unread(kept: Kept) -> Self {
        Self {
            kept,
            tokens: None,
            unsaved: false,
        }
    }
}

/// A sign-in under way.
struct Attempt {
    number: u64,
    task: Option<AbortHandle>,
    elsewhere: Arc<Notify>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // This may be a thread of another runtime, which must not wait.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Counts as a job until it is dropped.
struct Job(Arc<Inner>);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.jobs.send_modify(|jobs| *jobs -= 1);
    }
}

pub(super) fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a file or a Keychain said no with. Neither says what is in it.
fn unkept(error: &io::Error) -> String {
    format!("The sign-in could not be kept on this computer: {error}")
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|error| Err(io::Error::other(error)))
}

fn written(tokens: &Tokens) -> io::Result<String> {
    Ok(talia_json::stringify(&serde_json::to_value(tokens)?))
}

impl Account {
    /// The account of whoever is signed in to this app, or of nobody. `wake` is called from another
    /// thread when there is something new to read.
    ///
    /// # Errors
    /// When the system gives no thread.
    pub fn open(
        store: Store,
        place: Place,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let asker = Asker {
            place,
            trust: Trust::default(),
            world: World::real(),
            port: CALLBACK_PORT,
        };
        Self::start(store, asker, wake)
    }

    /// [`Account::open`] for a test, which has a service of its own on this computer: `port` is
    /// where the browser comes back to, 0 for any.
    ///
    /// # Errors
    /// As [`Account::open`].
    #[cfg(feature = "testing")]
    pub fn open_at(store: Store, place: Place, port: u16) -> io::Result<Self> {
        let asker = Asker {
            place,
            trust: Trust::default(),
            world: World::real(),
            port,
        };
        Self::start(store, asker, || {})
    }

    pub(super) fn start(
        store: Store,
        asker: Asker,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("talia-connect")
            .enable_all()
            .build()?;
        let account = Self(Arc::new(Inner {
            store,
            asker,
            runtime: Some(runtime),
            view: watch::Sender::new(SignIn::Loading),
            wake: Box::new(wake),
            turn: watch::Sender::new(0),
            live: tokio::sync::Mutex::default(),
            key: OnceCell::new(),
            bound: Mutex::default(),
            binding: tokio::sync::Mutex::default(),
            attempt: Mutex::new(None),
            attempts: AtomicU64::new(0),
            jobs: watch::Sender::new(0),
        }));
        account.job(|inner| async move { inner.load().await });
        Ok(account)
    }

    pub(super) fn inner(&self) -> &Arc<Inner> {
        &self.0
    }

    /// Whether somebody is signed in.
    #[must_use]
    pub fn sign_in_state(&self) -> SignIn {
        self.0.view.borrow().clone()
    }

    /// Waits for one that `wanted` says yes to.
    pub async fn reaches(&self, wanted: impl Fn(&SignIn) -> bool) -> SignIn {
        let mut view = self.0.view.subscribe();
        let found = view
            .wait_for(|now| wanted(now))
            .await
            .map(|now| now.clone());
        found.unwrap_or_else(|_| self.sign_in_state())
    }

    /// Runs on the account's own thread, whatever becomes of whoever asked.
    fn job<W: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl FnOnce(Arc<Inner>) -> W,
    ) -> Option<AbortHandle> {
        self.0.jobs.send_modify(|jobs| *jobs += 1);
        let job = Job(Arc::clone(&self.0));
        let work = work(Arc::clone(&self.0));
        let runtime = self.0.runtime.as_ref()?;
        let task = runtime.spawn(async move {
            work.await;
            drop(job);
        });
        Some(task.abort_handle())
    }

    /// Waits until nothing is being read, renewed or forgotten any more, for an app that closes.
    /// False when that takes longer than `patience`. Not for a thread that draws.
    #[must_use]
    pub fn finish(&self, patience: Duration) -> bool {
        let Some(runtime) = &self.0.runtime else {
            return true;
        };
        self.cancel();
        let mut jobs = self.0.jobs.subscribe();
        let (told, hears) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            if jobs.wait_for(|jobs| *jobs == 0).await.is_ok() {
                let _ = told.send(());
            }
        });
        hears.recv_timeout(patience).is_ok()
    }

    /// Begins to sign in, unless somebody is or is about to be. `browse` opens a page in the
    /// browser of this computer and says whether that worked; without one, or when the way back is
    /// taken by another program, the view has a code to type on any device.
    pub fn sign_in(&self, browse: impl Fn(&str) -> bool + Send + Sync + 'static) {
        let mut attempt = lock(&self.0.attempt);
        if attempt.is_some() || !matches!(self.sign_in_state(), SignIn::Out { .. }) {
            return;
        }
        let elsewhere = Arc::new(Notify::new());
        let number = self.0.attempts.fetch_add(1, Ordering::Relaxed);
        *attempt = Some(Attempt {
            number,
            task: None,
            elsewhere: Arc::clone(&elsewhere),
        });
        self.0.show(SignIn::Under(Step::Starting));
        let browse: Browse = Arc::new(browse);
        let task = self.job(|inner| async move {
            let say = |step| {
                // Not over what a cancel has shown since.
                let attempt = lock(&inner.attempt);
                if attempt.is_some() {
                    inner.show(SignIn::Under(step));
                }
            };
            let came = inner.asker.sign_in(browse, &elsewhere, &say).await;
            inner.signed_in(number, came).await;
        });
        // Whoever cancels waits for this lock, so that the task is there to be stopped.
        if let Some(attempt) = &mut *attempt {
            attempt.task = task;
        }
    }

    /// The person signs in on another device: there is a code instead of the browser.
    pub fn sign_in_elsewhere(&self) {
        if let Some(attempt) = &*lock(&self.0.attempt) {
            attempt.elsewhere.notify_one();
        }
    }

    /// Gives up signing in. The port for the way back is free again.
    pub fn cancel(&self) {
        let mut attempt = lock(&self.0.attempt);
        if let Some(attempt) = attempt.take() {
            if let Some(task) = attempt.task {
                task.abort();
            }
            self.0.show(SignIn::Out { why: None });
        }
    }

    /// Signs out: at once for everybody who uses the account, then on the disk. This device's key
    /// stays, as upstream's does; it opens nothing by itself.
    pub fn sign_out(&self) {
        self.cancel();
        let turn = self.0.over(None);
        self.job(|inner| async move { inner.forget(turn).await });
    }
}

impl Inner {
    pub(super) fn show(&self, state: SignIn) {
        let news = self.view.send_if_modified(|now| {
            let news = *now != state;
            if news {
                *now = state;
            }
            news
        });
        if news {
            (self.wake)();
        }
    }

    /// The number of the sign-in that is good now.
    pub(super) fn turn(&self) -> u64 {
        *self.turn.borrow()
    }

    pub(super) fn turns(&self) -> watch::Receiver<u64> {
        self.turn.subscribe()
    }

    /// Whether the sign-in is still the one that was started under.
    pub(super) fn same(&self, turn: u64) -> Result<(), Refusal> {
        if self.turn() == turn {
            Ok(())
        } else {
            Err(Refusal::signed_out())
        }
    }

    /// Ends the sign-in for everybody who uses it. Gives the new number.
    fn over(&self, why: Option<String>) -> u64 {
        self.turn.send_modify(|turn| *turn += 1);
        self.show(SignIn::Out { why });
        self.turn()
    }

    fn shown(kept: &Kept) -> SignIn {
        SignIn::In {
            user: kept.user.clone(),
            identity: kept.identity.clone(),
        }
    }

    /// Reads who is signed in. The Keychain is only asked once the account is used.
    async fn load(&self) {
        let mut live = self.live.lock().await;
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let turn = self.turn();
        let found = blocking(move || {
            let found = store.connect_sign_in(&name)?;
            // What the Keychain did not give up at the last signing out. It may be locked still.
            if found.is_none() && store.folder().exists() {
                let _ = store.hold_connect().and_then(|held| held.clear(&name));
            }
            Ok(found)
        });
        let state = match found.await {
            Ok(Some(kept)) => {
                let state = Self::shown(&kept);
                *live = Some(Live::unread(kept));
                state
            }
            Ok(None) => SignIn::Out { why: None },
            Err(error) => SignIn::Out {
                why: Some(format!("The sign-in could not be read: {error}")),
            },
        };
        // The person may have signed out already, which forgets it next.
        if self.turn() == turn {
            self.show(state);
        }
    }

    async fn forget(&self, turn: u64) {
        let mut live = self.live.lock().await;
        // Somebody has signed in since.
        if self.turn() != turn {
            return;
        }
        *live = None;
        lock(&self.bound).clear();
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let gone = blocking(move || {
            // Nothing is made where nothing was.
            if !store.folder().exists() {
                return Ok(());
            }
            store.hold_connect()?.forget(&name)
        });
        if let Err(error) = gone.await {
            let why = format!("The sign-in could not be removed from this computer: {error}");
            self.show(SignIn::Out { why: Some(why) });
        }
    }

    /// What came of the attempt `number`.
    async fn signed_in(&self, number: u64, came: Result<(Tokens, Who), Failure>) {
        let mut live = self.live.lock().await;
        // From here on it cannot be cancelled: signing out waits for `live`.
        let ours = lock(&self.attempt).take_if(|attempt| attempt.number == number);
        if ours.is_none() {
            return;
        }
        let turn = self.turn();
        let (tokens, who) = match came {
            Ok(came) => came,
            Err(failure) => {
                return self.show(SignIn::Out {
                    why: Some(failure.to_string()),
                });
            }
        };
        let kept = Kept {
            id: self.asker.world.word(16),
            user: who.user,
            identity: who.identity,
        };
        if let Err(error) = self.keep(&kept, &tokens, true).await {
            return self.show(SignIn::Out {
                why: Some(unkept(&error)),
            });
        }
        // Signed out while the Keychain asked: that waits for `live`, and forgets this one too.
        if self.turn() != turn {
            return;
        }
        // What was given to whoever was signed in before is of no use to this one.
        lock(&self.bound).clear();
        let state = Self::shown(&kept);
        *live = Some(Live {
            kept,
            tokens: Some(tokens),
            unsaved: false,
        });
        self.turn.send_modify(|turn| *turn += 1);
        self.show(state);
    }

    /// Writes the tokens. A `new` sign-in that cannot be kept is not left behind in parts.
    async fn keep(&self, kept: &Kept, tokens: &Tokens, new: bool) -> io::Result<()> {
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let (kept, secret) = (kept.clone(), written(tokens)?);
        blocking(move || {
            let held = store.hold_connect()?;
            let done = held.keep(&name, &kept, &secret);
            if done.is_err() && new {
                let _ = held.forget(&name);
            }
            done
        })
        .await
    }

    /// This device's key, made the first time it is needed.
    pub(super) async fn key(&self) -> Result<Arc<Key>, Refusal> {
        let unusable = |why: &dyn std::fmt::Display| {
            let words = format!("This device's key for Talia Connect cannot be used: {why}");
            Refusal::new(Kind::Later, words)
        };
        let key = self.key.get_or_try_init(|| async {
            let (store, name) = (self.store.clone(), self.asker.place.name());
            let kept = blocking(move || {
                store.hold_connect()?.key(&name, || {
                    let made = Key::make().map_err(io::Error::other)?;
                    Ok(URL_SAFE_NO_PAD.encode(made))
                })
            });
            let kept = kept.await.map_err(|error| unusable(&error))?;
            let read = URL_SAFE_NO_PAD.decode(kept).ok();
            let key = read.and_then(|kept| Key::read(&kept).ok());
            let key = key.ok_or_else(|| unusable(&"it is damaged."))?;
            Ok(Arc::new(key))
        });
        key.await.map(Arc::clone)
    }

    /// The account's token, renewed ahead of its end.
    pub(super) async fn token(self: &Arc<Self>, turn: u64) -> Result<String, Refusal> {
        let account = Account(Arc::clone(self));
        let (tell, told) = tokio::sync::oneshot::channel();
        account.job(|inner| async move {
            let _ = tell.send(inner.fresh(turn).await);
        });
        told.await.unwrap_or_else(|_| Err(Refusal::silent()))
    }

    async fn fresh(&self, turn: u64) -> Result<String, Refusal> {
        let mut guard = self.live.lock().await;
        self.same(turn)?;
        let unread = |error: &io::Error| {
            let words = format!("The Talia Connect sign-in could not be read: {error}");
            Refusal::new(Kind::Later, words)
        };
        let is_fresh = |tokens: &Tokens| tokens.expires_at - EARLY > self.asker.world.now();
        let name = self.asker.place.name();

        // Another running app may have signed out, or signed somebody else in.
        let (store, at) = (self.store.clone(), name.clone());
        let kept = blocking(move || store.connect_sign_in(&at)).await;
        let kept = kept.map_err(|error| unread(&error))?;
        let live = match (guard.as_mut(), kept) {
            (Some(live), Some(kept)) if live.kept.id == kept.id => live,
            (_, now) => return Err(self.changed(turn, &mut guard, now.as_ref(), None)),
        };
        if let Some(tokens) = live.tokens.as_ref().filter(|tokens| is_fresh(tokens)) {
            let access = tokens.access.clone();
            if live.unsaved {
                live.unsaved = self.keep(&live.kept, tokens, false).await.is_err();
            }
            return Ok(access);
        }

        // The other app renews the same one, and a renewing token is good once: whoever comes
        // second reads what the first one got.
        let (store, at) = (self.store.clone(), name.clone());
        let read = blocking(move || {
            let held = store.hold_connect()?;
            let read = held.tokens(&at)?;
            Ok((held, read))
        });
        let (held, read) = read.await.map_err(|error| unread(&error))?;
        if !live.unsaved {
            live.tokens = match read {
                Some((kept, _)) if kept.id != live.kept.id => {
                    return Err(self.changed(turn, &mut guard, Some(&kept), None));
                }
                Some((_, secret)) => serde_json::from_str(&secret).ok(),
                None => None,
            };
        }
        let Some(tokens) = &live.tokens else {
            let _ = blocking(move || held.forget(&name)).await;
            let why = "Your Talia Connect sign-in is not on this computer any more. Sign in again.";
            return Err(self.changed(turn, &mut guard, None, Some(why.to_owned())));
        };
        if is_fresh(tokens) {
            return Ok(tokens.access.clone());
        }
        match self.asker.renew(tokens).await {
            Ok(next) => {
                let access = next.access.clone();
                let (kept, secret) = (live.kept.clone(), written(&next));
                live.tokens = Some(next);
                let done = blocking(move || held.keep(&name, &kept, &secret?)).await;
                // It is good in memory, and written at the next use.
                live.unsaved = done.is_err();
                // Whoever signed out meanwhile waits to forget it.
                self.same(turn).map(|()| access)
            }
            Err(ended @ Failure::Ended) => {
                let _ = blocking(move || held.forget(&name)).await;
                Err(self.changed(turn, &mut guard, None, Some(ended.to_string())))
            }
            // Good for a few minutes more.
            Err(_) if tokens.expires_at - SPENT > self.asker.world.now() => {
                Ok(tokens.access.clone())
            }
            Err(failure) => Err(Refusal::new(Kind::Later, failure.to_string())),
        }
    }

    /// The sign-in that was good is not any more, and the person did not sign out here: `now` is
    /// signed in instead, or nobody.
    fn changed(
        &self,
        turn: u64,
        live: &mut Option<Live>,
        now: Option<&Kept>,
        why: Option<String>,
    ) -> Refusal {
        // Else the person signed out in the meantime, which forgets whatever is there.
        if self.turn() == turn {
            *live = now.map(|kept| Live::unread(kept.clone()));
            lock(&self.bound).clear();
            self.turn.send_modify(|turn| *turn += 1);
            self.show(now.map_or(SignIn::Out { why }, Self::shown));
        }
        Refusal::signed_out()
    }
}
