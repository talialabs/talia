//! Which device has notices, and the way of each notice to it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_auth::{Owner, SessionOwners};
use talia_connect::{Account, NoPushSignature};
use talia_prims::{Clock, Random};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::book::{Book, Kept, NotKept, Phone};
use crate::notice::{Kind, Notice};
use crate::push::{Answered, Push, Pushes};
use crate::seal::{PhoneKeys, public_key};
use crate::services::PushServices;
use crate::signer::{Signer, Unsigned};

/// Of a machine. A device has one.
pub(crate) const MOST_PHONES: usize = 20;
const HOUR: i64 = 60 * 60 * 1000;
/// Someone who does not open the page for so long gets no more notices.
const UNSEEN: i64 = 14 * 24 * HOUR;
/// For so long a page that says what is open is believed.
const LOOKS: i64 = 60 * 1000;
const BETWEEN_TESTS: i64 = 10 * 1000;
/// After a push service, or the account service, could not be reached.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(10),
    Duration::from_secs(60),
];
const LONGEST_WAIT: Duration = Duration::from_secs(120);

pub(crate) struct Desk {
    pub book: Arc<Book>,
    pub services: PushServices,
    pub random: Arc<dyn Random>,
    pub clock: Arc<dyn Clock>,
    pub owners: Arc<dyn SessionOwners>,
    pub signer: Signer,
    /// None when this machine has no certificates.
    pub pushes: Option<Pushes>,
    /// The thread that is open and visible on a device, and since when.
    pub looking: Mutex<HashMap<Owner, (String, i64)>>,
    pub tested: Mutex<HashMap<Owner, i64>>,
    /// How many notices of a thread there were, so that one that waits to be
    /// sent again ends when a newer one comes, or when what it says is over.
    pub newest: Mutex<HashMap<String, u64>>,
    pub sending: TaskTracker,
    pub stopping: CancellationToken,
    /// Somebody turned notices on.
    pub begun: Notify,
}

/// Why a device gets no notices, or why one was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Not {
    Service(NoPushSignature),
    OtherKey,
    AddressRefused,
    TooMany,
    Off,
    TooSoon,
    Gone,
    PushServiceRefused,
    PushServiceAway,
    /// The disk did not take it.
    Unkept,
}

/// What a page brings.
pub(crate) struct Subscription {
    pub public_key: String,
    pub address: String,
    pub p256dh: String,
    pub auth: String,
    pub only_when_needed: bool,
}

