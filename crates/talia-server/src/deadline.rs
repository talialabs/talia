//! What the body of a request may cost before anybody knows who sends it, and
//! how long it may take to arrive.
//!
//! Everyone has Node's `requestTimeout`, which upstream leaves at its 300
//! seconds, so that a client that stops half-way does not hold its connection
//! for good. One kind of request is exempt, as upstream's: an upload over 50 MB
//! that was taken on a direct connection (`allowLongUpload`,
//! `httpResponseErrorGuard.ts`). Whoever takes it lifts the request's
//! [`BodyDeadline`]; its own limit is then on how long nothing arrives.
//!
//! talia is stricter with a stranger, as upstream is not: until somebody
//! vouches for the request, its body has [`STRANGERS_TIMEOUT`], and only so many
//! may be on their way at once. Otherwise anyone who reaches the port holds a
//! file descriptor for five minutes with each request, until none is left for
//! git, the database and the people who are signed in. A place is only taken
//! after [`GRACE`]: whoever holds all of them for good, by coming again each
//! time, does not keep out a sign-in, whose body comes with its head or right
//! after it.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use hyper::body::{Frame, SizeHint};
use talia_app::{BodyDeadline, Refusals, Sender};
use talia_prims::Clock;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
/// A sign-in is a few hundred bytes: slow for one is a bad line, not this.
const STRANGERS_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a stranger's body is waited for without a place. The connection
/// itself is counted ([`crate::serving`]).
const GRACE: Duration = Duration::from_secs(1);

const LATE: u8 = 1;
const CROWDED: u8 = 2;

/// The limits, and what they are measured with. Shared by all requests.
#[derive(Clone)]
pub(crate) struct Bodies {
    clock: Arc<dyn Clock>,
    /// One place for each stranger's body that is on its way.
    places: Arc<Semaphore>,
    refusals: Refusals,
}

impl Bodies {
    /// `strangers` is how many bodies of strangers may be on their way at once.
    pub(crate) fn new(clock: Arc<dyn Clock>, strangers: usize) -> Self {
        Self {
            clock,
            places: Arc::new(Semaphore::new(strangers)),
            refusals: Refusals::new("Ended requests of senders that are not signed in."),
        }
    }
}

type Alarm = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A body that fails when its limits are passed.
struct Timed {
    body: Body,
    clock: Arc<dyn Clock>,
    /// `None` once the body was ended.
    deadline: Option<Alarm>,
    /// A stranger's own, until somebody vouches.
    strangers_deadline: Option<Alarm>,
    /// Since a stranger's was first waited for.
    grace: Option<Alarm>,
    places: Arc<Semaphore>,
    place: Option<OwnedSemaphorePermit>,
    switch: BodyDeadline,
    /// Why it was ended.
    ended: Arc<AtomicU8>,
}

impl Timed {
    fn end(&mut self, why: u8) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        self.deadline = None;
        self.place = None;
        self.ended.store(why, Ordering::Release);
        let error = axum::Error::new("the request body did not arrive in time");
        Poll::Ready(Some(Err(error)))
    }
}

fn rings(alarm: &mut Option<Alarm>, cx: &mut Context<'_>) -> bool {
    alarm
        .as_mut()
        .is_some_and(|alarm| alarm.as_mut().poll(cx).is_ready())
}

