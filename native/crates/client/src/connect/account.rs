//! The person's account in this app: signing in and out, and the token that opens the service.
//!
//! It lives as long as the app and has a thread of its own, so that no window and no machine's
//! connection that goes away takes a renewal with it: the token that renews is good once, and one
//! that was spent and whose successor nobody kept is a lost sign-in.
//!
//! Whoever uses the account holds the number of the sign-in they started under (`turn`). It changes
//! when a person signs out, or somebody signs in, here or in another running app; what comes back
//! late under an old number is dropped.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::runtime::Runtime;
use tokio::sync::{OnceCell, watch};
use tokio::task::AbortHandle;

use super::computer::Computer;
use super::device::{DeviceKey, TURN};
use super::proof::Key;
use super::refusal::{Kind, Refusal, Shut};
use super::service::Bound;
use super::sign_in::{Asker, Browse, CALLBACK_PORTS, Failure, Step, Tokens, Who};
use super::{Place, World, outage, requests, roster};
use crate::store::Store;
use crate::store::connect::{Kept, Trouble};
use crate::transport::Trust;

/// A token this close to its end is renewed first, in milliseconds.
const EARLY: i64 = 5 * 60 * 1000;
/// One this close to its end is not sent any more.
const SPENT: i64 = 5 * 1000;
/// A token that the service turned down before its end is renewed at once, but not again within
/// this: then its end was not the reason.
const FORCED: i64 = 10 * 60 * 1000;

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
        /// Another one for each sign-in, and no secret.
        id: String,
        user: Option<String>,
        /// For people to read.
        identity: Option<String>,
    },
}

/// The person's account. Every clone is the same one.
#[derive(Clone)]
pub struct Account(Arc<Inner>);

pub(super) struct Inner {
    pub(super) store: Store,
    pub(super) asker: Asker,
    /// None once the last clone is gone.
    runtime: Option<Runtime>,
    view: watch::Sender<SignIn>,
    pub(super) wake: Box<dyn Fn() + Send + Sync>,
    pub(super) roster: Mutex<roster::Kept>,
    pub(super) requests: Mutex<requests::Kept>,
    pub(super) outage: outage::Outage,
    /// The files could not be read, so nobody knows whether somebody is signed in.
    unread: AtomicBool,
    /// The sign-in in which the Keychain did not give what opens the account.
    keychain_refused: Mutex<Option<u64>>,
    turn: watch::Sender<u64>,
    /// Held while the token is read or renewed: once at a time.
    live: tokio::sync::Mutex<Option<Live>>,
    pub(super) device: DeviceKey,
    /// What the service gave for this device's key, by its scopes.
    pub(super) bound: Mutex<HashMap<&'static str, Bound>>,
    /// What the browser brought back of the last sign-in, until the service was shown it: that the
    /// person signed this device's key in. Good once and for some minutes, so it is not kept.
    pub(super) app_code: Mutex<Option<String>>,
    /// What this computer is called.
    computer: OnceCell<Computer>,
    /// Held while the service is asked for one of these: once at a time.
    pub(super) binding: tokio::sync::Mutex<()>,
    attempt: Mutex<Option<Attempt>>,
    /// The browser has come back, and nobody has asked for that yet.
    came_back: AtomicBool,
    attempts: AtomicU64,
    /// The machines that are being linked or unlinked.
    pub(super) switching: Mutex<HashSet<String>>,
    /// What writes a file and must not be cut off.
    jobs: watch::Sender<usize>,
    /// What an app that closes waits for only as long as it has time.
    asides: watch::Sender<usize>,
}

/// The tokens in use.
struct Live {
    kept: Kept,
    /// None until they are needed: then the Keychain is asked.
    tokens: Option<Tokens>,
    /// They could not be written yet, so the file has older ones.
    unsaved: bool,
    /// When one was renewed because the service did not take it.
    forced_at: Option<i64>,
}

impl Live {
    fn unread(kept: Kept) -> Self {
        Self {
            kept,
            tokens: None,
            unsaved: false,
            forced_at: None,
        }
    }
}