/// How one try to send ended.
enum Tried {
    Taken,
    /// There is nobody, or no reason, to send it to any more.
    Moot,
    Failed(Not),
    /// It may work later.
    Later(Not, Option<Duration>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn unkept(error: &NotKept) {
    tracing::warn!(%error, "the addresses for notices on phones were not written");
}

impl Desk {
    /// Marks that the device was here. Told to the disk now and then.
    pub(crate) async fn seen(&self, owner: &Owner) {
        let now = self.clock.now_millis();
        let is_old = |kept: &Kept| {
            let phone = kept.phone(owner);
            phone.is_some_and(|phone| !(phone.seen..phone.seen + HOUR).contains(&now))
        };
        if !self.book.read(is_old) {
            return;
        }
        let seen = self.book.change(|kept| {
            for phone in kept.phones.iter_mut().filter(|it| it.owner == *owner) {
                phone.seen = now;
            }
        });
        let _ = seen.await.inspect_err(unkept);
    }

    /// The device's `onlyWhenNeeded`, if it has notices.
    pub(crate) fn wish(&self, owner: &Owner) -> Option<bool> {
        let wish = |kept: &Kept| Some(kept.phone(owner)?.only_when_needed);
        self.book.read(wish)
    }

    /// The service's key. When it does not know this machine any more, no phone
    /// is to be called from here.
    pub(crate) async fn key(&self) -> Result<String, Not> {
        match self.signer.key().await {
            Ok((_, key)) => Ok(key),
            Err(why) => Err(self.not_signed(why).await),
        }
    }

    async fn not_signed(&self, why: NoPushSignature) -> Not {
        if why == NoPushSignature::NotLinked && self.book.has_phones() {
            tracing::info!("this machine is in no account: notices on phones end");
            self.forget(|_| true).await;
        }
        Not::Service(why)
    }

    pub(crate) async fn turn_on(&self, owner: Owner, brought: Subscription) -> Result<(), Not> {
        let to = self.services.address(&brought.address);
        let keys = PhoneKeys::read(&brought.p256dh, &brought.auth);
        let (Some(to), Some(_)) = (to, keys) else {
            return Err(Not::AddressRefused);
        };
        let key = self.signer.key().await;
        let (account, key) = match key {
            Ok(found) => found,
            Err(why) => return Err(self.not_signed(why).await),
        };
        if public_key(&brought.public_key).as_ref() != Some(&key) {
            return Err(Not::OtherKey);
        }
        let now = self.clock.now_millis();
        let phone = Phone {
            owner: owner.clone(),
            address: to.as_str().to_owned(),
            p256dh: brought.p256dh,
            auth: brought.auth,
            public_key: key,
            only_when_needed: brought.only_when_needed,
            seen: now,
        };
        let stored = self.book.change(|kept| {
            if kept.account.as_ref() != Some(&account) {
                *kept = Kept {
                    account: Some(account),
                    ..Kept::default()
                };
            }
            let is_other = |it: &Phone| it.owner != phone.owner && it.address != phone.address;
            if kept.phones.iter().filter(|it| is_other(it)).count() >= MOST_PHONES {
                return Err(Not::TooMany);
            }
            if kept.phones.is_empty() {
                kept.begun = now;
                // Nobody followed the threads meanwhile: what waits to be sent
                // since before then may be over.
                for count in lock(&self.newest).values_mut() {
                    *count += 1;
                }
            }
            // One browser has one address, whatever device it was before.
            kept.phones.retain(is_other);
            kept.phones.push(phone);
            Ok(())
        });
        match stored.await {
            Ok(stored) => stored?,
            Err(error) => {
                unkept(&error);
                self.forget(|phone| phone.owner == owner).await;
                return Err(Not::Unkept);
            }
        }
        self.begun.notify_one();
        Ok(())
    }

    pub(crate) async fn turn_off(&self, owner: &Owner) -> Result<(), Not> {
        lock(&self.looking).remove(owner);
        if self.forget(|phone| phone.owner == *owner).await {
            Ok(())
        } else {
            Err(Not::Unkept)
        }
    }

    /// False if the disk still has them. They get nothing all the same.
    async fn forget(&self, which: impl Fn(&Phone) -> bool) -> bool {
        let forgotten = self.book.change(|kept| kept.phones.retain(|it| !which(it)));
        forgotten.await.inspect_err(unkept).is_ok()
    }

    /// What is open and visible on a device that has notices.
    pub(crate) fn looks_at(&self, owner: Owner, thread: Option<String>) {
        let now = self.clock.now_millis();
        let mut looking = lock(&self.looking);
        looking.retain(|_, (_, since)| now - *since < LOOKS);
        match thread {
            Some(thread) => looking.insert(owner, (thread, now)),
            None => looking.remove(&owner),
        };
    }

    fn is_looking(&self, owner: &Owner, thread: &str) -> bool {
        let now = self.clock.now_millis();
        let looking = lock(&self.looking);
        let at = looking.get(owner);
        at.is_some_and(|(at, since)| at == thread && now - since < LOOKS)
    }

    /// Forgets who is not to be called any more. False when that could not be
    /// found out: then nobody is called and nobody forgotten.
    pub(crate) async fn sweep(&self) -> bool {
        let (account, owners) = self.book.read(|kept| {
            let owners = kept.phones.iter().map(|phone| phone.owner.clone());
            (kept.account.clone(), owners.collect::<Vec<_>>())
        });
        if owners.is_empty() {
            // Writes what the disk did not take before.
            let _ = self.book.change(|_| ()).await.inspect_err(unkept);
            return true;
        }
        let Ok(now_in) = self.signer.account().await else {
            return false;
        };
        let Ok(gone) = self.owners.gone(owners).await else {
            return false;
        };
        let now = self.clock.now_millis();
        let swept = self.book.change(|kept| {
            // Unless somebody turned them on under the new account meanwhile.
            if now_in != account && kept.account == account {
                kept.phones.clear();
            }
            let stays = |phone: &Phone| !gone.contains(&phone.owner) && now - phone.seen < UNSEEN;
            kept.phones.retain(stays);
        });
        let _ = swept.await.inspect_err(unkept);
        true
    }

    /// Sends a notice of a thread to every device that wants it, and tries again
    /// by itself where a service is away.
    pub(crate) fn announce(self: &Arc<Self>, notice: &Notice) {
        let count = notice.thread.as_ref().map_or(0, |thread| {
            let mut newest = lock(&self.newest);
            let count = newest.entry(thread.clone()).or_default();
            *count += 1;
            *count
        });
        let owners = self.book.read(|kept| {
            let owners = kept.phones.iter().map(|phone| phone.owner.clone());
            owners.collect::<Vec<_>>()
        });
        for owner in owners {
            let (desk, notice) = (Arc::clone(self), notice.clone());
            let stopping = self.stopping.clone();
            let sent = async move { desk.send(&owner, &notice, count).await };
            self.sending
                .spawn(async move { stopping.run_until_cancelled(sent).await });
        }
    }

    /// Ends what waits to be sent of a thread: what it says is not so any more.
    pub(crate) fn overtake(&self, thread: &str) {
        if let Some(count) = lock(&self.newest).get_mut(thread) {
            *count += 1;
        }
    }

    async fn send(&self, owner: &Owner, notice: &Notice, count: u64) {
        let mut waits = AGAIN.into_iter();
        loop {
            match self.send_once(owner, notice, count).await {
                Tried::Taken | Tried::Moot => return,
                Tried::Failed(why) => {
                    tracing::warn!(?why, "a notice was not sent to a phone");
                    return;
                }
                Tried::Later(why, after) => {
                    let Some(wait) = waits.next() else {
                        tracing::warn!(?why, "a notice was not sent to a phone");
                        return;
                    };
                    let wait = after.map_or(wait, |after| after.clamp(wait, LONGEST_WAIT));
                    self.clock.sleep(wait).await;
                }
            }
        }
    }

    /// The phone to send it to, unless it is not to have it, or not any more. Only
    /// looks at what is known here: `sweep` is what finds out who was revoked.
    fn wanted(&self, owner: &Owner, notice: &Notice, count: u64) -> Option<(Phone, Account)> {
        let found = self.book.read(|kept| {
            let phone = kept.phone(owner).cloned();
            phone.zip(kept.account.clone())
        });
        let (phone, account) = found?;
        if phone.only_when_needed && notice.kind == Kind::Finished {
            return None;
        }
        if notice
            .until
            .is_some_and(|until| self.clock.now_millis() > until)
        {
            return None;
        }
        if let Some(thread) = notice.thread.as_deref() {
            let is_newest = lock(&self.newest).get(thread) == Some(&count);
            if !is_newest || self.is_looking(owner, thread) {
                return None;
            }
        }
        Some((phone, account))
    }

    /// Everything is looked up anew for each try, and once more when all that takes
    /// time is done and only the request is left: what was allowed and true when
    /// the notice came up may not be any more. `count`: which one of its thread it
    /// is.
    async fn send_once(&self, owner: &Owner, notice: &Notice, count: u64) -> Tried {
        const UNKNOWN: Tried =
            Tried::Later(Not::Service(NoPushSignature::Away { after: None }), None);
        let Some((phone, account)) = self.wanted(owner, notice, count) else {
            return Tried::Moot;
        };
        let to = self.services.address(&phone.address);
        let keys = PhoneKeys::read(&phone.p256dh, &phone.auth);
        let (Some(to), Some(keys)) = (to, keys) else {
            // Nobody can have stored it here.
            self.forget(|it| it.is_same(&phone)).await;
            return Tried::Failed(Not::AddressRefused);
        };
        let Some(environment_id) = self.signer.environment_id() else {
            return UNKNOWN;
        };
        let Some(pushes) = &self.pushes else {
            return Tried::Failed(Not::PushServiceAway);
        };
        let Some(message) = notice.message(&environment_id) else {
            return Tried::Failed(Not::PushServiceRefused);
        };
        let topic = notice.topic(&environment_id);
        // A second time when the signature was not taken: it may be older than
        // the service's key.
        for _ in 0..2 {
            let signature = self.signer.signature(to.origin(), &phone.public_key).await;
            let signature = match signature {
                Ok(signature) => signature,
                Err(Unsigned::OtherKey) => return Tried::Failed(Not::OtherKey),
                Err(Unsigned::No(why)) => {
                    let not = self.not_signed(why).await;
                    return match why {
                        NoPushSignature::Away { after } => Tried::Later(not, after),
                        _ => Tried::Failed(not),
                    };
                }
            };
            // The addresses of another account; the next sweep forgets them.
            if signature.account != account {
                return Tried::Moot;
            }
            let Ok(body) = keys.seal(&message, self.random.as_ref()) else {
                return Tried::Failed(Not::PushServiceRefused);
            };
            // SECURITY: nothing that waits may come between this and the request.
            if !self.sweep().await {
                return UNKNOWN;
            }
            match self.wanted(owner, notice, count) {
                None => return Tried::Moot,
                Some((now, _)) if now.is_same(&phone) => {}
                // The device brought another address meanwhile.
                Some(_) => return Tried::Later(Not::Gone, None),
            }
            let push = Push {
                to: &to,
                key: &signature.key,
                token: &signature.token,
                topic: topic.as_deref(),
                body,
            };
            match pushes.send(push).await {
                Answered::Taken => return Tried::Taken,
                Answered::Gone => {
                    // Unless the device brought another one meanwhile.
                    self.forget(|it| it.is_same(&phone)).await;
                    return Tried::Failed(Not::Gone);
                }
                Answered::Refused => return Tried::Failed(Not::PushServiceRefused),
                Answered::Away(after) => return Tried::Later(Not::PushServiceAway, after),
                Answered::Unsigned => {
                    if !self.signer.is_bad(to.origin(), &signature.token).await {
                        break;
                    }
                }
            }
        }
        Tried::Failed(Not::PushServiceRefused)
    }

    /// A made-up notice to this device alone, tried once.
    pub(crate) async fn test(&self, owner: &Owner) -> Result<(), Not> {
        if !self.sweep().await {
            return Err(Not::Service(NoPushSignature::Away { after: None }));
        }
        if self.wish(owner).is_none() {
            return Err(Not::Off);
        }
        let now = self.clock.now_millis();
        {
            let mut tested = lock(&self.tested);
            tested.retain(|_, at| (*at..*at + BETWEEN_TESTS).contains(&now));
            if tested.contains_key(owner) {
                return Err(Not::TooSoon);
            }
            tested.insert(owner.clone(), now);
        }
        match self.send_once(owner, &Notice::test(), 0).await {
            Tried::Taken => Ok(()),
            Tried::Moot => Err(Not::Off),
            Tried::Failed(why) | Tried::Later(why, _) => Err(why),
        }
    }
}
