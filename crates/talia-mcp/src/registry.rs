//! The credentials agents present at `/mcp` (`McpSessionRegistry.ts`).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use talia_kernel::Env;
use talia_model::{ProviderInstanceId, ThreadId};
use talia_prims::Random;
use talia_provider::{McpCapability, Secret};

/// A token nobody used for this long stops working. The endpoint has no other
/// sign-in in front of it.
const LIVENESS_WINDOW_MILLIS: i64 = 24 * 60 * 60 * 1000;

const EVERY_THREAD_MAY: [McpCapability; 4] = [
    McpCapability::Orchestration,
    McpCapability::Worktree,
    McpCapability::PullRequests,
    McpCapability::Issues,
];

/// Whom a credential stands for (`McpInvocationScope`, as it is issued).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// Upstream's `providerSessionId` and `requestNamespace`.
    pub credential_id: String,
    pub thread_id: ThreadId,
    pub instance_id: ProviderInstanceId,
    pub subagent: bool,
    pub capabilities: BTreeSet<McpCapability>,
    pub issued_at: i64,
}

#[derive(Clone, Copy)]
struct Alive {
    wall: i64,
    monotonic: Duration,
}

impl Alive {
    /// The larger reading wins: setting the wall clock back cannot extend a
    /// token, and time the machine slept through counts.
    fn idle_millis(self, now: Self) -> i64 {
        let monotonic = now.monotonic.saturating_sub(self.monotonic).as_millis();
        (now.wall - self.wall).max(i64::try_from(monotonic).unwrap_or(i64::MAX))
    }

    fn renewed(self, now: Self) -> Self {
        Self {
            wall: now.wall,
            monotonic: self.monotonic.max(now.monotonic),
        }
    }
}

struct Record {
    grant: Arc<Grant>,
    last_alive: Alive,
    /// Set when a request finds the token idle; only [`Registry::touch`], a
    /// turn the server started itself, clears it.
    expired: bool,
}

pub struct Registry {
    env: Env,
    random: Arc<dyn Random>,
    /// By the SHA-256 of the token.
    records: Mutex<HashMap<[u8; 32], Record>>,
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl Registry {
    pub fn new(env: Env, random: Arc<dyn Random>) -> Self {
        Self {
            env,
            random,
            records: Mutex::default(),
        }
    }

    fn records(&self) -> MutexGuard<'_, HashMap<[u8; 32], Record>> {
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> Alive {
        Alive {
            wall: self.env.clock.now_millis(),
            monotonic: self.env.clock.monotonic(),
        }
    }

    /// A new credential and its token.
    pub fn issue(
        &self,
        thread_id: &ThreadId,
        instance_id: &ProviderInstanceId,
        capabilities: &BTreeSet<McpCapability>,
        subagent: bool,
    ) -> (Arc<Grant>, Secret) {
        let now = self.now();
        let mut bytes = [0; 32];
        self.random.fill(&mut bytes);
        let token = URL_SAFE_NO_PAD.encode(bytes);
        let grant = Arc::new(Grant {
            credential_id: self.env.uuids.v4(),
            thread_id: thread_id.clone(),
            instance_id: instance_id.clone(),
            subagent,
            capabilities: EVERY_THREAD_MAY
                .into_iter()
                .chain(capabilities.iter().copied())
                .collect(),
            issued_at: now.wall,
        });
        let record = Record {
            grant: Arc::clone(&grant),
            last_alive: now,
            expired: false,
        };
        self.records().insert(hash(&token), record);
        (grant, Secret::new(token))
    }

    /// Whom a presented token stands for. Using it keeps it alive.
    pub fn resolve(&self, token: &str) -> Option<Arc<Grant>> {
        if token.is_empty() {
            return None;
        }
        let now = self.now();
        let mut records = self.records();
        let record = records.get_mut(&hash(token))?;
        if record.expired {
            return None;
        }
        if record.last_alive.idle_millis(now) > LIVENESS_WINDOW_MILLIS {
            record.expired = true;
            return None;
        }
        record.last_alive = record.last_alive.renewed(now);
        Some(Arc::clone(&record.grant))
    }

    /// The thread's agent works: its token is good again even if it had
    /// expired, since the process cannot be given another.
    pub fn touch(&self, thread_id: &ThreadId) {
        let now = self.now();
        for record in self.records().values_mut() {
            if record.grant.thread_id == *thread_id {
                record.last_alive = record.last_alive.renewed(now);
                record.expired = false;
            }
        }
    }

    pub fn revoke(&self, credential_id: &str) {
        self.records()
            .retain(|_, record| record.grant.credential_id != credential_id);
    }

    pub fn revoke_thread(&self, thread_id: &ThreadId) {
        self.records()
            .retain(|_, record| record.grant.thread_id != *thread_id);
    }
}
