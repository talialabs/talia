//! An answer before the two layers upstream puts around every route: CORS
//! (`http.ts:600-640`, `httpCors.ts`) and compression.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::{Body as AxumBody, Bytes, HttpBody as _};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use futures_util::stream::BoxStream;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::compress::{self, Algorithm};

/// Files above this go out uncompressed, so no download is held in memory.
const MAX_COMPRESSED_FILE: u64 = 16 * 1024 * 1024;

const ALLOW_HEADERS: &str = "authorization,b3,traceparent,content-type,content-encoding,dpop,\
if-none-match,if-modified-since,range,x-t3-orchestration-protocol";
pub(crate) const EXPOSE_HEADERS: &str = "etag,content-range,content-encoding";

pub(crate) enum Body {
    Empty,
    Bytes(Bytes),
    File {
        path: PathBuf,
        offset: u64,
        len: u64,
    },
    /// A file that was checked as this descriptor.
    Open {
        file: std::fs::File,
        offset: u64,
        len: u64,
    },
    /// Passed through as it arrives. Its length, if the answer names one, is
    /// already among the headers.
    Stream(BoxStream<'static, std::io::Result<Vec<u8>>>),
}

pub(crate) struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
    /// Set for files whose compressed bytes are worth keeping.
    pub keep_compressed: Option<(PathBuf, String)>,
}

pub(crate) type Kept = Arc<Mutex<HashMap<(PathBuf, String, Algorithm), Bytes>>>;

impl Reply {
    pub(crate) fn empty(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Body::Empty,
            keep_compressed: None,
        }
    }

    pub(crate) fn text(status: StatusCode, text: impl Into<String>) -> Self {
        let mut reply = Self::empty(status);
        reply.set(header::CONTENT_TYPE, "text/plain");
        reply.body = Body::Bytes(Bytes::from(text.into()));
        reply
    }

    pub(crate) fn not_found() -> Self {
        Self::text(StatusCode::NOT_FOUND, "Not Found")
    }

    /// A value that is not a legal header is left out.
    pub(crate) fn set(&mut self, name: HeaderName, value: &str) -> &mut Self {
        if let Ok(value) = HeaderValue::from_bytes(value.as_bytes()) {
            self.headers.insert(name, value);
        }
        self
    }

    fn len(&self) -> u64 {
        match &self.body {
            Body::Empty | Body::Stream(_) => 0,
            Body::Bytes(bytes) => bytes.len() as u64,
            Body::File { len, .. } | Body::Open { len, .. } => *len,
        }
    }

    /// Which algorithm applies, adding `Vary` where a different request
    /// header could have had another answer.
    fn negotiate(&mut self, accept_encoding: Option<&str>) -> Option<Algorithm> {
        if matches!(self.status.as_u16(), 0..200 | 204 | 206 | 304)
            || self.headers.contains_key(header::CONTENT_ENCODING)
            || matches!(self.body, Body::Empty | Body::Stream(_))
        {
            return None;
        }
        let kind = self.headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
        if !compress::compressible(kind) {
            return None;
        }
        self.set(header::VARY, "Accept-Encoding");
        let algorithm = compress::negotiate(accept_encoding?)?;
        let size = self.len();
        let too_large = matches!(self.body, Body::File { .. } | Body::Open { .. })
            && size > MAX_COMPRESSED_FILE;
        (size >= compress::MIN_SIZE && !too_large).then_some(algorithm)
    }

    /// Adds the CORS headers, compresses, and makes the response.
    pub(crate) async fn send(
        mut self,
        method: &Method,
        request: &HeaderMap,
        kept: &Kept,
    ) -> Response {
        add_cors(&mut self.headers);
        let accept = request
            .get(header::ACCEPT_ENCODING)
            .and_then(|value| value.to_str().ok());
        let head = method == Method::HEAD;
        if let Some(algorithm) = self.negotiate(accept) {
            if let Some(etag) = self.headers.get(header::ETAG).and_then(|v| v.to_str().ok())
                && !etag.starts_with("W/")
            {
                let weak = format!("W/{etag}");
                self.set(header::ETAG, &weak);
            }
            self.set(header::CONTENT_ENCODING, algorithm.name());
            self.headers.remove(header::CONTENT_LENGTH);
            if head {
                return self.finish(AxumBody::empty(), None);
            }
            match self.compressed(algorithm, kept).await {
                Ok(bytes) => return self.finish(AxumBody::from(bytes), None),
                Err(error) => return read_failed(&error),
            }
        }
        let length = match self.body {
            Body::Empty | Body::Stream(_) => None,
            _ => Some(self.len()),
        };
        if head {
            return self.finish(AxumBody::empty(), length);
        }
        let body = match std::mem::replace(&mut self.body, Body::Empty) {
            Body::Empty => AxumBody::empty(),
            Body::Bytes(bytes) => AxumBody::from(bytes),
            Body::Stream(chunks) => AxumBody::from_stream(chunks),
            Body::File { path, offset, len } => match tokio::fs::File::open(path).await {
                Ok(file) => match file_stream(file, offset, len).await {
                    Ok(body) => body,
                    Err(error) => return read_failed(&error),
                },
                Err(error) => return read_failed(&error),
            },
            Body::Open { file, offset, len } => {
                match file_stream(tokio::fs::File::from_std(file), offset, len).await {
                    Ok(body) => body,
                    Err(error) => return read_failed(&error),
                }
            }
        };
        self.finish(body, length)
    }

    async fn compressed(&mut self, algorithm: Algorithm, kept: &Kept) -> std::io::Result<Bytes> {
        let key = self
            .keep_compressed
            .take()
            .map(|(path, etag)| (path, etag, algorithm));
        if let Some(key) = &key
            && let Some(bytes) = kept.lock().unwrap_or_else(PoisonError::into_inner).get(key)
        {
            return Ok(bytes.clone());
        }
        let plain = match std::mem::replace(&mut self.body, Body::Empty) {
            // A stream is never negotiated for compression.
            Body::Empty | Body::Stream(_) => Bytes::new(),
            Body::Bytes(bytes) => bytes,
            Body::File { path, offset, len } => {
                read_part(tokio::fs::File::open(path).await?, offset, len).await?
            }
            Body::Open { file, offset, len } => {
                read_part(tokio::fs::File::from_std(file), offset, len).await?
            }
        };
        let bytes = tokio::task::spawn_blocking(move || algorithm.compress(&plain))
            .await
            .map_err(std::io::Error::other)??;
        let bytes = Bytes::from(bytes);
        if let Some(key) = key {
            kept.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, bytes.clone());
        }
        Ok(bytes)
    }

    fn finish(mut self, body: AxumBody, length: Option<u64>) -> Response {
        if let Some(length) = length {
            self.headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        }
        let mut response = Response::new(body);
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers;
        response
    }
}

pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|kind| kind.starts_with("application/json"))
}

/// [`Reply::send`] for an answer already made. One of unknown length goes out
/// without a length.
pub(crate) async fn around(response: Response, method: &Method, request: &HeaderMap) -> Response {
    let (parts, body) = response.into_parts();
    let streamed = body.size_hint().exact().is_none();
    let mut reply = Reply::empty(parts.status);
    reply.headers = parts.headers;
    match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => reply.body = Body::Bytes(bytes),
        Err(error) => {
            tracing::error!(%error, "could not read a route's answer");
            reply = Reply::empty(StatusCode::INTERNAL_SERVER_ERROR);
        }
    }
    let mut response = reply.send(method, request, &Kept::default()).await;
    // A new response: what the route said beside the wire stays with it.
    response.extensions_mut().extend(parts.extensions);
    if !streamed {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, AxumBody::from_stream(body.into_data_stream()))
}

fn read_failed(error: &std::io::Error) -> Response {
    tracing::error!(%error, "could not read a file to serve");
    let mut response = Response::new(AxumBody::from("Internal Server Error"));
    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    add_cors(response.headers_mut());
    response
}

async fn read_part(mut file: tokio::fs::File, offset: u64, len: u64) -> std::io::Result<Bytes> {
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut data = Vec::new();
    file.take(len).read_to_end(&mut data).await?;
    Ok(Bytes::from(data))
}

async fn file_stream(
    mut file: tokio::fs::File,
    offset: u64,
    len: u64,
) -> std::io::Result<AxumBody> {
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let chunks = futures_util::stream::try_unfold(file.take(len), |mut reader| async move {
        let mut chunk = vec![0; 64 * 1024];
        let read = reader.read(&mut chunk).await?;
        chunk.truncate(read);
        Ok::<_, std::io::Error>((read > 0).then(|| (Bytes::from(chunk), reader)))
    });
    Ok(AxumBody::from_stream(chunks))
}

/// Upstream answers every origin; a session is what protects the API.
pub(crate) fn add_cors(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(EXPOSE_HEADERS),
    );
}

pub(crate) fn remove_cors(headers: &mut HeaderMap) {
    headers.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    headers.remove(header::ACCESS_CONTROL_EXPOSE_HEADERS);
}

/// The answer to any `OPTIONS` request.
pub(crate) fn preflight() -> Response {
    let mut response = Response::new(AxumBody::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    add_cors(headers);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(ALLOW_HEADERS),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}