/// A sign-in under way.
struct Attempt {
    number: u64,
    task: Option<AbortHandle>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // This may be a thread of another runtime, which must not wait.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Counts as one of them until it is dropped.
struct Job(Arc<Inner>, fn(&Inner) -> &watch::Sender<usize>);

impl Job {
    fn new(inner: &Arc<Inner>, among: fn(&Inner) -> &watch::Sender<usize>) -> Self {
        among(inner).send_modify(|jobs| *jobs += 1);
        Self(Arc::clone(inner), among)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        (self.1)(&self.0).send_modify(|jobs| *jobs -= 1);
    }
}

pub(super) fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Trouble> + Send + 'static,
) -> Result<T, Trouble> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|error| Err(io::Error::other(error).into()))
}

/// Waits until the files were read at the start.
pub(super) async fn account_read(inner: &Inner) {
    let mut view = inner.view.subscribe();
    let _ = view.wait_for(|now| *now != SignIn::Loading).await;
}

fn written(tokens: &Tokens) -> io::Result<String> {
    Ok(talia_json::stringify(&serde_json::to_value(tokens)?))
}

impl Account {
    /// This device, whoever is signed in.
    #[must_use]
    pub fn device_key(&self) -> DeviceKey {
        self.0.device.clone()
    }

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
            ports: CALLBACK_PORTS.to_vec(),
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
            ports: vec![port],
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
        let device = DeviceKey::new(store.clone(), &asker.place, asker.world.clone());
        let account = Self(Arc::new(Inner {
            store,
            asker,
            runtime: Some(runtime),
            view: watch::Sender::new(SignIn::Loading),
            wake: Box::new(wake),
            roster: Mutex::default(),
            requests: Mutex::default(),
            outage: outage::Outage::default(),
            unread: AtomicBool::new(false),
            keychain_refused: Mutex::default(),
            turn: watch::Sender::new(0),
            live: tokio::sync::Mutex::default(),
            device,
            bound: Mutex::default(),
            app_code: Mutex::default(),
            computer: OnceCell::new(),
            binding: tokio::sync::Mutex::default(),
            attempt: Mutex::new(None),
            came_back: AtomicBool::new(false),
            attempts: AtomicU64::new(0),
            switching: Mutex::default(),
            jobs: watch::Sender::new(0),
            asides: watch::Sender::new(0),
        }));
        account.job(|inner| async move { inner.load().await });
        Ok(account)
    }

    pub(super) fn inner(&self) -> &Arc<Inner> {
        &self.0
    }

    /// Which service this is the account of, as the store tells them apart. No secret.
    #[must_use]
    pub fn place(&self) -> String {
        self.0.asker.place.name()
    }

    /// Whether somebody is signed in.
    #[must_use]
    pub fn sign_in_state(&self) -> SignIn {
        self.0.view.borrow().clone()
    }

    /// Whether it is known that nobody is signed in, and not only that the files cannot be read.
    #[must_use]
    pub fn is_out(&self) -> bool {
        !self.0.is_unread() && matches!(self.sign_in_state(), SignIn::Out { .. })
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
        self.run(|inner| &inner.jobs, work)
    }

    /// The same for what takes longer than an app that closes can wait: it is cut off then.
    pub(super) fn aside<W: Future<Output = ()> + Send + 'static>(
        &self,
        work: impl FnOnce(Arc<Inner>) -> W,
    ) {
        self.run(|inner| &inner.asides, work);
    }

    fn run<W: Future<Output = ()> + Send + 'static>(
        &self,
        among: fn(&Inner) -> &watch::Sender<usize>,
        work: impl FnOnce(Arc<Inner>) -> W,
    ) -> Option<AbortHandle> {
        let job = Job::new(&self.0, among);
        let work = work(Arc::clone(&self.0));
        let runtime = self.0.runtime.as_ref()?;
        let task = runtime.spawn(async move {
            work.await;
            drop(job);
        });
        Some(task.abort_handle())
    }

    /// Runs on the account's own thread. An app that closes does not wait for it.
    pub(super) fn beside(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.0.spawns(work);
    }

    /// Waits until nothing is being read, renewed or forgotten any more, for an app that closes.
    /// False when that takes longer than `patience`, or when what was renewed is not on the disk:
    /// then the next start may have to ask for a sign-in. Not for a thread that draws.
    #[must_use]
    pub fn finish(&self, patience: Duration) -> bool {
        let Some(runtime) = &self.0.runtime else {
            return true;
        };
        self.cancel();
        let inner = Arc::clone(&self.0);
        let (told, hears) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = inner.jobs.subscribe().wait_for(|jobs| *jobs == 0).await;
            let _ = told.send(inner.save().await);
            let _ = inner.asides.subscribe().wait_for(|jobs| *jobs == 0).await;
            let _ = told.send(true);
        });
        let since = Instant::now();
        let kept = hears.recv_timeout(patience).unwrap_or(false);
        if kept {
            // The service hears of a sign-out if it is in reach; what it says changes nothing. A
            // machine that is being linked gets there if it is nearly done.
            let _ = hears.recv_timeout(patience.saturating_sub(since.elapsed()));
        }
        kept
    }

    /// Begins to sign in, unless somebody is or is about to be. `browse` opens a page in the
    /// browser of this computer and says whether that worked: if not, the view says so, and the
    /// person opens the address it has.
    pub fn sign_in(&self, browse: impl Fn(&str) -> bool + Send + Sync + 'static) {
        self.begin(false, browse);
    }

    /// The same for somebody who wants another account than the one that their browser is signed in
    /// to: the page waits and lets them choose. One from before it could sends them on as ever.
    pub fn sign_in_as_another(&self, browse: impl Fn(&str) -> bool + Send + Sync + 'static) {
        self.begin(true, browse);
    }

    fn begin(&self, another: bool, browse: impl Fn(&str) -> bool + Send + Sync + 'static) {
        let mut attempt = lock(&self.0.attempt);
        if attempt.is_some() || !matches!(self.sign_in_state(), SignIn::Out { .. }) {
            return;
        }
        let number = self.0.attempts.fetch_add(1, Ordering::Relaxed);
        *attempt = Some(Attempt { number, task: None });
        self.0.came_back.store(false, Ordering::SeqCst);
        self.0.show(SignIn::Under(Step::Starting));
        let browse: Browse = Arc::new(browse);
        let task = self.job(|inner| async move {
            let say = |step| {
                // Not over what a cancel has shown since.
                let attempt = lock(&inner.attempt);
                if attempt.is_some() {
                    if step == Step::Finishing {
                        inner.came_back.store(true, Ordering::SeqCst);
                    }
                    inner.show(SignIn::Under(step));
                }
            };
            let (store, name) = (inner.store.clone(), inner.asker.place.name());
            let came = match blocking(move || store.connect_usable(&name)).await {
                Ok(()) => {
                    // Without one the person is signed in all the same, and hears later why no
                    // machine opens.
                    let key = inner.device.key_soon().await;
                    let key = key.as_ref().map(|key| key.thumbprint());
                    inner.asker.sign_in(another, key, browse, &say).await
                }
                Err(trouble) => Err(trouble.into()),
            };
            inner.signed_in(number, came).await;
        });
        // Whoever cancels waits for this lock, so that the task is there to be stopped.
        if let Some(attempt) = &mut *attempt {
            attempt.task = task;
        }
    }

    /// Whether the browser has come back with an answer, a yes or a no, since this was last asked:
    /// the person has nothing more to do there. Not when nobody answered in time.
    #[must_use]
    pub fn takes_return(&self) -> bool {
        self.0.came_back.swap(false, Ordering::SeqCst)
    }

    /// Where the machines of the account are in any browser: an address without anything secret.
    #[must_use]
    pub fn page_address(&self) -> &str {
        &self.0.asker.place.page
    }

    /// Where the person manages the account itself, in the browser.
    #[must_use]
    pub fn manage_address(&self) -> String {
        self.0.asker.place.manage()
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

    /// Signs out: at once for everybody who uses the account, then on the disk, and then the
    /// service is told, if it can be. This device's key stays, as upstream's does; it opens nothing
    /// by itself.
    pub fn sign_out(&self) {
        self.cancel();
        let out = SignIn::Out { why: None };
        let Some(turn) = self.0.moves(None, out) else {
            return;
        };
        self.job(|inner| async move { inner.forget(turn).await });
    }
}

