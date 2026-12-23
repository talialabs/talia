//! How long the body of a request may take to arrive: Node's `requestTimeout`,
//! which upstream leaves at its 300 seconds, so that a client that stops
//! half-way does not hold its connection for good.
//!
//! One kind of request is exempt, as upstream's: an upload over 50 MB that was
//! taken on a direct connection (`allowLongUpload`,
//! `httpResponseErrorGuard.ts`). Whoever takes it lifts the request's
//! [`BodyDeadline`]; its own limit is then on how long nothing arrives.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyper::body::{Frame, SizeHint};
use talia_app::BodyDeadline;
use talia_prims::Clock;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// A body that fails once the clock has run out before it was all in.
struct Timed {
    body: Body,
    /// The clock's sleep; `None` once it has run out.
    deadline: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    switch: BodyDeadline,
    late: Arc<AtomicBool>,
}

impl HttpBody for Timed {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        if !this.body.is_end_stream() && !this.switch.lifted() {
            let Some(deadline) = this.deadline.as_mut() else {
                return Poll::Ready(None);
            };
            // Looked at first: a body that trickles is always ready.
            if deadline.as_mut().poll(cx).is_ready() {
                this.deadline = None;
                this.late.store(true, Ordering::Release);
                let error = axum::Error::new("the request body did not arrive in time");
                return Poll::Ready(Some(Err(error)));
            }
        }
        Pin::new(&mut this.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// What `answer` says to the request, or 408 and the end of the connection if
/// it asked for a body that did not come in time.
pub(crate) async fn within<F, Fut>(clock: &dyn Clock, request: Request, answer: F) -> Response
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output = Response>,
{
    if request.body().is_end_stream() {
        return answer(request).await;
    }
    let late = Arc::new(AtomicBool::new(false));
    let switch = BodyDeadline::default();
    let mut request = request;
    request.extensions_mut().insert(switch.clone());
    let request = request.map(|body| {
        Body::new(Timed {
            body,
            deadline: Some(clock.sleep(REQUEST_TIMEOUT)),
            switch,
            late: Arc::clone(&late),
        })
    });
    let response = answer(request).await;
    if late.load(Ordering::Acquire) {
        let close = [(header::CONNECTION, "close")];
        return (StatusCode::REQUEST_TIMEOUT, close).into_response();
    }
    response
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use futures_util::StreamExt as _;
    use talia_prims::ManualClock;

    use super::*;

    /// Says what it was sent.
    async fn echo(request: Request) -> Response {
        match to_bytes(request.into_body(), usize::MAX).await {
            Ok(body) => body.into_response(),
            Err(_) => StatusCode::BAD_REQUEST.into_response(),
        }
    }

    #[tokio::test]
    async fn a_body_that_does_not_come_ends_the_request() {
        let clock = ManualClock::at(0);
        let half = futures_util::stream::iter([Ok::<_, std::io::Error>("half")])
            .chain(futures_util::stream::pending());
        let request = Request::new(Body::from_stream(half));
        let asked = tokio::spawn({
            let clock = clock.clone();
            async move { within(&clock, request, echo).await }
        });
        clock.advance(Duration::from_secs(299)).await;
        assert!(!asked.is_finished());
        clock.advance(Duration::from_secs(1)).await;
        let response = asked.await.expect("an answer");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(response.headers()[header::CONNECTION], "close");
    }

    #[tokio::test]
    async fn an_answer_may_take_longer_than_the_body_had() {
        let clock = ManualClock::at(0);
        let request = Request::new(Body::from("all of it"));
        let slow = {
            let clock = clock.clone();
            |request: Request| async move {
                let body = echo(request).await;
                clock.sleep(Duration::from_secs(900)).await;
                body
            }
        };
        let asked = tokio::spawn({
            let clock = clock.clone();
            async move { within(&clock, request, slow).await }
        });
        clock.advance(Duration::from_secs(900)).await;
        let response = asked.await.expect("an answer");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        assert_eq!(body, "all of it");
    }
}
