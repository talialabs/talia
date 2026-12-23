//! Where a command that changes something sends it (upstream's `changeState`):
//! the running server, or, when none runs, the same HTTP API in this process,
//! over the data, while this process holds its owner lock.
//!
//! **What deletes**: after a change made without a server, the record
//! `userdata/server-runtime.json` that a killed server left is removed. That is
//! done only while this process owns the data, so no server can have just
//! written it.

use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request};
use talia_app::{Reason, ServerOptions};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_store::Store;
use tower_service::Service as _;

use crate::Around;
use crate::failure::Failure;
use crate::http::{self, Answer, HttpError};
use crate::server::{self, Purpose};

/// Upstream's limit on one request to the server.
const REPLY: Duration = Duration::from_secs(30);
/// The exit code for data that something else holds (`EX_CONFIG`).
const BUSY: u8 = 78;

/// A server's HTTP API over data that no server runs on, in this process.
pub struct Local {
    pub routes: Router,
    /// Closes the database and gives up its lock. Awaited after `routes` is
    /// gone.
    pub close: Pin<Box<dyn Future<Output = ()>>>,
}

#[derive(Debug)]
pub enum LocalError {
    /// A server holds the data.
    Running(String),
    Failed(String),
}

pub type Opening = Pin<Box<dyn Future<Output = Result<Local, LocalError>>>>;
pub type OpenLocal = dyn Fn(ServerOptions) -> Opening + Send + Sync;

/// The database alone, of data that no server runs on: folders made, owner lock
/// held until it is closed, migrated as a start does.
pub type OpeningData = Pin<Box<dyn Future<Output = Result<Store, LocalError>>>>;
pub type OpenData = dyn Fn(ServerOptions) -> OpeningData + Send + Sync;

pub(crate) enum Change {
    /// The running server, at this origin.
    Server {
        origin: String,
    },
    Local {
        routes: Router,
    },
}

fn refused(origin: &str) -> Failure {
    Failure::new(format!(
        "The talia server at {origin} is running but refused the connection, so nothing was \
         changed. Retry, or restart the server and retry."
    ))
}

fn no_reply(origin: &str) -> Failure {
    Failure::new(format!(
        "The talia server at {origin} did not reply, so the change may or may not have been made. \
         Check the current state before you retry."
    ))
}

impl Change {
    pub(crate) async fn request(
        &mut self,
        around: &Around,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Vec<u8>>,
    ) -> Result<Answer, Failure> {
        match self {
            Self::Server { origin } => {
                let clock = &*around.env.clock;
                let sent = http::request(clock, origin, method, path, headers, body);
                match talia_prims::timeout(&*around.env.clock, REPLY, sent).await {
                    Some(Ok(answer)) => Ok(answer),
                    Some(Err(HttpError::NotConnected(_))) => Err(refused(origin)),
                    Some(Err(HttpError::NoReply(_))) | None => Err(no_reply(origin)),
                }
            }
            Self::Local { routes } => in_process(routes, method, path, headers, body).await,
        }
    }
}

async fn in_process(
    routes: &mut Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<Answer, Failure> {
    let failed = |error: &dyn std::fmt::Display| Failure::new(format!("The request: {error}"));
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request
        .body(Body::from(body.unwrap_or_default()))
        .map_err(|error| failed(&error))?;
    let Ok(()) = poll_fn(|context| {
        <Router as tower_service::Service<Request<Body>>>::poll_ready(routes, context)
    })
    .await;
    let Ok(response) = routes.call(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let reason = response.extensions().get::<Reason>().map(|it| it.0.clone());
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .map_err(|error| failed(&error))?;
    Ok(Answer {
        status,
        headers,
        body: body.to_vec(),
        reason,
    })
}

pub(crate) fn record(base_dir: &Path) -> PathBuf {
    base_dir.join("userdata/server-runtime.json")
}

/// Runs `work` against the server or the data itself, with a session that has
/// `scopes` and ends with the command.
pub(crate) async fn change<T, F>(
    around: &Around,
    base_dir: &Path,
    label: &str,
    scopes: &[Scope],
    work: impl FnOnce(Change, String) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let purpose = Purpose::Client(label, scopes);
    let running = server::running(base_dir);
    if let Some(running) = &running
        && http::reachable(&*around.env.clock, &running.origin).await
    {
        let origin = running.origin.clone();
        return server::signed_in(around, base_dir, purpose, |token, mut stop| async move {
            stop.or(work(Change::Server { origin }, token)).await
        })
        .await;
    }
    // Watched for before the data is opened, which takes over these signals.
    let stop = server::Stop::watch()?;
    let local = match (around.local)(server::options(around, base_dir)).await {
        Ok(local) => local,
        Err(LocalError::Running(message)) => {
            return Err(match running {
                Some(running) => refused(&running.origin),
                // As upstream: the data is busy, and a retry may work.
                None => Failure {
                    message,
                    code: BUSY,
                },
            });
        }
        Err(LocalError::Failed(message)) => return Err(Failure::new(message)),
    };
    // Whoever wrote a record is gone, since this holds the lock now. Left there,
    // its port could be another program's by the time a next command reads it.
    let _ = std::fs::remove_file(record(base_dir));
    let routes = local.routes;
    let done = server::signed_in_watched(
        around,
        base_dir,
        purpose,
        stop,
        |token, mut stop| async move { stop.or(work(Change::Local { routes }, token)).await },
    )
    .await;
    local.close.await;
    done
}
