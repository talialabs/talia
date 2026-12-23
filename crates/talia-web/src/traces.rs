//! `POST /api/observability/v1/traces`, where the web app sends its own spans.
//! Only a signed-in client that may operate gets to send them, and a batch is
//! answered as upstream's route and its decompression middleware answer it
//! (`http.ts:755-812`). What becomes of it is [`BrowserSpans`]'s.

use std::io::Read as _;
use std::sync::{Arc, OnceLock};

use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use flate2::bufread::{GzDecoder, ZlibDecoder};
use serde::de::IgnoredAny;
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;
use tokio::sync::Mutex;

use crate::reply;

pub(crate) const PATH: &str = "/api/observability/v1/traces";

/// What a compressed batch may unpack to (`API_MAX_BODY_BYTES`).
const UNPACKED: usize = 1024 * 1024;
/// What is read of a batch as it is sent. Upstream has no limit of its own here.
const SENT: usize = 4 * 1024 * 1024;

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

/// The JSON a body holds; an empty body holds none. It is only checked, so that
/// a batch of many small objects takes no more memory than its bytes.
async fn batch(codings: &[Coding], body: Body) -> Result<Vec<u8>, StatusCode> {
    // What is over the bound stays unread, and a client that left hears nothing.
    let sent = axum::body::to_bytes(body, SENT)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let mut text = Vec::from(sent);
    for coding in codings.iter().rev() {
        text = unpack(*coding, &text)?;
    }
    if !text.is_empty() {
        talia_json::from_slice::<IgnoredAny>(&text).map_err(|_| StatusCode::BAD_REQUEST)?;
    }
    Ok(text)
}

type Take = Arc<dyn Fn(&[u8]) + Send + Sync>;

#[derive(Default)]
struct Taker {
    take: OnceLock<Take>,
    /// Batches are taken one at a time: those that wait hold their bytes, not
    /// all that is read from them.
    turn: Mutex<()>,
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

    async fn arrived(&self, batch: Vec<u8>) {
        let Some(take) = self.0.take.get().map(Arc::clone) else {
            return;
        };
        let _turn = self.0.turn.lock().await;
        // A batch that brought the work down is still answered as taken.
        let _ = tokio::task::spawn_blocking(move || take(&batch)).await;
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
    match batch(&codings, body).await {
        Ok(batch) => {
            spans.arrived(batch).await;
            StatusCode::NO_CONTENT.into_response()
        }
        Err(status) => status.into_response(),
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
