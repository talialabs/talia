//! The links this environment made (`PeerLinks.ts`).

mod address;
mod failure;
mod pairing;
mod rows;
mod sign_in;

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::stream::{FuturesUnordered, StreamExt as _};
use hyper::{HeaderMap, Method};
use talia_app::{Environment, Need};
use talia_contracts_rpc::{
    DateTimeUtc, EnvironmentId, ExecutionEnvironmentCapabilities, ExecutionEnvironmentDescriptor,
    PeerLink, PeerLinkCreateInput, PeerLinkName, PeerLinkRemoveResult, PeerLinkStatus,
    PeerLinkSummary,
};
use talia_kernel::Env;
use talia_prims::{Clock, Random, timeout};
use talia_settings::SecretFiles;
use talia_store::Store;

pub(crate) use failure::Reason;
pub use failure::{Failure, There};
pub(crate) use pairing::For;
use rows::Stored;

use crate::transport::{Body, Transport, Unanswered};

/// What a link's session is called over there, before this environment's name.
pub(crate) const CLIENT_NAME_PREFIX: &str = "T3 Code · ";
/// How long a listing waits for an address.
const LIST_TIMEOUT: Duration = Duration::from_secs(3);

/// A link that can be used now.
pub struct Resolved {
    pub link: PeerLink,
    /// The first address that answered as the linked environment.
    pub url: String,
    pub capabilities: ExecutionEnvironmentCapabilities,
    pub(crate) token: String,
}

/// See the module. Cheap to clone.
#[derive(Clone)]
pub struct PeerLinks(Arc<Inner>);

pub(crate) struct Inner {
    pub store: Need<Store>,
    pub env: Need<Env>,
    pub environment: Need<dyn Environment>,
    pub secrets: SecretFilesSlot,
    pub random: Arc<dyn Random>,
    pub transport: Transport,
}

/// The state folder is known once the features are assembled.
pub(crate) type SecretFilesSlot = Box<dyn Fn() -> SecretFiles + Send + Sync>;

/// How long another environment's descriptor or handshake may take. One on a
/// tailnet that is waking up takes longer than this machine.
pub(crate) fn probe_timeout(origin: &str) -> Duration {
    if address::is_loopback(&address::host_of(origin)) {
        Duration::from_secs(3)
    } else {
        Duration::from_secs(10)
    }
}

/// Whether an environment holds a linked agent to its limits and keeps its
/// work within the link.
fn keeps_limits(capabilities: &ExecutionEnvironmentCapabilities) -> bool {
    capabilities.mcp_mode_limit_header == Some(true) && capabilities.link_fence == Some(true)
}

fn cannot_keep_limits(label: &str) -> Failure {
    Failure::new(
        Reason::Incompatible,
        format!(
            "{label} runs a T3 Code version that cannot keep a linked agent's limits. \
             Update it, then link again."
        ),
    )
}

pub(crate) fn expired(label: &str) -> Failure {
    Failure::new(
        Reason::Expired,
        format!("The link to {label} expired. Link it again with a new pairing code from {label}."),
    )
}

fn not_an_environment(origin: &str) -> Failure {
    Failure::new(
        Reason::NotAT3Environment,
        format!("{origin} answered, but not as a T3 Code environment this version understands."),
    )
}

fn unanswered(origin: &str, why: &Unanswered) -> Failure {
    let message = match why {
        Unanswered::Certificate(code) => {
            format!("{origin} presented a certificate this machine rejected ({code}).")
        }
        Unanswered::Connection(Some(code)) => format!("{origin} did not answer ({code})."),
        Unanswered::Connection(None) => format!("{origin} did not answer."),
    };
    Failure::new(Reason::Unreachable, message)
}

/// The first of the attempts that succeeds; the others are dropped.
async fn first<T, F: Future<Output = Option<T>>>(
    attempts: impl IntoIterator<Item = F>,
) -> Option<T> {
    let mut attempts: FuturesUnordered<F> = attempts.into_iter().collect();
    while let Some(outcome) = attempts.next().await {
        if outcome.is_some() {
            return outcome;
        }
    }
    None
}

/// Where to link, once somebody answered there.
struct Found {
    primary: String,
    peer: ExecutionEnvironmentDescriptor,
    origins: Vec<String>,
}

impl PeerLinks {
    pub(crate) fn new(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }

    /// The links for a program of this environment's user that is not its
    /// server: upstream's `environment` commands change the data themselves.
    pub fn outside_a_server(
        store: Arc<Store>,
        env: Arc<Env>,
        environment: Arc<dyn Environment>,
        state_dir: &std::path::Path,
        random: Arc<dyn Random>,
    ) -> Self {
        let state_dir = state_dir.to_owned();
        Self::new(Inner {
            store: Need::ready(store),
            env: Need::ready(env),
            environment: Need::ready(environment),
            secrets: Box::new(move || SecretFiles::new(&state_dir)),
            random,
            transport: Transport::new(|name| std::env::var(name).ok()),
        })
    }

    pub(crate) fn transport(&self) -> &Transport {
        &self.0.transport
    }

    pub(crate) fn now(&self) -> DateTimeUtc {
        talia_prims::DateTimeUtc::now(self.0.env.get().clock.as_ref()).into()
    }

    pub(crate) async fn within<F: Future>(&self, limit: Duration, work: F) -> Option<F::Output> {
        timeout(self.clock(), limit, work).await
    }

    pub(crate) fn clock(&self) -> &dyn Clock {
        self.0.env.get().clock.as_ref()
    }

    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> talia_store::Result<T> + Send + 'static,
    ) -> Result<T, Failure> {
        let read = self.0.store.get().read(work).await;
        read.map_err(Failure::from)
    }

    async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> talia_store::Result<T> + Send + 'static,
    ) -> Result<T, Failure> {
        let written = self.0.store.get().write(move |tx| work(tx)).await;
        written.map_err(Failure::from)
    }

    /// For what is only told to the user later: a failure is logged.
    async fn record(
        &self,
        work: impl FnOnce(&rusqlite::Connection) -> talia_store::Result<()> + Send + 'static,
    ) {
        // `write` has logged it.
        let _ = self.write(work).await;
    }

    async fn stored(&self, environment: &str) -> Result<Option<Stored>, Failure> {
        let environment = environment.to_owned();
        self.read(move |conn| rows::one(conn, &environment)).await
    }

    async fn secrets<T: Send + 'static>(
        &self,
        work: impl FnOnce(&SecretFiles) -> T + Send + 'static,
    ) -> Result<T, Failure> {
        let files = (self.0.secrets)();
        let done = tokio::task::spawn_blocking(move || work(&files)).await;
        done.map_err(Failure::storage)
    }

    async fn token(&self, secret: &str) -> Result<Option<String>, Failure> {
        let name = secret.to_owned();
        let read = self.secrets(move |files| files.get(&name)).await?;
        let bytes = read.map_err(Failure::storage)?;
        Ok(bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    async fn forget_token(&self, secret: &str) -> Result<(), Failure> {
        let name = secret.to_owned();
        let removed = self.secrets(move |files| files.remove(&name)).await?;
        removed.map_err(Failure::storage)
    }

    /// The environment that answers at `origin`, or why none does.
    async fn probe(&self, origin: &str) -> Result<ExecutionEnvironmentDescriptor, Failure> {
        let url = format!("{origin}/.well-known/t3/environment");
        let ask = async || {
            let transport = &self.0.transport;
            let reply = transport
                .send(Method::GET, &url, HeaderMap::new(), Body::None)
                .await
                .map_err(|why| {
                    let retry = !matches!(why, Unanswered::Certificate(_));
                    (unanswered(origin, &why), retry)
                })?;
            Some(reply)
                .filter(|reply| reply.status == 200)
                .and_then(|reply| reply.json())
                .ok_or_else(|| (not_an_environment(origin), true))
        };
        let limit = probe_timeout(origin);
        let asked = self.within(limit, async {
            match ask().await {
                // A network that drops for a moment does not make it unreachable.
                Err((_, true)) => {
                    let clock = &self.0.env.get().clock;
                    clock.sleep(Duration::from_secs(1)).await;
                    ask().await
                }
                other => other,
            }
        });
        match asked.await {
            Some(answer) => answer.map_err(|(failure, _)| failure),
            None => Err(Failure::new(
                Reason::Unreachable,
                format!(
                    "{origin} did not answer within {} seconds.",
                    limit.as_secs()
                ),
            )),
        }
    }

    /// `None` as well when somebody else answers there.
    async fn answers_as(
        &self,
        origin: &str,
        environment: &EnvironmentId,
    ) -> Option<ExecutionEnvironmentDescriptor> {
        let peer = self.probe(origin).await.ok()?;
        (peer.environment_id == *environment).then_some(peer)
    }

    /// The addresses that answer as the environment the user picked. One that
    /// answers as another never sees the pairing code.
    async fn answering_as(
        &self,
        urls: &[&str],
        environment: &EnvironmentId,
        name: &str,
    ) -> Result<Found, Failure> {
        let checks = urls.iter().map(async |url| {
            let origin = address::origin(url)?;
            // Anything on this machine may answer as the one picked.
            if address::is_loopback(&address::host_of(&origin)) {
                let message = format!("{origin} is this machine, not {name}.");
                return Err(Failure::new(Reason::Unreachable, message));
            }
            let peer = self.probe(&origin).await?;
            if peer.environment_id != *environment {
                let label = peer.label.as_str().to_owned();
                return Err(Failure {
                    reason: Reason::Unreachable,
                    message: format!("{origin} answered as another environment, {label}."),
                    answered_as: Some(label),
                    cause: None,
                    there: None,
                });
            }
            Ok((origin, peer))
        });
        let mut found: Option<Found> = None;
        let mut failures = Vec::new();
        for checked in join_all(checks).await {
            match (checked, &mut found) {
                (Err(failure), _) => failures.push(failure),
                (Ok((origin, peer)), None) => {
                    let origins = vec![origin.clone()];
                    let primary = origin;
                    found = Some(Found {
                        primary,
                        peer,
                        origins,
                    });
                }
                (Ok((origin, _)), Some(found)) => {
                    if !found.origins.contains(&origin) {
                        found.origins.push(origin);
                    }
                }
            }
        }
        found.ok_or_else(|| {
            let messages: Vec<&str> = failures.iter().map(|one| one.message.as_str()).collect();
            Failure {
                reason: Reason::Unreachable,
                message: format!(
                    "This environment could not reach {name}: {}",
                    messages.join(" ")
                ),
                answered_as: failures.iter().find_map(|one| one.answered_as.clone()),
                cause: None,
                there: None,
            }
        })
    }

    async fn answering_at(&self, urls: &[&str]) -> Result<Found, Failure> {
        let origins = urls
            .iter()
            .map(|url| address::origin(url))
            .collect::<Result<Vec<_>, _>>()?;
        let primary = origins[0].clone();
        let peer = self.probe(&primary).await?;
        Ok(Found {
            primary,
            peer,
            origins,
        })
    }

    /// This environment, as others see it.
    async fn itself(&self) -> Result<ExecutionEnvironmentDescriptor, Failure> {
        let descriptor = self.0.environment.get().descriptor().await;
        let descriptor = descriptor.map_err(Failure::storage)?;
        serde_json::from_value(descriptor).map_err(Failure::storage)
    }

    pub(crate) async fn own_label(&self) -> Result<String, Failure> {
        Ok(self.itself().await?.label.as_str().to_owned())
    }

    /// Links, or links again. `keep` leaves a link that has not expired as it
    /// is, with the code unspent; the flag says that it did.
    pub async fn link(
        &self,
        input: &PeerLinkCreateInput,
        keep: bool,
    ) -> Result<(PeerLink, bool), Failure> {
        let mut urls = vec![input.url.as_str()];
        urls.extend(
            input
                .alternate_urls
                .iter()
                .flatten()
                .map(|url| url.as_str()),
        );
        let found = match &input.expected_environment_id {
            None => self.answering_at(&urls).await?,
            Some(environment) => {
                let label = input.expected_label.as_ref().map(|label| label.as_str());
                let name = label.unwrap_or(environment.as_str());
                self.answering_as(&urls, environment, name).await?
            }
        };
        let Found {
            primary,
            peer,
            origins,
        } = found;
        let environment = peer.environment_id.clone();
        let current = self.stored(environment.as_str()).await?;
        let current = current
            .map(|stored| stored.link)
            .filter(|link| link.expires_at > self.now());
        if let Some(link) = current {
            if keep {
                return Ok((link, true));
            }
            // Anything can answer as a linked environment, so an address alone
            // renews a link where it is and never moves it.
            if input.expected_environment_id.is_none()
                && !link.urls.iter().any(|url| url.as_str() == primary)
            {
                let label = link.label;
                return Err(Failure::new(
                    Reason::PairingRejected,
                    format!(
                        "{primary} answers as {label}, which is already linked at another \
                         address. If {label} moved, forget that link first."
                    ),
                ));
            }
        }
        let itself = self.itself().await?;
        if environment == itself.environment_id {
            let message = "That address is this environment.";
            return Err(Failure::new(Reason::Self_, message));
        }
        if !keeps_limits(&peer.capabilities) {
            return Err(cannot_keep_limits(peer.label.as_str()));
        }
        let name = format!("{CLIENT_NAME_PREFIX}{}", itself.label.as_str());
        let issued = self
            .sign_in(&primary, input.access, input.pairing_code.as_str(), &name)
            .await?;
        let now = self.now();
        let until = now.epoch_millis().saturating_add(issued.lasts_millis);
        let link = PeerLink {
            environment_id: environment,
            label: peer.label.as_str().to_owned(),
            urls: origins
                .into_iter()
                .filter_map(|origin| origin.try_into().ok())
                .collect(),
            access: input.access,
            linked_at: now,
            expires_at: DateTimeUtc::from_epoch_millis(until).unwrap_or(now),
            last_reached_at: Some(now),
            last_error: None,
        };
        self.save(link.clone(), issued.token).await?;
        Ok((link, false))
    }

    /// The token gets a file of its own before the row names it, so the two
    /// change together.
    async fn save(&self, link: PeerLink, token: String) -> Result<(), Failure> {
        let mut bytes = [0; 16];
        self.0.random.fill(&mut bytes);
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let secret = format!("peer-link-{hex}");
        let environment = link.environment_id.clone();
        let stored = Stored {
            link: link.clone(),
            secret: secret.clone(),
        };
        let replaced = match self.keep(stored, &token).await {
            Ok(replaced) => replaced,
            Err(mut failure) => {
                // No row names it, so nothing would ever remove it.
                let _ = self.forget_token(&secret).await;
                // And the other one has a session whose token is nowhere.
                let urls = link.urls.iter().map(|url| url.as_str());
                let ended = self.end_there(&environment, urls, &token).await;
                failure.there = Some(There::of(ended));
                return Err(failure);
            }
        };
        if let Some(before) = replaced {
            let token = self.token(&before.secret).await.ok().flatten();
            let _ = self.forget_token(&before.secret).await;
            if let Some(token) = token {
                let urls = before.link.urls.iter().map(|url| url.as_str());
                self.end_there(&environment, urls, &token).await;
            }
        }
        Ok(())
    }

    /// The token's file, then the row that names it. Returns the row that was
    /// there before.
    async fn keep(&self, stored: Stored, token: &str) -> Result<Option<Stored>, Failure> {
        let (name, token) = (stored.secret.clone(), token.to_owned());
        self.secrets(move |files| files.set(&name, token.as_bytes()))
            .await?
            .map_err(Failure::storage)?;
        self.write(move |conn| {
            let before = rows::one(conn, stored.link.environment_id.as_str())?;
            rows::upsert(conn, &stored)?;
            Ok(before)
        })
        .await
    }

    /// Asks the other environment to end the session of a token. Best effort:
    /// one that is gone lets it expire.
    async fn end_there(
        &self,
        environment: &EnvironmentId,
        urls: impl Iterator<Item = &str>,
        token: &str,
    ) -> bool {
        let attempts = urls.map(async |url| {
            // An address can change hands; only the linked one sees the token.
            self.answers_as(url, environment).await?;
            let form = Body::Form(vec![("token", token.to_owned())]);
            let address = format!("{url}/oauth/mcp/revoke");
            let asked = self.0.transport.post(&address, form);
            let reply = self.within(probe_timeout(url), asked).await?.ok()?;
            (reply.status == 200).then_some(())
        });
        first(attempts).await.is_some()
    }

    /// Names follow the machine's, so a link takes the one its address says.
    async fn with_label(&self, mut link: PeerLink, label: &str) -> PeerLink {
        if link.label != label {
            link.label = label.to_owned();
            let (id, label) = (link.environment_id.clone(), label.to_owned());
            self.record(move |conn| rows::set_label(conn, id.as_str(), &label))
                .await;
        }
        link
    }

    async fn with_status(&self, link: PeerLink, now: DateTimeUtc) -> PeerLinkSummary {
        let (link, status) = if link.expires_at <= now {
            (link, PeerLinkStatus::Expired)
        } else {
            let asked = link
                .urls
                .iter()
                .map(|url| self.answers_as(url.as_str(), &link.environment_id));
            match self.within(LIST_TIMEOUT, first(asked)).await.flatten() {
                None => (link, PeerLinkStatus::Unreachable),
                Some(peer) => {
                    let link = self.with_label(link, peer.label.as_str()).await;
                    (link, PeerLinkStatus::Reachable)
                }
            }
        };
        PeerLinkSummary {
            environment_id: link.environment_id,
            label: link.label,
            urls: link.urls,
            access: link.access,
            linked_at: link.linked_at,
            expires_at: link.expires_at,
            last_reached_at: link.last_reached_at,
            last_error: link.last_error,
            status,
        }
    }

    pub async fn list(&self) -> Result<Vec<PeerLinkSummary>, Failure> {
        let links = self.read(rows::all).await?;
        let now = self.now();
        Ok(join_all(
            links
                .into_iter()
                .map(|stored| self.with_status(stored.link, now)),
        )
        .await)
    }

    /// The names of the links that have not expired, without asking anybody.
    pub(crate) async fn names(&self) -> Result<Vec<PeerLinkName>, Failure> {
        let now = self.now();
        let links = self.read(rows::all).await?;
        Ok(links
            .into_iter()
            .map(|stored| stored.link)
            .filter(|link| link.expires_at > now)
            .map(|link| PeerLinkName {
                environment_id: link.environment_id,
                label: link.label,
            })
            .collect())
    }

    /// The stored link, whether or not it still works.
    pub(crate) async fn get(&self, environment: &str) -> Result<Option<PeerLink>, Failure> {
        Ok(self.stored(environment).await?.map(|stored| stored.link))
    }

    /// Forgets the link here first, then asks the other one to end it.
    pub async fn unlink(
        &self,
        environment: &EnvironmentId,
    ) -> Result<PeerLinkRemoveResult, Failure> {
        let id = environment.clone();
        let removed = self
            .write(move |conn| rows::remove(conn, id.as_str()))
            .await?;
        let mut ended = false;
        if let Some(removed) = &removed {
            // One that cannot be read is still removed.
            let token = self.token(&removed.secret).await.ok().flatten();
            let forgotten = self.forget_token(&removed.secret).await;
            if let Some(token) = token {
                let urls = removed.urls.iter().map(String::as_str);
                ended = self.end_there(environment, urls, &token).await;
            }
            // The row is gone either way, so no second try would ask there.
            if let Err(mut failure) = forgotten {
                failure.there = Some(There::of(ended));
                return Err(failure);
            }
        }
        Ok(PeerLinkRemoveResult {
            removed: removed.is_some(),
            ended_there: Some(ended),
        })
    }

    /// An address that answers as the linked environment, with the token for it.
    pub(crate) async fn resolve(&self, environment: &str) -> Result<Resolved, Failure> {
        let not_linked = || {
            Failure::new(
                Reason::UnknownLink,
                format!(
                    "This environment is not linked to {environment}. \
                     t3_environment_links lists the linked ones."
                ),
            )
        };
        let mut stored = self.stored(environment).await?.ok_or_else(not_linked)?;
        let mut token = None;
        for _ in 0..2 {
            if stored.link.expires_at <= self.now() {
                return Err(expired(&stored.link.label));
            }
            token = self.token(&stored.secret).await?;
            if token.is_some() {
                break;
            }
            // Linking again just now took the file away and named another one.
            let latest = self.stored(environment).await?.ok_or_else(not_linked)?;
            if latest.secret == stored.secret {
                break;
            }
            stored = latest;
        }
        let link = stored.link;
        let Some(token) = token else {
            let label = &link.label;
            return Err(Failure::new(
                Reason::UnknownLink,
                format!("The link to {label} lost its credential. Link it again."),
            ));
        };
        let asked = link.urls.iter().map(async |url| {
            let peer = self.answers_as(url.as_str(), &link.environment_id).await?;
            Some((url.as_str().to_owned(), peer))
        });
        let Some((url, peer)) = first(asked).await else {
            let urls: Vec<&str> = link.urls.iter().map(|url| url.as_str()).collect();
            return Err(Failure::new(
                Reason::Unreachable,
                format!("{} did not answer at {}.", link.label, urls.join(", ")),
            ));
        };
        // It may have gone back to a version from before links were fenced.
        if !keeps_limits(&peer.capabilities) {
            return Err(cannot_keep_limits(&link.label));
        }
        Ok(Resolved {
            link: self.with_label(link, peer.label.as_str()).await,
            url,
            capabilities: peer.capabilities,
            token,
        })
    }

    /// Notes how a call went, for the list.
    pub(crate) async fn record_outcome(&self, environment: &str, error: Option<&str>) {
        let (id, error, now) = (environment.to_owned(), error.map(str::to_owned), self.now());
        self.record(move |conn| rows::set_outcome(conn, &id, error.as_deref(), now))
            .await;
    }

    /// Notes that the other environment keeps the link for longer.
    pub(crate) async fn record_expiry(&self, environment: &str, until: DateTimeUtc) {
        let id = environment.to_owned();
        self.record(move |conn| rows::set_expiry(conn, &id, until))
            .await;
    }
}
