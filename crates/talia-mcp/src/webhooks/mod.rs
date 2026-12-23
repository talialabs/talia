//! Webhook delivery of `events/*` (SEP-3415): Effect's
//! `internal/mcpWebhooks.ts`. A subscription belongs to the sign-in of the
//! client that made it. It lives in memory, its secret too, which is never
//! written down, logged or sent back; every grant ends, so one lost in a
//! restart comes back on the client's next refresh, from its cursor.
//!
//! One request is in flight for a subscription, at most
//! [`MAX_SUBSCRIPTIONS`] live for a sign-in.

mod address;
mod send;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use futures_util::future::BoxFuture;
use futures_util::stream::{BoxStream, StreamExt as _};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_milestones::{From, Hub, Item};
use talia_prims::{Clock, DateTimeUtc, Random};
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::events::occurrence;
use crate::rpc::{self, RpcFailure};

pub(crate) use address::ALLOWED_HOSTS;
use address::{Guard, system_lookup};
use send::{Category, Outcome, Post, Sender};

const MINUTE_MS: i64 = 60_000;
const MIN_TTL_MS: i64 = MINUTE_MS;
/// Short, since a restart loses a subscription until its next refresh.
const MAX_TTL_MS: i64 = 60 * MINUTE_MS;
const DEFAULT_TTL_MS: i64 = 15 * MINUTE_MS;
const MAX_ATTEMPTS: u32 = 5;
/// The next waits double: about seven and a half minutes in all.
const FIRST_RETRY_MS: i64 = 30_000;
/// What is sent after a new secret still verifies with the old one this long.
const ROTATION_GRACE_MS: i64 = 5 * MINUTE_MS;
const VERIFIED_FOR_MS: i64 = MAX_TTL_MS;
/// A failed challenge is answered from memory, so that subscribing again and
/// again floods nobody.
const FAILED_FOR_MS: i64 = 5 * MINUTE_MS;
const VERIFICATIONS_PER_HOST_PER_MINUTE: usize = 10;
const MAX_SUBSCRIPTIONS: usize = 100;
const MAX_CURSORS_SINCE_GAP: usize = 1_024;

const NOT_FOUND: i32 = -32023;
const RESOURCE_EXHAUSTED: i32 = -32025;
const CALLBACK_ENDPOINT: i32 = -32027;

#[derive(Clone)]
struct Secret {
    /// As the client wrote it: another writing is another secret.
    text: String,
    key: Vec<u8>,
}

fn invalid(message: &str) -> RpcFailure {
    RpcFailure::new(rpc::INVALID_PARAMS, message)
}

fn internal(message: &str) -> RpcFailure {
    RpcFailure::new(rpc::INTERNAL_ERROR, message)
}

/// `whsec_` and the base64 of 24 to 64 bytes, line breaks left out.
fn secret_of(delivery: &Map<String, Value>) -> Result<Secret, RpcFailure> {
    let text = delivery.get("secret").and_then(Value::as_str);
    let secret = text.and_then(|text| {
        let encoded = text.strip_prefix("whsec_")?.replace(['\r', '\n'], "");
        let config = GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true);
        let key = GeneralPurpose::new(&alphabet::STANDARD, config);
        let key = key.decode(encoded).ok()?;
        (24..=64).contains(&key.len()).then(|| Secret {
            text: text.to_owned(),
            key,
        })
    });
    secret.ok_or_else(|| {
        invalid("delivery.secret must be whsec_ and the base64 of 24 to 64 random bytes")
    })
}

/// How long the grant is for. It is never for ever.
fn granted_ttl(suggested: Option<Option<u64>>) -> i64 {
    match suggested {
        None => DEFAULT_TTL_MS,
        Some(None) => MAX_TTL_MS,
        Some(Some(suggested)) => {
            let suggested = i64::try_from(suggested).unwrap_or(MAX_TTL_MS);
            suggested.clamp(MIN_TTL_MS, MAX_TTL_MS)
        }
    }
}