impl Inner {
    /// Whether the files could not be read, so that nobody knows who is signed in.
    pub(super) fn is_unread(&self) -> bool {
        self.unread.load(Ordering::SeqCst)
    }

    /// [`Account::job`], for whoever has no account at hand.
    pub(super) fn runs(self: &Arc<Self>, work: impl Future<Output = ()> + Send + 'static) {
        Account(Arc::clone(self)).job(|_| work);
    }

    /// [`Account::beside`], for whoever has no account at hand. `work` does not hold this one.
    pub(super) fn spawns(
        &self,
        work: impl Future<Output = ()> + Send + 'static,
    ) -> Option<AbortHandle> {
        let runtime = self.runtime.as_ref()?;
        Some(runtime.spawn(work).abort_handle())
    }

    pub(super) fn shown_now(&self) -> SignIn {
        self.view.borrow().clone()
    }

    fn put(&self, state: SignIn) -> bool {
        self.view.send_if_modified(|now| {
            let news = *now != state;
            if news {
                *now = state;
            }
            news
        })
    }

    pub(super) fn show(&self, state: SignIn) {
        if self.put(state) {
            (self.wake)();
        }
    }

    /// [`Inner::show`], unless somebody has signed in or out since `turn`.
    fn show_under(&self, turn: u64, state: SignIn) {
        if self.during(turn, || self.put(state)) {
            (self.wake)();
        }
    }

