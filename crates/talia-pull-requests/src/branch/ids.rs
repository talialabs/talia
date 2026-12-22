//! Whether two names are one repository, as after a rename (`sameRepository`,
//! `GitHubSourceControlProvider.ts`).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use crate::github::{Context, GitHub, RestRequest};
use crate::remote::encode_component;

const TTL: i64 = 10 * 60_000;
const FAILURE_TTL: i64 = 30_000;
const CAPACITY: usize = 64;

/// By host and `owner/name`: the id, if it could be read, and until when.
type Known = HashMap<(String, String), (Option<i64>, i64)>;

pub(super) struct RepositoryIds {
    github: GitHub,
    known: Mutex<Known>,
}

impl RepositoryIds {
    pub fn new(github: GitHub) -> Self {
        Self {
            github,
            known: Mutex::default(),
        }
    }

    async fn id(&self, host: &str, repository: &str) -> Option<i64> {
        let key = (host.to_owned(), repository.to_owned());
        let now = self.github.clock().now_millis();
        {
            let known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((id, expires)) = known.get(&key)
                && *expires > now
            {
                return *id;
            }
        }
        let (owner, name) = repository.split_once('/')?;
        let path = format!(
            "repos/{}/{}",
            encode_component(owner),
            encode_component(name)
        );
        let context = Context::new(host, "getRepository")
            .repository(repository)
            .interactive(true);
        let answer = self.github.rest(&context, RestRequest::get(path)).await;
        let id = answer
            .ok()
            .and_then(|answer| answer.json())
            .and_then(|body| body.get("id").and_then(Value::as_i64));
        let ttl = if id.is_some() { TTL } else { FAILURE_TTL };
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if known.len() >= CAPACITY {
            known.clear();
        }
        known.insert(key, (id, self.github.clock().now_millis() + ttl));
        id
    }

    /// False when either cannot be read.
    pub async fn same(&self, host: &str, left: &str, right: &str) -> bool {
        match self.id(host, left).await {
            Some(left) => self.id(host, right).await == Some(left),
            None => false,
        }
    }
}