fn iso(millis: i64) -> String {
    DateTimeUtc::from_millis(millis)
        .map(DateTimeUtc::format_iso)
        .unwrap_or_default()
}

/// The same for the same sign-in, URL, type and arguments, in any order.
fn subscription_id(principal: &str, url: &Url, name: &str, arguments: &Value) -> String {
    let key = json!([principal, url.as_str(), name, arguments]);
    let hash = Sha256::digest(talia_json::canonical_json(&key).as_bytes());
    let hex = hash[..16].iter().map(|byte| format!("{byte:02x}"));
    format!("sub_{}", hex.collect::<String>())
}

/// The `webhook-id` of an event, and its `eventId` here: clients from before
/// the specification want the two equal, and two subscriptions to one URL
/// must not share it.
fn delivery_id(subscription: &str, event: &str) -> String {
    let hash = Sha256::digest(format!("{subscription}\0{event}").as_bytes());
    format!("evt_{}", &URL_SAFE_NO_PAD.encode(hash)[..22])
}

/// Compared without saying where they part.
fn same(left: &[u8], right: &[u8]) -> bool {
    let differing = left.iter().zip(right).fold(0, |all, (a, b)| all | (a ^ b));
    left.len() == right.len() && differing == 0
}

/// The sign-in and the URL a verification holds for.
type Callback = (String, String);

/// Where the event's stream started, and what changes after.
struct Live {
    secret: Secret,
    /// The key before the last rotation, and until when it still signs.
    previous: Option<(Vec<u8>, i64)>,
    expires_at: i64,
    /// Everything at or before it was taken or given up on.
    watermark: String,
    last_delivery_at: Option<i64>,
    last_error: Option<Category>,
    /// After a gap the endpoint never took: the cursors handed out since, any
    /// of which a refresh presents to say that it saw past the gap. Until
    /// then every refresh says that something is missing.
    since_gap: Option<VecDeque<String>>,
}

impl Live {
    fn advance(&mut self, cursor: String) {
        self.watermark.clone_from(&cursor);
        let Some(since) = &mut self.since_gap else {
            return;
        };
        if !since.contains(&cursor) {
            since.push_back(cursor);
        }
        if since.len() > MAX_CURSORS_SINCE_GAP {
            since.pop_front();
        }
    }
}

struct Subscription {
    id: String,
    principal: String,
    url: Url,
    name: &'static str,
    start: (String, bool),
    live: Mutex<Live>,
    /// A refresh moved the end.
    moved: Notify,
    /// It was unsubscribed.
    ended: CancellationToken,
}

impl Subscription {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keys(&self, now: i64) -> Vec<Vec<u8>> {
        let live = self.live();
        let previous = live.previous.as_ref().filter(|(_, until)| now < *until);
        let previous = previous.map(|(key, _)| key.clone());
        std::iter::once(live.secret.key.clone())
            .chain(previous)
            .collect()
    }

    /// A subscribe for a subscription that is there. `opening` when it was
    /// made while this subscribe was on its way.
    fn refresh(&self, asked: Asked, opening: bool) -> Granted {
        let mut live = self.live();
        if live.secret.text != asked.secret.text {
            let old = std::mem::replace(&mut live.secret, asked.secret);
            live.previous = Some((old.key, asked.now + ROTATION_GRACE_MS));
        }
        live.expires_at = asked.expires_at;
        self.moved.notify_one();
        let (id, refresh_before) = (self.id.clone(), iso(asked.expires_at));
        if opening {
            let (cursor, truncated) = self.start.clone();
            return Granted {
                id,
                refresh_before,
                cursor,
                truncated,
                status: None,
            };
        }
        let seen = |since: &VecDeque<String>| asked.cursor.is_some_and(|c| since.contains(&c));
        if live.since_gap.as_ref().is_some_and(seen) {
            live.since_gap = None;
        }
        let status = json!({
            "active": true,
            "lastDeliveryAt": live.last_delivery_at.map(iso),
            "lastError": live.last_error.map(Category::name),
        });
        Granted {
            id,
            refresh_before,
            cursor: live.watermark.clone(),
            truncated: live.since_gap.is_some(),
            status: Some(status),
        }
    }
}

