//! `POST /api/observability/v1/traces`, where the web app sends its own spans.
//! Only a signed-in client that may operate gets to send them, and a batch is
//! answered as upstream's route and its decompression middleware answer it
//! (`http.ts:755-812`). What becomes of it is [`BrowserSpans`]'s.

use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use axum::body::{Body, Bytes};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use flate2::bufread::{GzDecoder, ZlibDecoder};
use serde::de::IgnoredAny;
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;
use tokio::sync::{Mutex, Semaphore};

use crate::reply;

pub(crate) const PATH: &str = "/api/observability/v1/traces";

/// What a compressed batch may unpack to (`API_MAX_BODY_BYTES`).
const UNPACKED: usize = 1024 * 1024;
/// What is read of a batch as it is sent. Upstream has no limit of its own here.
const SENT: usize = 4 * 1024 * 1024;
/// Batches that have been read and are worked on or wait for their turn. Each
/// waiting one holds its bytes, so more are sent away to try again.
const PLACES: usize = 8;

#[derive(Clone, Copy)]
enum Coding {
    Gzip,
    Deflate,
}

/// The codings of a body in the order they were put on; `None` if one of them
/// cannot be taken off.
fn codings(headers: &HeaderMap) -> Option<Vec<Coding>> {
    let mut codings = Vec::new();
    for value in headers.get_all(header::CONTENT_ENCODING) {
        for member in value.to_str().ok()?.split(',') {
            match member.trim().to_ascii_lowercase().as_str() {
                "" | "identity" => {}
                "gzip" => codings.push(Coding::Gzip),
                "deflate" => codings.push(Coding::Deflate),
                _ => return None,
            }
        }
    }
    Some(codings)
}

