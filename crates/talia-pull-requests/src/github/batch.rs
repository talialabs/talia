//! Summaries asked for at the same moment in one request (`summaryResolver`,
//! `GitHubPullRequestApi.ts`), so that the sync of many linked pull requests
//! costs little of the quota.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;

use super::summary::{OPERATION, asked, found, missing, number_of};
use super::{
    Context, Credential, GitHub, GitHubError, GraphQlAnswer, GraphQlRequest, normalize_host,
};
use crate::repository::Locator;

/// Four requests of 25 took upstream 2.1 seconds, one of 100 took 5.2.
const PER_REQUEST: usize = 25;
/// Reads that start together reach this point a little apart.
const WINDOW: Duration = Duration::from_millis(10);

struct Waiting {
    repository: Locator,
    number: i32,
    answer: oneshot::Sender<Result<Value, GitHubError>>,
}

/// Who waits for the next request, per host and credential.
#[derive(Default)]
pub(super) struct Batches(Mutex<HashMap<String, Vec<Waiting>>>);

impl Batches {
    /// Whether it is the first one, whose turn the request is.
    fn join(&self, key: &str, waiting: Waiting) -> bool {
        let mut batches = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let batch = batches.entry(key.to_owned()).or_default();
        batch.push(waiting);
        batch.len() == 1
    }

    fn take(&self, key: &str) -> Vec<Waiting> {
        let mut batches = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        batches.remove(key).unwrap_or_default()
    }
}

impl GitHub {
    /// [`GitHub::pull_request_summary`] for the background: those asked for in
    /// the same moment share a request, and one that is missing fails alone.
    pub async fn batched_summary(
        &self,
        repository: &Locator,
        number: u64,
    ) -> Result<Value, GitHubError> {
        let host = normalize_host(&repository.host);
        let Some(number) = number_of(number) else {
            return Err(missing(&host, false));
        };
        let name = repository.name_with_owner();
        let credential = self.credential(&host, Some(&name)).await?;
        let key = format!("{host}\0{}", credential.fingerprint);
        let (answer, read) = oneshot::channel();
        let waiting = Waiting {
            repository: repository.clone(),
            number,
            answer,
        };
        if self.0.batches.join(&key, waiting) {
            // On its own, as whoever came first may give up.
            let github = self.clone();
            let host = host.clone();
            tokio::spawn(async move {
                github.0.clock.sleep(WINDOW).await;
                github
                    .ask(&host, &credential, github.0.batches.take(&key))
                    .await;
            });
        }
        let gone = || GitHubError::Response {
            host: host.clone(),
            operation: OPERATION.to_owned(),
            status: 0,
            errors: vec!["The request was given up.".to_owned()],
            types: Vec::new(),
        };
        read.await.unwrap_or_else(|_| Err(gone()))
    }

    async fn ask(&self, host: &str, credential: &Credential, mut waiting: Vec<Waiting>) {
        let mut requests = Vec::new();
        while !waiting.is_empty() {
            let rest = waiting.split_off(waiting.len().min(PER_REQUEST));
            requests.push(self.ask_some(host, credential, waiting));
            waiting = rest;
        }
        join_all(requests).await;
    }

    async fn ask_some(&self, host: &str, credential: &Credential, waiting: Vec<Waiting>) {
        let context = Context {
            pinned: Some(credential),
            ..Context::new(host, OPERATION)
        };
        match self.graphql(&context, request(host, &waiting)).await {
            Ok(answer) => {
                for (at, one) in waiting.into_iter().enumerate() {
                    // Nobody may be waiting any more.
                    let _ = one.answer.send(answer_of(&answer, at, host));
                }
            }
            Err(error) => {
                for one in waiting {
                    let _ = one.answer.send(Err(error.clone()));
                }
            }
        }
    }
}

/// The question for one pull request, once for each under a name of its own.
fn request(host: &str, waiting: &[Waiting]) -> GraphQlRequest {
    let (operation_name, one) = asked(host);
    let head = format!("query {operation_name}(");
    let parts = one
        .strip_prefix(&head)
        .and_then(|rest| rest.split_once("){rateLimit{cost} "))
        .and_then(|(variables, rest)| {
            let (body, fragment) = rest.split_once("}fragment ")?;
            Some((variables, body, fragment))
        });
    let mut query = one.to_owned();
    if let Some((variables, body, fragment)) = parts {
        let each = |part: &str, between: &str| {
            let parts: Vec<String> = (0..waiting.len())
                .map(|at| part.replace("_0_", &format!("_{at}_")))
                .collect();
            parts.join(between)
        };
        query = head;
        // Writing to a string cannot fail.
        let _ = write!(
            query,
            "{}){{rateLimit{{cost}} {}}}fragment {fragment}",
            each(variables, ""),
            each(body, ""),
        );
    }
    let mut variables = Map::new();
    for (at, one) in waiting.iter().enumerate() {
        variables.insert(format!("_{at}_owner"), json!(one.repository.owner));
        variables.insert(format!("_{at}_name"), json!(one.repository.name));
        variables.insert(format!("_{at}_number"), json!(one.number));
    }
    GraphQlRequest {
        query,
        operation_name: operation_name.to_owned(),
        variables: Value::Object(variables),
        max_bytes: None,
        timeout: None,
    }
}

/// What the answer says of the pull request at `at`. Errors that name none
/// are everyone's.
fn answer_of(answer: &GraphQlAnswer, at: usize, host: &str) -> Result<Value, GitHubError> {
    let name = format!("_{at}_repository");
    let of_this = |path: &Option<Vec<Value>>| match path.as_deref() {
        Some([first, ..]) => *first == name,
        _ => true,
    };
    let problems = answer.problems.iter();
    let own = GraphQlAnswer {
        data: Value::Null,
        problems: problems
            .filter(|it| of_this(&it.path))
            .cloned()
            .map(|mut it| {
                // By the name it has when it is asked for alone.
                if let Some(first) = it.path.as_mut().and_then(|path| path.first_mut()) {
                    *first = json!("repository");
                }
                it
            })
            .collect(),
        date: answer.date,
        status: answer.status,
        host: answer.host.clone(),
        operation: answer.operation.clone(),
        credential: answer.credential,
        account: answer.account.clone(),
    };
    match own.error() {
        Some(error) => Err(error),
        None => found(answer.data.get(&name), host),
    }
}