/// What a subscribe asks of a subscription that is there.
struct Asked {
    secret: Secret,
    now: i64,
    expires_at: i64,
    cursor: Option<String>,
}

/// The members of an `events/subscribe` result.
pub(crate) struct Granted {
    pub id: String,
    pub refresh_before: String,
    pub cursor: String,
    pub truncated: bool,
    pub status: Option<Value>,
}

/// `events/subscribe`, past what its schema checks.
pub(crate) struct Subscribe<'a> {
    pub principal: &'a str,
    pub name: &'static str,
    pub arguments: Value,
    pub delivery: &'a Map<String, Value>,
    pub ttl: Option<Option<u64>>,
    pub cursor: Option<String>,
    /// Ends when the client's sign-in does.
    pub revoked: BoxFuture<'static, ()>,
}

#[derive(Default)]
struct State {
    subscriptions: HashMap<String, Arc<Subscription>>,
    /// Subscribes that hold a place and have not made their subscription.
    pending: HashMap<String, usize>,
    /// Until when.
    verified: HashMap<Callback, i64>,
    failed: HashMap<Callback, (i64, Category)>,
    verifying: HashMap<Callback, watch::Receiver<Option<Result<(), Category>>>>,
    /// When each host was sent a challenge in the last minute.
    hosts: HashMap<String, Vec<i64>>,
}

/// A place among a sign-in's subscriptions, held while one is being made.
struct Place<'a> {
    webhooks: &'a Webhooks,
    principal: &'a str,
    held: bool,
}

impl Place<'_> {
    fn give_back(&mut self, state: &mut State) {
        if !std::mem::take(&mut self.held) {
            return;
        }
        if let Some(pending) = state.pending.get_mut(self.principal) {
            *pending -= 1;
            if *pending == 0 {
                state.pending.remove(self.principal);
            }
        }
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let webhooks = self.webhooks;
        self.give_back(&mut webhooks.state());
    }
}

pub(crate) struct Webhooks {
    sender: Sender,
    state: Mutex<State>,
    random: Arc<dyn Random>,
    /// The server stops.
    stop: CancellationToken,
}