/// One coding taken off, or the status that says why not.
fn unpack(coding: Coding, packed: &[u8]) -> Result<Vec<u8>, StatusCode> {
    let most = UNPACKED as u64 + 1;
    let mut plain = Vec::new();
    let read = match coding {
        Coding::Gzip => GzDecoder::new(packed).take(most).read_to_end(&mut plain),
        Coding::Deflate => ZlibDecoder::new(packed).take(most).read_to_end(&mut plain),
    };
    if plain.len() > UNPACKED {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    read.map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(plain)
}

/// The JSON a body holds; an empty body holds none. It is only checked, by a
/// reader that builds nothing from it, good or broken.
fn plain(codings: &[Coding], sent: Bytes) -> Result<Vec<u8>, StatusCode> {
    let mut text = Vec::from(sent);
    for coding in codings.iter().rev() {
        text = unpack(*coding, &text)?;
    }
    if !text.is_empty() {
        serde_json::from_slice::<IgnoredAny>(&text).map_err(|_| StatusCode::BAD_REQUEST)?;
    }
    Ok(text)
}

type Take = Arc<dyn Fn(&[u8]) + Send + Sync>;

struct Taker {
    take: OnceLock<Take>,
    /// Batches are unpacked, checked and taken one at a time, and the turn is
    /// held by the work itself: it goes on when the client leaves.
    turn: Arc<Mutex<()>>,
    places: Semaphore,
}

impl Default for Taker {
    fn default() -> Self {
        Self {
            take: OnceLock::new(),
            turn: Arc::default(),
            places: Semaphore::new(PLACES),
        }
    }
}

/// Who takes the spans the app sends of itself. The server sets it once; a
/// clone is the same one.
#[derive(Clone, Default)]
pub struct BrowserSpans(Arc<Taker>);

impl BrowserSpans {
    /// `take` gets each batch: OTLP trace data as the app wrote it, which may
    /// be any JSON, or nothing. It may take its time: it runs on a thread for
    /// blocking work, within the runtime.
    pub fn attach(&self, take: impl Fn(&[u8]) + Send + Sync + 'static) {
        let _ = self.0.take.set(Arc::new(take));
    }

    /// Takes a batch as it was sent and says what to answer.
    async fn arrived(&self, codings: Vec<Coding>, sent: Bytes) -> StatusCode {
        let Ok(_place) = self.0.places.try_acquire() else {
            tracing::warn!("too many batches of browser spans at once; one was sent back");
            return StatusCode::TOO_MANY_REQUESTS;
        };
        let turn = Arc::clone(&self.0.turn).lock_owned().await;
        let take = self.0.take.get().map(Arc::clone);
        let done = tokio::task::spawn_blocking(move || {
            let _turn = turn;
            let text = plain(&codings, sent)?;
            if let Some(take) = take {
                take(&text);
            }
            Ok(())
        });
        match done.await {
            Ok(Err(status)) => status,
            // A batch that brought the work down is still answered as taken.
            Ok(Ok(())) | Err(_) => StatusCode::NO_CONTENT,
        }
    }
}

/// Without sign-in on this server nobody may.
async fn taken(
    auth: Option<&Arc<dyn SessionCheck>>,
    spans: &BrowserSpans,
    parts: &Parts,
    body: Body,
) -> Response {
    let Some(codings) = codings(&parts.headers) else {
        let mut response = StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
        let known = HeaderValue::from_static("gzip, deflate");
        response
            .headers_mut()
            .insert(header::ACCEPT_ENCODING, known);
        return response;
    };
    let Some(auth) = auth else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(refusal) = auth
        .authenticate_for(parts, Scope::OrchestrationOperate)
        .await
    {
        return refusal;
    }
    // What is over the bound stays unread, and a client that left hears nothing.
    match axum::body::to_bytes(body, SENT).await {
        Ok(sent) => spans.arrived(codings, sent).await.into_response(),
        Err(_) => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    }
}

pub(crate) async fn receive(
    auth: Option<&Arc<dyn SessionCheck>>,
    spans: &BrowserSpans,
    parts: &Parts,
    body: Body,
) -> Response {
    let mut response = taken(auth, spans, parts, body).await;
    reply::add_cors(response.headers_mut());
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(spans: &BrowserSpans, text: &'static str) -> tokio::task::JoinHandle<StatusCode> {
        let spans = spans.clone();
        let sent = Bytes::from_static(text.as_bytes());
        tokio::spawn(async move { spans.arrived(Vec::new(), sent).await })
    }

    #[tokio::test]
    async fn the_turn_is_held_until_the_work_ends_though_the_client_left() {
        let spans = BrowserSpans::default();
        let (started, mut taken) = tokio::sync::mpsc::unbounded_channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        spans.attach(move |batch| {
            let _ = started.send(batch.to_vec());
            if batch == b"1" {
                let _ = held.lock().expect("one batch at a time").recv();
            }
        });
        let first = send(&spans, "1");
        assert_eq!(taken.recv().await.unwrap(), b"1");
        first.abort();
        assert!(first.await.is_err());
        assert!(spans.0.turn.try_lock().is_err(), "the turn was given back");

        // As many as there are places wait; one more is sent back.
        let waiting: Vec<_> = (0..PLACES).map(|_| send(&spans, "2")).collect();
        while spans.0.places.available_permits() > 0 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            send(&spans, "3").await.unwrap(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert!(taken.try_recv().is_err());
        release.send(()).unwrap();
        for one in waiting {
            assert_eq!(one.await.unwrap(), StatusCode::NO_CONTENT);
            assert_eq!(taken.recv().await.unwrap(), b"2");
        }
    }

    #[tokio::test]
    async fn what_is_not_json_is_refused_and_not_taken() {
        let spans = BrowserSpans::default();
        spans.attach(|_| panic!("it was taken"));
        for broken in ["[[0],[0]", "{", "nothing"] {
            let answer = send(&spans, broken).await.unwrap();
            assert_eq!(answer, StatusCode::BAD_REQUEST, "{broken}");
        }
    }
}