impl HttpBody for Timed {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = self.get_mut();
        let stranger = !this.switch.vouched();
        if !stranger {
            this.strangers_deadline = None;
            this.grace = None;
            this.place = None;
        }
        if !this.body.is_end_stream() && !this.switch.lifted() {
            if this.deadline.is_none() {
                return Poll::Ready(None);
            }
            // Looked at first: a body that trickles is always ready.
            if rings(&mut this.deadline, cx) || rings(&mut this.strangers_deadline, cx) {
                return this.end(LATE);
            }
        }
        let frame = Pin::new(&mut this.body).poll_frame(cx);
        match &frame {
            Poll::Pending if stranger && this.place.is_none() => {
                this.grace.get_or_insert_with(|| this.clock.sleep(GRACE));
                if rings(&mut this.grace, cx) {
                    this.grace = None;
                    let place = Arc::clone(&this.places).try_acquire_owned();
                    match place.ok().filter(|_| !this.switch.crowded()) {
                        Some(place) => this.place = Some(place),
                        None => return this.end(CROWDED),
                    }
                }
            }
            Poll::Ready(None | Some(Err(_))) => this.place = None,
            _ if this.body.is_end_stream() => this.place = None,
            _ => {}
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

/// What `answer` says to the request. If it asked for a body that was ended
/// here, that is 408 for one that did not come in time and 503 for one too many
/// of strangers, and the end of the connection.
pub(crate) async fn within<F, Fut>(bodies: &Bodies, request: Request, answer: F) -> Response
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output = Response>,
{
    if request.body().is_end_stream() {
        return answer(request).await;
    }
    let from = Sender::of(request.headers(), request.extensions());
    let ended = Arc::new(AtomicU8::new(0));
    let mut request = request;
    let switch = request
        .extensions_mut()
        .get_or_insert_with(BodyDeadline::default)
        .clone();
    let request = request.map(|body| {
        Body::new(Timed {
            body,
            clock: Arc::clone(&bodies.clock),
            deadline: Some(bodies.clock.sleep(REQUEST_TIMEOUT)),
            strangers_deadline: Some(bodies.clock.sleep(STRANGERS_TIMEOUT)),
            grace: None,
            places: Arc::clone(&bodies.places),
            place: None,
            switch: switch.clone(),
            ended: Arc::clone(&ended),
        })
    });
    let response = answer(request).await;
    let close = (header::CONNECTION, "close");
    match ended.load(Ordering::Acquire) {
        LATE => {
            if !switch.vouched() {
                let why = "the body did not arrive in time";
                bodies.refusals.note(&bodies.clock, why, from);
            }
            (StatusCode::REQUEST_TIMEOUT, [close]).into_response()
        }
        CROWDED => {
            let why = "too many bodies are on their way";
            bodies.refusals.note(&bodies.clock, why, from);
            too_many()
        }
        _ => response,
    }
}

/// For a stranger while there are too many of them.
pub(crate) fn too_many() -> Response {
    let headers = [(header::CONNECTION, "close"), (header::RETRY_AFTER, "5")];
    (StatusCode::SERVICE_UNAVAILABLE, headers).into_response()
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use futures_util::StreamExt as _;
    use talia_prims::ManualClock;
    use tokio::task::JoinHandle;

    use super::*;

    /// Says what it was sent.
    async fn echo(request: Request) -> Response {
        match to_bytes(request.into_body(), usize::MAX).await {
            Ok(body) => body.into_response(),
            Err(_) => StatusCode::BAD_REQUEST.into_response(),
        }
    }

    /// [`echo`] for somebody who is signed in.
    async fn known(request: Request) -> Response {
        BodyDeadline::vouch_for(request.extensions());
        echo(request).await
    }

    fn bodies(clock: &ManualClock, strangers: usize) -> Bodies {
        Bodies::new(Arc::new(clock.clone()), strangers)
    }

    /// A request whose body stops half-way.
    fn half() -> Request {
        let half = futures_util::stream::iter([Ok::<_, std::io::Error>("half")])
            .chain(futures_util::stream::pending());
        Request::new(Body::from_stream(half))
    }

    fn ask<Fut>(
        bodies: &Bodies,
        request: Request,
        answer: fn(Request) -> Fut,
    ) -> JoinHandle<Response>
    where
        Fut: Future<Output = Response> + Send + 'static,
    {
        let bodies = bodies.clone();
        tokio::spawn(async move { within(&bodies, request, answer).await })
    }

    async fn ends_after(seconds: u64, answer: JoinHandle<Response>, clock: &ManualClock) {
        clock.advance(Duration::from_secs(seconds - 1)).await;
        assert!(!answer.is_finished());
        clock.advance(Duration::from_secs(1)).await;
        let response = answer.await.expect("an answer");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(response.headers()[header::CONNECTION], "close");
    }

    #[tokio::test]
    async fn a_body_that_does_not_come_ends_the_request() {
        let clock = ManualClock::at(0);
        let bodies = bodies(&clock, 1);
        ends_after(300, ask(&bodies, half(), known), &clock).await;
        ends_after(15, ask(&bodies, half(), echo), &clock).await;
    }

    #[tokio::test]
    async fn only_so_many_strangers_are_waited_for() {
        let clock = ManualClock::at(0);
        let bodies = bodies(&clock, 2);
        let waiting = [(); 2].map(|()| ask(&bodies, half(), echo));
        clock.advance(Duration::from_millis(999)).await;
        assert_eq!(bodies.places.available_permits(), 2);
        clock.advance(Duration::from_millis(1)).await;
        assert_eq!(bodies.places.available_permits(), 0);

        // A body that comes a moment after the head needs no place either.
        let (send, late) = tokio::sync::mpsc::unbounded_channel::<Bytes>();
        let late = futures_util::stream::unfold(late, |mut late| async {
            let piece = late.recv().await?;
            Some((Ok::<_, std::io::Error>(piece), late))
        });
        let late = Request::new(Body::from_stream(late));
        let (refused, late) = (ask(&bodies, half(), echo), ask(&bodies, late, echo));
        clock.advance(Duration::from_millis(999)).await;
        assert!(!refused.is_finished());
        send.send("a code".into()).expect("it is waited for");
        drop(send);
        let late = late.await.expect("an answer");
        assert_eq!(late.status(), StatusCode::OK);
        clock.advance(Duration::from_millis(1)).await;
        let refused = refused.await.expect("an answer");
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.headers()[header::CONNECTION], "close");
        // Whoever is signed in is waited for, and so is nobody whose body is
        // all there.
        let signed_in = ask(&bodies, half(), known);
        let whole = Request::new(Body::from("a code"));
        let whole = ask(&bodies, whole, echo).await.expect("an answer");
        assert_eq!(whole.status(), StatusCode::OK);

        clock.advance(Duration::from_secs(13)).await;
        for waiting in waiting {
            let response = waiting.await.expect("an answer");
            assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        }
        assert_eq!(bodies.places.available_permits(), 2);
        assert!(!signed_in.is_finished());
    }

    /// On a connection that is one too many no stranger's body is waited for.
    #[tokio::test]
    async fn in_a_crowd_only_who_is_known_is_waited_for() {
        fn crowded() -> Request {
            let mut request = half();
            let asked = BodyDeadline::default();
            asked.crowd();
            request.extensions_mut().insert(asked);
            request
        }
        let clock = ManualClock::at(0);
        let bodies = bodies(&clock, 2);
        let (stranger, signed_in) = (
            ask(&bodies, crowded(), echo),
            ask(&bodies, crowded(), known),
        );
        clock.advance(GRACE).await;
        let refused = stranger.await.expect("an answer");
        assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
        clock.advance(Duration::from_secs(200)).await;
        assert!(!signed_in.is_finished());
    }

    #[tokio::test]
    async fn an_answer_may_take_longer_than_the_body_had() {
        let clock = ManualClock::at(0);
        let bodies = bodies(&clock, 1);
        let request = Request::new(Body::from("all of it"));
        let slow = {
            let clock = clock.clone();
            |request: Request| async move {
                let body = echo(request).await;
                clock.sleep(Duration::from_secs(900)).await;
                body
            }
        };
        let asked = tokio::spawn(async move { within(&bodies, request, slow).await });
        clock.advance(Duration::from_secs(900)).await;
        let response = asked.await.expect("an answer");
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        assert_eq!(body, "all of it");
    }
}