impl Webhooks {
    /// `allowed` is the value of [`ALLOWED_HOSTS`].
    pub(crate) fn new(
        allowed: Option<&str>,
        random: Arc<dyn Random>,
        stop: CancellationToken,
    ) -> Self {
        Self {
            sender: Sender::new(Guard::new(allowed, system_lookup())),
            state: Mutex::default(),
            random,
            stop,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn random_text(&self, bytes: usize) -> String {
        let mut drawn = vec![0; bytes];
        self.random.fill(&mut drawn);
        URL_SAFE_NO_PAD.encode(drawn)
    }

    /// Forgets the subscription, unless another has taken its id.
    fn forget(&self, subscription: &Arc<Subscription>) {
        Self::remove(&mut self.state(), subscription);
    }

    fn remove(state: &mut State, subscription: &Arc<Subscription>) {
        let current = state.subscriptions.get(&subscription.id);
        if current.is_some_and(|current| Arc::ptr_eq(current, subscription)) {
            state.subscriptions.remove(&subscription.id);
        }
    }

    /// Ends when the grant has run out, the subscription forgotten: in one
    /// step under the lock a refresh takes, so that none is granted in between
    /// and then lost.
    async fn expire(&self, subscription: &Arc<Subscription>, clock: &dyn Clock) {
        loop {
            let left = {
                let mut state = self.state();
                let left = subscription.live().expires_at - clock.now_millis();
                let Ok(left @ 1..) = u64::try_from(left) else {
                    Self::remove(&mut state, subscription);
                    return;
                };
                left
            };
            tokio::select! {
                () = clock.sleep(Duration::from_millis(left)) => {}
                () = subscription.moved.notified() => {}
            }
        }
    }

    fn url(&self, delivery: &Map<String, Value>) -> Result<Url, RpcFailure> {
        let text = delivery.get("url").and_then(Value::as_str);
        let text = text.ok_or_else(|| invalid("delivery.url is required"))?;
        let mut url = Url::parse(text).map_err(|_| invalid("delivery.url is not a valid URL"))?;
        let plain = url.scheme() == "http" && self.sender.guard.allows(&url);
        if url.scheme() != "https" && !plain {
            return Err(invalid("delivery.url must use https"));
        }
        if !url.username().is_empty() || url.password().is_some_and(|word| !word.is_empty()) {
            return Err(invalid("delivery.url must not carry credentials"));
        }
        url.set_fragment(None);
        Ok(url)
    }

    /// In the order upstream refuses: the mode, the URL, the secret, the
    /// number of subscriptions, the address, the arguments (`decode`), the
    /// endpoint's answer to a challenge.
    pub(crate) async fn subscribe(
        self: &Arc<Self>,
        ask: Subscribe<'_>,
        decode: impl FnOnce() -> Result<From, RpcFailure>,
        hub: &Hub,
        clock: &Arc<dyn Clock>,
    ) -> Result<Granted, RpcFailure> {
        let mode = ask.delivery.get("mode");
        if mode.is_some_and(|mode| mode != "webhook") {
            return Err(invalid("delivery.mode must be 'webhook'"));
        }
        let url = self.url(ask.delivery)?;
        let secret = secret_of(ask.delivery)?;
        let id = subscription_id(ask.principal, &url, ask.name, &ask.arguments);
        let now = clock.now_millis();
        let asked = Asked {
            secret: secret.clone(),
            now,
            expires_at: now + granted_ttl(ask.ttl),
            cursor: ask.cursor,
        };
        let mut place = {
            let mut state = self.state();
            if let Some(live) = state.subscriptions.get(&id) {
                return Ok(live.refresh(asked, false));
            }
            let pending = state.pending.get(ask.principal).copied().unwrap_or(0);
            let mine = state.subscriptions.values();
            let live = mine.filter(|one| one.principal == ask.principal).count();
            if pending + live >= MAX_SUBSCRIPTIONS {
                let why = "Too many webhook subscriptions";
                return Err(RpcFailure::new(RESOURCE_EXHAUSTED, why)
                    .with_data(json!({ "limit": "subscriptions", "max": MAX_SUBSCRIPTIONS })));
            }
            *state.pending.entry(ask.principal.to_owned()).or_default() += 1;
            Place {
                webhooks: self,
                principal: ask.principal,
                held: true,
            }
        };
        // One answer whether the host is private or does not resolve, so that
        // it tells neither.
        if !self.sender.guard.admits(&url, &**clock).await {
            return Err(invalid("delivery.url is not allowed"));
        }
        let from = decode()?;
        let callback = (ask.principal.to_owned(), url.as_str().to_owned());
        self.verify(callback, &url, &id, secret, clock).await?;

        let (subscription, items, cursor, truncated) = {
            let mut state = self.state();
            place.give_back(&mut state);
            // Another subscribe for the same key may have finished meanwhile.
            if let Some(raced) = state.subscriptions.get(&id) {
                return Ok(raced.refresh(asked, true));
            }
            let followed = hub.follow(from);
            let subscription = Arc::new(Subscription {
                id: id.clone(),
                principal: ask.principal.to_owned(),
                url,
                name: ask.name,
                start: (followed.cursor.clone(), followed.truncated),
                live: Mutex::new(Live {
                    secret: asked.secret,
                    previous: None,
                    expires_at: asked.expires_at,
                    watermark: followed.cursor.clone(),
                    last_delivery_at: None,
                    last_error: None,
                    since_gap: None,
                }),
                moved: Notify::new(),
                ended: CancellationToken::new(),
            });
            state
                .subscriptions
                .insert(id.clone(), Arc::clone(&subscription));
            (
                subscription,
                followed.items,
                followed.cursor,
                followed.truncated,
            )
        };
        self.run(subscription, items, ask.revoked, Arc::clone(clock));
        Ok(Granted {
            id,
            refresh_before: iso(asked.expires_at),
            cursor,
            truncated,
            status: None,
        })
    }

    /// Ends a subscription, and the request it may have under way.
    pub(crate) fn unsubscribe(
        &self,
        principal: &str,
        name: &str,
        arguments: &Value,
        delivery: &Map<String, Value>,
    ) -> Result<(), RpcFailure> {
        let url = self.url(delivery)?;
        let id = subscription_id(principal, &url, name, arguments);
        let removed = self.state().subscriptions.remove(&id);
        let subscription = removed.ok_or_else(|| {
            RpcFailure::new(NOT_FOUND, "No webhook subscription matches")
                .with_data(json!({ "kind": "subscription" }))
        })?;
        subscription.ended.cancel();
        Ok(())
    }

    /// That the endpoint answers a challenge signed with the secret. Cached
    /// for a sign-in and URL either way; subscribes at the same time share one
    /// challenge, which finishes even when the one that sent it goes away.
    async fn verify(
        self: &Arc<Self>,
        callback: Callback,
        url: &Url,
        id: &str,
        secret: Secret,
        clock: &Arc<dyn Clock>,
    ) -> Result<(), RpcFailure> {
        let failed = |category: Category| {
            let name = category.name();
            let why = format!("The callback endpoint failed verification: {name}");
            RpcFailure::new(CALLBACK_ENDPOINT, why).with_data(json!({ "reason": name }))
        };
        let mut done = {
            let mut state = self.state();
            let now = clock.now_millis();
            state.verified.retain(|_, until| *until > now);
            state.failed.retain(|_, (until, _)| *until > now);
            if state.verified.contains_key(&callback) {
                return Ok(());
            }
            if let Some((_, category)) = state.failed.get(&callback) {
                return Err(failed(*category));
            }
            if let Some(done) = state.verifying.get(&callback) {
                done.clone()
            } else {
                let since = now - MINUTE_MS;
                state
                    .hosts
                    .retain(|_, times| times.iter().any(|at| *at > since));
                let host = url.host_str().unwrap_or_default().to_owned();
                let times = state.hosts.entry(host).or_default();
                times.retain(|at| *at > since);
                if times.len() >= VERIFICATIONS_PER_HOST_PER_MINUTE {
                    let why = "Too many callback verifications for this host";
                    let max = VERIFICATIONS_PER_HOST_PER_MINUTE;
                    return Err(RpcFailure::new(RESOURCE_EXHAUSTED, why)
                        .with_data(json!({ "limit": "verifications", "max": max })));
                }
                times.push(now);
                let (tell, done) = watch::channel(None);
                state.verifying.insert(callback.clone(), done.clone());
                let (webhooks, clock) = (Arc::clone(self), Arc::clone(clock));
                let (url, id) = (url.clone(), id.to_owned());
                let challenged = async move {
                    let result = webhooks.challenge(&url, &id, secret.key, &clock).await;
                    let now = clock.now_millis();
                    let mut state = webhooks.state();
                    state.verifying.remove(&callback);
                    match result {
                        Ok(()) => {
                            state.verified.insert(callback, now + VERIFIED_FOR_MS);
                        }
                        Err(category) => {
                            let failure = (now + FAILED_FOR_MS, category);
                            state.failed.insert(callback, failure);
                        }
                    }
                    tell.send_replace(Some(result));
                };
                tokio::spawn(self.stop.clone().run_until_cancelled_owned(challenged));
                done
            }
        };
        let done = done.wait_for(Option::is_some).await;
        match done.ok().and_then(|done| *done) {
            Some(result) => result.map_err(failed),
            None => Err(internal("The subscription ended")),
        }
    }

    async fn challenge(
        &self,
        url: &Url,
        subscription: &str,
        key: Vec<u8>,
        clock: &Arc<dyn Clock>,
    ) -> Result<(), Category> {
        let challenge = self.random_text(32);
        let body = json!({ "type": "verification", "challenge": challenge });
        let body = talia_json::stringify(&body);
        let id = format!("msg_verification_{}", self.random_text(18));
        let post = Post {
            url,
            id: &id,
            subscription,
            body: &body,
            read: true,
        };
        let echoed = match self.sender.send(post, |_| vec![key], clock).await {
            Outcome::Failed { category, .. } => return Err(category),
            Outcome::Delivered(body) => body,
        };
        let echoed = echoed.and_then(|body| talia_json::parse(&body).ok());
        let echoed = echoed.as_ref().and_then(|body| body["challenge"].as_str());
        match echoed {
            Some(echoed) if same(echoed.as_bytes(), challenge.as_bytes()) => Ok(()),
            _ => Err(Category::ChallengeFailed),
        }
    }

    /// Follows the hub until the subscription is over: unsubscribed, run out,
    /// or the server stops.
    fn run(
        self: &Arc<Self>,
        subscription: Arc<Subscription>,
        items: BoxStream<'static, Item>,
        revoked: BoxFuture<'static, ()>,
        clock: Arc<dyn Clock>,
    ) {
        let webhooks = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = webhooks.stop.cancelled() => {}
                () = subscription.ended.cancelled() => {}
                () = webhooks.expire(&subscription, &*clock) => {}
                () = webhooks.follow(&subscription, items, revoked, &clock) => {}
            }
            webhooks.forget(&subscription);
        });
    }

    /// One request at a time, so that the watermark only moves past what is
    /// done with. As upstream's merged stream does, what arrives next is taken
    /// while a request is under way: one more than the hub's backlog is kept.
    /// A revoked sign-in is seen between two requests: the one under way is
    /// still retried, what was taken before the revocation is still sent, and
    /// then the endpoint is told that it is over.
    async fn follow(
        &self,
        subscription: &Arc<Subscription>,
        mut items: BoxStream<'static, Item>,
        mut revoked: BoxFuture<'static, ()>,
        clock: &Arc<dyn Clock>,
    ) {
        let mut ahead = None;
        let mut over = false;
        loop {
            let item = match ahead.take() {
                Some(item) => Some(item),
                None if over => break,
                None => tokio::select! {
                    biased;
                    () = &mut revoked => break,
                    item = items.next() => item,
                },
            };
            let Some(item) = item else {
                return;
            };
            let mut handled = std::pin::pin!(self.handle(subscription, item, clock));
            loop {
                tokio::select! {
                    biased;
                    () = &mut handled => break,
                    () = &mut revoked, if !over => over = true,
                    Some(next) = items.next(), if !over && ahead.is_none() => ahead = Some(next),
                }
            }
        }
        // Forgotten before it says so: a subscribe meanwhile starts afresh.
        self.forget(subscription);
        let error = json!({
            "code": -32024, "message": "Access revoked",
            "data": { "reason": "Access revoked" },
        });
        let fields = json!({ "type": "terminated", "error": error });
        self.control(subscription, fields, clock).await;
    }

    /// Sends what one item of the hub's is, and moves the watermark past it.
    async fn handle(&self, subscription: &Arc<Subscription>, item: Item, clock: &Arc<dyn Clock>) {
        match item {
            Item::Position(cursor) => subscription.live().advance(cursor),
            Item::Gap(cursor) => {
                let fields = json!({ "type": "gap", "cursor": cursor });
                let taken = self.control(subscription, fields, clock).await;
                let mut live = subscription.live();
                if !taken {
                    live.since_gap = Some(VecDeque::new());
                }
                live.advance(cursor);
            }
            Item::Milestone(positioned) => {
                let mut body = occurrence(subscription.name, &positioned);
                let event = body["eventId"].as_str().unwrap_or_default();
                let id = delivery_id(&subscription.id, event);
                body.insert("eventId".to_owned(), id.clone().into());
                body.insert("cursor".to_owned(), positioned.cursor.clone().into());
                let body = talia_json::stringify(&body.into());
                self.deliver(subscription, &id, &body, clock).await;
                subscription.live().advance(positioned.cursor);
            }
        }
    }

    /// A message of the delivery itself, not of an event.
    async fn control(
        &self,
        subscription: &Arc<Subscription>,
        fields: Value,
        clock: &Arc<dyn Clock>,
    ) -> bool {
        let kind = fields["type"].as_str().unwrap_or_default();
        let id = format!("msg_{kind}_{}", self.random_text(18));
        let body = talia_json::stringify(&fields);
        self.deliver(subscription, &id, &body, clock).await
    }

    /// Tries until it is taken: not after a 410, a 413 or the last attempt.
    async fn deliver(
        &self,
        subscription: &Arc<Subscription>,
        id: &str,
        body: &str,
        clock: &Arc<dyn Clock>,
    ) -> bool {
        for attempt in 1..=MAX_ATTEMPTS {
            // Another may have taken its id; this one speaks no longer.
            let current = self.state().subscriptions.get(&subscription.id).cloned();
            if current.is_some_and(|current| !Arc::ptr_eq(&current, subscription)) {
                return false;
            }
            let started = clock.now_millis();
            let post = Post {
                url: &subscription.url,
                id,
                subscription: &subscription.id,
                body,
                read: false,
            };
            let keys = |now| subscription.keys(now);
            let outcome = self.sender.send(post, keys, clock).await;
            let (category, retryable) = match outcome {
                Outcome::Delivered(_) => {
                    let mut live = subscription.live();
                    live.last_delivery_at = Some(clock.now_millis());
                    live.last_error = None;
                    return true;
                }
                Outcome::Failed {
                    category,
                    retryable,
                } => (category, retryable),
            };
            subscription.live().last_error = Some(category);
            if !retryable || attempt == MAX_ATTEMPTS {
                break;
            }
            // Counted from the attempt's start, so a slow endpoint does not
            // stretch the time.
            let next = started + (FIRST_RETRY_MS << (attempt - 1));
            if let Ok(wait @ 1..) = u64::try_from(next - clock.now_millis()) {
                clock.sleep(Duration::from_millis(wait)).await;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// The replay compares ids by where they appear; here they are compared
    /// as they are with what upstream answered and sent.
    #[test]
    fn ids_are_upstreams() {
        let recorded = include_str!("../../tests/fixtures/wire/webhooks.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let mut asked = HashMap::new();
        let (mut subscriptions, mut deliveries) = (0, 0);
        for step in recorded["steps"].as_array().unwrap() {
            let label = step["label"].as_str().unwrap_or_default();
            if step["op"] == "start" {
                asked.insert(label, &step["request"]["body"]["params"]);
            }
            if let Some(id) = step["response"]["body"]["result"]["id"].as_str() {
                let params = asked[label];
                let url = params["delivery"]["url"].as_str().unwrap();
                let mut url = Url::parse(url).unwrap();
                url.set_fragment(None);
                let name = params["name"].as_str().unwrap();
                let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
                let ours = subscription_id("session-talia", &url, name, &arguments);
                assert_eq!(ours, id, "{label}");
                subscriptions += 1;
            }
            for request in step["requests"].as_array().into_iter().flatten() {
                let body: Value = serde_json::from_str(request["body"].as_str().unwrap()).unwrap();
                let Some(milestone) = body["data"]["id"].as_str() else {
                    continue;
                };
                let subscription = request["headers"]["x-mcp-subscription-id"].as_str();
                let event = Sha256::digest(milestone.as_bytes());
                let event = format!("evt_{}", &URL_SAFE_NO_PAD.encode(event)[..22]);
                let ours = delivery_id(subscription.unwrap(), &event);
                assert_eq!(body["eventId"], ours.as_str());
                assert_eq!(request["headers"]["webhook-id"], ours.as_str());
                deliveries += 1;
            }
        }
        assert!(subscriptions > 20 && deliveries > 10);
    }
}