    /// Ends the sign-in for everybody who uses it, and shows what is there instead, in one step:
    /// whoever else does so comes before or after. With `from` only if that is still the number.
    /// Gives the new one.
    fn moves(&self, from: Option<u64>, state: SignIn) -> Option<u64> {
        let mut next = None;
        self.turn.send_if_modified(|turn| {
            if from.is_some_and(|from| from != *turn) {
                return false;
            }
            *turn += 1;
            next = Some(*turn);
            // Before anybody sees the new state, and may ask for the new list.
            self.unread.store(false, Ordering::SeqCst);
            *lock(&self.roster) = roster::Kept::default();
            *lock(&self.requests) = requests::Kept::default();
            self.outage.signed_out();
            self.put(state);
            true
        });
        if next.is_some() {
            (self.wake)();
        }
        next
    }

    /// Does something while `turn` is the number, which cannot change meanwhile. `work` must not ask
    /// for the number.
    pub(super) fn during(&self, turn: u64, work: impl FnOnce() -> bool) -> bool {
        let now = self.turn.borrow();
        *now == turn && work()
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

    fn shown(kept: &Kept) -> SignIn {
        SignIn::In {
            id: kept.id.clone(),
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
            // Another running app may have the files now: then at another start.
            if found.is_none() && store.folder().exists() {
                let _ = { store.hold_connect(Duration::ZERO) }.and_then(|held| held.clear(&name));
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
            Err(error) => {
                self.unread.store(true, Ordering::SeqCst);
                SignIn::Out {
                    why: Some(format!("The sign-in could not be read: {error}")),
                }
            }
        };
        // The person may have signed out already, which forgets it next.
        self.show_under(turn, state);
    }

    async fn forget(self: &Arc<Self>, turn: u64) {
        let mut guard = self.live.lock().await;
        // Somebody has signed in since.
        if self.turn() != turn {
            return;
        }
        let live = guard.take();
        self.empties();
        let (secret, gone) = loop {
            let (store, name) = (self.store.clone(), self.asker.place.name());
            let gone = blocking(move || {
                // Nothing is made where nothing was.
                if !store.folder().exists() {
                    return Ok((None, Ok(())));
                }
                let held = store.hold_connect(TURN)?;
                let secret = held.tokens(&name).ok().flatten();
                // What was read is told to the service also when it could not be removed.
                Ok((secret.map(|(_, secret)| secret), held.forget(&name)))
            });
            match gone.await {
                // A sign-out is not given up because another app has a question open.
                Err(Trouble::Busy) => {}
                Err(trouble) => break (None, Err(trouble)),
                Ok(gone) => break gone,
            }
        };
        drop(guard);
        if let Err(error) = gone {
            let why = format!("The sign-in could not be removed from this computer: {error}");
            // One that has begun since would cover this up.
            let attempt = lock(&self.attempt).take();
            if let Some(task) = attempt.and_then(|attempt| attempt.task) {
                task.abort();
            }
            self.show_under(turn, SignIn::Out { why: Some(why) });
        }
        let kept: Option<Tokens> = secret.and_then(|secret| serde_json::from_str(&secret).ok());
        // Those in the file may be another app's newer ones, unless ours never got there.
        let ours = live.filter(|live| live.unsaved || kept.is_none());
        if let Some(tokens) = ours.and_then(|live| live.tokens).or(kept) {
            self.revoke(tokens);
        }
    }

    /// Tells the service that these are over, beside everything else: nobody waits for it.
    fn revoke(self: &Arc<Self>, tokens: Tokens) {
        let aside = Job::new(self, |inner| &inner.asides);
        if let Some(runtime) = &self.runtime {
            runtime.spawn(async move {
                aside.0.asker.revoke(&tokens.refresh).await;
                drop(aside);
            });
        }
    }

    /// What came of the attempt `number`.
    async fn signed_in(
        self: &Arc<Self>,
        number: u64,
        came: Result<(Tokens, Who, Option<String>), Failure>,
    ) {
        let mut live = self.live.lock().await;
        // Read first: whoever signs out from here on is seen below, and before it ends the attempt.
        let turn = self.turn();
        // From here on it cannot be cancelled: signing out waits for `live`.
        let ours = lock(&self.attempt).take_if(|attempt| attempt.number == number);
        if ours.is_none() {
            // The person gave up at the last moment.
            if let Ok((tokens, ..)) = came {
                self.revoke(tokens);
            }
            return;
        }
        let out = |failure: Failure| SignIn::Out {
            why: Some(failure.to_string()),
        };
        let (tokens, who, app_code) = match came {
            Ok(came) => came,
            Err(failure) => return self.show_under(turn, out(failure)),
        };
        let kept = Kept {
            id: self.asker.world.word(16),
            user: who.user,
            identity: who.identity,
        };
        if let Err(trouble) = self.keep(&kept, &tokens, true).await {
            self.show_under(turn, out(trouble.into()));
            return self.revoke(tokens);
        }
        // What was given to whoever was signed in before is of no use to this one.
        self.empties();
        *lock(&self.app_code) = app_code;
        // Signed out while the Keychain asked: that waits for `live`, and forgets this one too.
        if self.moves(Some(turn), Self::shown(&kept)).is_some() {
            *live = Some(Live {
                tokens: Some(tokens),
                ..Live::unread(kept)
            });
        }
    }

    /// Writes the tokens. A `new` sign-in that cannot be kept is not left behind in parts, and
    /// renewed ones are not written over somebody else's sign-in.
    async fn keep(&self, kept: &Kept, tokens: &Tokens, new: bool) -> Result<(), Trouble> {
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let (kept, secret) = (kept.clone(), written(tokens)?);
        blocking(move || {
            let held = store.hold_connect(TURN)?;
            if !new {
                match store.connect_sign_in(&name) {
                    Ok(Some(now)) if now.id == kept.id => {}
                    // Whoever looks next sees that this one is over.
                    Ok(_) => return Ok(()),
                    Err(Trouble::Damaged) => {}
                    Err(trouble) => return Err(trouble),
                }
            }
            let done = held.keep(&name, &kept, &secret);
            if done.is_err() && new {
                let _ = held.forget(&name);
            }
            done
        })
        .await
    }

    /// Tries again to write what could not be written. False when it still cannot be.
    async fn save(&self) -> bool {
        let mut guard = self.live.lock().await;
        let Some(live) = guard.as_mut().filter(|live| live.unsaved) else {
            return true;
        };
        if let Some(tokens) = &live.tokens {
            live.unsaved = self.keep(&live.kept, tokens, false).await.is_err();
        }
        !live.unsaved
    }

    /// This device's key, made the first time it is needed.
    pub(super) async fn key(&self) -> Result<Arc<Key>, Refusal> {
        self.device.key().await
    }

    /// The account's token, renewed ahead of its end. One that the service `refused` is renewed
    /// before: the clock of this computer may have been set back since. The same one comes back
    /// when that was done a moment ago.
    pub(super) async fn token(
        self: &Arc<Self>,
        turn: u64,
        refused: Option<&str>,
    ) -> Result<String, Refusal> {
        let account = Account(Arc::clone(self));
        let refused = refused.map(str::to_owned);
        let (tell, told) = tokio::sync::oneshot::channel();
        account.job(|inner| async move {
            account_read(&inner).await;
            let _ = tell.send(inner.fresh(turn, refused.as_deref()).await);
        });
        told.await.unwrap_or_else(|_| Err(Refusal::silent()))
    }

    /// Looks whether another running app has signed out or signed somebody else in, which ends
    /// `turn` here too.
    pub(super) async fn look(self: &Arc<Self>, turn: u64) -> Result<(), Refusal> {
        let account = Account(Arc::clone(self));
        let (tell, told) = tokio::sync::oneshot::channel();
        account.job(|inner| async move {
            account_read(&inner).await;
            let looked = {
                let mut guard = inner.live.lock().await;
                inner.known(turn, &mut guard).await
            };
            if looked.is_ok() {
                inner.save().await;
            }
            let _ = tell.send(looked);
        });
        told.await.unwrap_or_else(|_| Err(Refusal::silent()))
    }

    fn could_not_read(&self, error: &Trouble) -> Refusal {
        let words = format!("The Talia Connect sign-in could not be read: {error}");
        Refusal::unread(&self.store, error, words)
    }

    /// What came of opening a machine in this sign-in. Once the Keychain said no, nothing that runs
    /// by itself asks it again in this sign-in.
    pub(super) fn opened<T>(&self, turn: u64, given: &Result<T, Refusal>) {
        let mut refused = lock(&self.keychain_refused);
        match given {
            Ok(_) => *refused = None,
            Err(no) if no.by_keychain => *refused = Some(turn),
            Err(_) => {}
        }
    }

    pub(super) fn keychain_refused(&self, turn: u64) -> bool {
        *lock(&self.keychain_refused) == Some(turn)
    }

    /// Whether the sign-in is still the one in the file. If not, it is over here as well.
    async fn known(&self, turn: u64, guard: &mut Option<Live>) -> Result<(), Refusal> {
        self.same(turn)?;
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let kept = blocking(move || store.connect_sign_in(&name)).await;
        let kept = kept.map_err(|error| self.could_not_read(&error))?;
        if guard.is_none() && self.is_unread() {
            return self.read_late(turn, guard, kept);
        }
        let ours = guard.as_ref().map(|live| &live.kept.id);
        if ours.is_some() && ours == kept.as_ref().map(|kept| &kept.id) {
            return Ok(());
        }
        Err(self.changed(turn, guard, kept.as_ref(), None))
    }

    /// What could not be read at the start can be read by now: it goes on as if it had been then.
    fn read_late(
        &self,
        turn: u64,
        guard: &mut Option<Live>,
        kept: Option<Kept>,
    ) -> Result<(), Refusal> {
        // Whoever signs in at this moment is not disturbed.
        if !matches!(*self.view.borrow(), SignIn::Out { .. }) {
            let words = "Somebody is signing in to Talia Connect.";
            return Err(Refusal::new(Kind::Later, words));
        }
        let Some(kept) = kept else {
            return Err(self.changed(turn, guard, None, None));
        };
        self.same(turn)?;
        // In this order: between the two it would be known that nobody is.
        self.show_under(turn, Self::shown(&kept));
        self.unread.store(false, Ordering::SeqCst);
        *guard = Some(Live::unread(kept));
        Ok(())
    }

    async fn fresh(&self, turn: u64, refused: Option<&str>) -> Result<String, Refusal> {
        let mut guard = self.live.lock().await;
        self.known(turn, &mut guard).await?;
        let Some(live) = guard.as_mut() else {
            return Err(Refusal::signed_out());
        };
        let now = self.asker.world.now();
        let lately = { live.forced_at }.is_some_and(|at| (0..FORCED).contains(&(now - at)));
        let refused = refused.filter(|_| !lately);
        // A token that is good for this long after now.
        let good = |tokens: &Tokens, after: i64| {
            tokens.expires_at - after > now && Some(tokens.access.as_str()) != refused
        };
        if let Some(tokens) = live.tokens.as_ref().filter(|tokens| good(tokens, EARLY)) {
            let access = tokens.access.clone();
            if live.unsaved {
                live.unsaved = self.keep(&live.kept, tokens, false).await.is_err();
            }
            return Ok(access);
        }

        // The other app renews the same one, and a renewing token is good once: whoever comes
        // second reads what the first one got.
        let (store, name) = (self.store.clone(), self.asker.place.name());
        let (at, unsaved, ours) = (name.clone(), live.unsaved, live.kept.clone());
        let read = blocking(move || {
            let held = store.hold_connect(TURN)?;
            let kept = match store.connect_sign_in(&at) {
                // It is written anew, as in `keep`.
                Err(Trouble::Damaged) if unsaved => Some(ours),
                kept => kept?,
            };
            let read = if unsaved { None } else { held.tokens(&at)? };
            Ok((held, kept, read))
        });
        let (held, kept, read) = read.await.map_err(|error| self.could_not_read(&error))?;
        // Until `held` goes nobody else changes it, so what is written or forgotten below is ours.
        if kept.as_ref().map(|kept| &kept.id) != Some(&live.kept.id) {
            return Err(self.changed(turn, &mut guard, kept.as_ref(), None));
        }
        if !unsaved {
            live.tokens = read.and_then(|(_, secret)| serde_json::from_str(&secret).ok());
        }
        let Some(tokens) = &live.tokens else {
            let _ = blocking(move || held.forget(&name)).await;
            let why = "Your Talia Connect sign-in is not on this computer any more. Sign in again.";
            return Err(self.changed(turn, &mut guard, None, Some(why.to_owned())));
        };
        if good(tokens, EARLY) {
            return Ok(tokens.access.clone());
        }
        let renewed = self.asker.renew(tokens).await;
        // One that did not come about is tried again at the next use.
        let answered = matches!(renewed, Ok(_) | Err(Failure::Refused(_)));
        if answered && refused == Some(tokens.access.as_str()) {
            live.forced_at = Some(now);
        }
        match renewed {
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
            Err(_) if good(tokens, SPENT) => Ok(tokens.access.clone()),
            Err(failure) => {
                let refusal = Refusal::new(Kind::Later, failure.to_string()).at(failure.stop());
                Err(if failure.is_outage() {
                    refusal.out()
                } else {
                    refusal
                })
            }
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
        let shown = now.map_or(SignIn::Out { why }, Self::shown);
        if self.moves(Some(turn), shown).is_some() {
            *live = now.map(|kept| Live::unread(kept.clone()));
            self.empties();
        }
        Refusal::signed_out()
    }

    /// What was given under a sign-in is of no use after it. Another running app may have made
    /// another key with the next one.
    fn empties(&self) {
        self.device.read_again();
        lock(&self.bound).clear();
        *lock(&self.app_code) = None;
    }

    pub(super) async fn computer(&self) -> Computer {
        let asks = || {
            let world = self.asker.world.clone();
            // It says so little that whoever cannot say it goes on without.
            async move {
                let asked = tokio::task::spawn_blocking(move || world.computer());
                asked.await.unwrap_or_else(|_| Computer::unnamed())
            }
        };
        self.computer.get_or_init(asks).await.clone()
    }

    /// The service lets this app in no more: the sign-in of `turn` is over here as well, and the
    /// tokens go. `key` is the one that it was shown. When that was ended, it is of no use to anybody,
    /// so it goes with them.
    pub(super) fn shuts(self: &Arc<Self>, turn: u64, shut: Shut, key: String) {
        let account = Account(Arc::clone(self));
        account.job(|inner| async move {
            let mut live = inner.live.lock().await;
            // Another running app may have heard it first, and somebody have signed in there since.
            if inner.known(turn, &mut live).await.is_err() {
                return;
            }
            if shut == Shut::Ended {
                // First, so that no request shows one of these beside another key, which would then
                // be taken for the ended one.
                lock(&inner.bound).clear();
                // Where it cannot be removed now, it goes when the service refuses it again. The next
                // request shows the one that is there instead.
                if matches!(inner.device.forget(&key).await, Ok(false)) {
                    return;
                }
            }
            let why = Some(shut.words().to_owned());
            let next = inner.moves(Some(turn), SignIn::Out { why });
            drop(live);
            if let Some(next) = next {
                inner.forget(next).await;
            }
        });
    }
}
