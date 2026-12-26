//! What this machine asked an account for (`stepHostEnrollment` in
//! `cloud/HostEnrollment.ts`): the server asks the service how it stands, and
//! makes the link once somebody said yes, however often it was started anew
//! since.
//!
//! The question goes on beside the keeper's other work and may be dropped at any
//! point. Only what is still this machine's open request when the answer is here
//! counts, and becomes a link.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::{CLOSES, Course, Keeper, LOOK, OWN_TUNNEL, STILL_OPEN};
use crate::files::{FileError, Link, Wish, Word};
use crate::link::LinkError;
use crate::request::{AGAIN, HostRequest, Stands, ended};
use crate::service::View;

/// The pauses between two questions: at first somebody is likely at it, and
/// later a yes still counts within a minute.
const FAST: Duration = Duration::from_secs(10);
const SLOW: Duration = Duration::from_mins(1);
const FAST_FOR: Duration = Duration::from_mins(30);

const NOT_FINISHED: &str = "The approval was used, but this machine did not finish linking.";
const LINKED_ALREADY: &str = "This machine is already linked.";

type Answer = Result<View, LinkError>;

/// What the server knows of the request only for as long as it runs.
#[derive(Default)]
pub(super) struct Asking {
    /// Which request it is about.
    id: String,
    /// When this server first saw it.
    since: Duration,
    due: Duration,
    under_way: Option<Pin<Box<dyn Future<Output = Answer> + Send>>>,
    answer: Option<Answer>,
    /// What was logged last, so that it is not said every few seconds. Holds
    /// until an answer came without any trouble.
    trouble: Option<String>,
    /// Whether there was any with the last answer.
    has_trouble: bool,
}

/// Without the number that each answer has for itself.
fn gist(why: &str) -> &str {
    let ids = [" Trace ID: ", " Cloudflare Ray ID: "];
    let ends = ids.into_iter().filter_map(|id| why.find(id));
    &why[..ends.min().unwrap_or(why.len())]
}

impl Asking {
    /// Until there is an answer. What was under way goes on when this is dropped
    /// and called again.
    pub(super) async fn answered(&mut self) {
        let Some(asked) = &mut self.under_way else {
            return std::future::pending().await;
        };
        self.answer = Some(asked.await);
        self.under_way = None;
    }

    /// Whether `why` is another trouble than the last one.
    fn is_news(&mut self, why: &str) -> bool {
        self.has_trouble = true;
        let is_news = self.trouble.as_deref() != Some(gist(why));
        self.trouble = Some(gist(why).to_owned());
        is_news
    }

    fn warn(&mut self, why: &str) {
        if self.is_news(why) {
            tracing::warn!("Talia Connect, this machine's request: {why}");
        }
    }

    /// The last answer is dealt with.
    fn settle(&mut self) {
        if !std::mem::take(&mut self.has_trouble) {
            self.trouble = None;
        }
    }
}

impl Keeper {
    /// Takes up what the service has answered, and asks again when it is time.
    pub(super) async fn ask_after(&self, course: &mut Course, asking: &mut Asking) {
        if let Err(error) = self.step(course, asking).await {
            // One of the files.
            asking.warn(&error.to_string());
        }
    }

    async fn step(&self, course: &mut Course, asking: &mut Asking) -> Result<(), FileError> {
        let Some(request) = self.files.open_request()? else {
            *asking = Asking::default();
            return Ok(());
        };
        let now = self.now();
        if asking.id != request.id {
            *asking = Asking {
                id: request.id.clone(),
                since: now,
                due: now,
                ..Asking::default()
            };
        }
        let server = Some(std::process::id());
        if request.server != server {
            // For `--for`, which waits for it. Nothing else depends on that, so one
            // that cannot be written is tried again and not talked about.
            let known = self.stands(&request.id, move |request| request.server = server);
            let _ = known.await;
        }
        if let Some(answer) = asking.answer.take() {
            asking.has_trouble = false;
            let heard = self.heard(course, asking, &request, answer).await;
            if let Err(error) = &heard {
                asking.warn(&error.to_string());
            }
            asking.settle();
            let is_new = self.now().saturating_sub(asking.since) < FAST_FOR;
            let pause = if is_new { FAST } else { SLOW };
            // `due` may be later, when the service said so.
            asking.due = asking.due.max(self.now() + pause);
            // Only now: a full disk is no reason to ask more often.
            heard?;
        } else if asking.under_way.is_none() && now >= asking.due {
            let linker = Arc::clone(&self.linker);
            asking.under_way = Some(Box::pin(async move { linker.poll(&request).await }));
        }
        Ok(())
    }

    /// Writes down how the request `id` stands, if it is still the open one.
    async fn stands(
        &self,
        id: &str,
        change: impl FnOnce(&mut HostRequest) + Send + 'static,
    ) -> Result<Option<HostRequest>, FileError> {
        let id = id.to_owned();
        let changed = self
            .files
            .aside(move |files| files.change_request(&id, change));
        changed.await
    }

    async fn heard(
        &self,
        course: &mut Course,
        asking: &mut Asking,
        request: &HostRequest,
        answer: Answer,
    ) -> Result<(), FileError> {
        let view = match answer {
            Ok(view) => view,
            Err(error) => return self.unheard(asking, request, &error).await,
        };
        if view.status == Stands::Linked {
            // One that was made, and only not written down as such, counts.
            let is_linked = self.files.is_linked()?;
            let stands = self.stands(&request.id, move |request| {
                if is_linked {
                    request.status = Stands::Linked;
                    request.last_error = None;
                } else {
                    let why = request.last_error.as_deref().unwrap_or(NOT_FINISHED);
                    request.last_error = Some(format!("{why} {AGAIN}"));
                    request.status = Stands::Failed;
                }
            });
            stands.await?;
            return Ok(());
        }
        if view.status.is_open() && self.files.is_linked()? {
            // In another way, meanwhile. A yes that comes now does not link it a
            // second time.
            let stands = self.stands(&request.id, |request| {
                request.status = Stands::Cancelled;
                request.last_error = Some(LINKED_ALREADY.to_owned());
            });
            if stands.await?.is_some() {
                let (linker, request) = (Arc::clone(&self.linker), request.clone());
                tokio::spawn(async move { linker.withdraw(&request).await });
            }
            return Ok(());
        }
        let (status, expires_at) = (view.status, view.expires_at);
        let stands = self.stands(&request.id, move |request| {
            // Why the link did not work the last time holds until it does.
            if (request.status, status) != (Stands::Approved, Stands::Approved) {
                request.last_error = None;
            }
            request.status = status;
            request.expires_at = expires_at;
        });
        let (Some(request), Some(challenge)) = (stands.await?, view.challenge) else {
            return Ok(());
        };
        if request.status != Stands::Approved {
            return Ok(());
        }
        if let Err(why) = self.approved(course, asking, &request, &challenge).await? {
            asking.warn(&why);
            let stands = self.stands(&request.id, |request| request.last_error = Some(why));
            stands.await?;
        }
        Ok(())
    }

    /// The service did not say how the request stands.
    async fn unheard(
        &self,
        asking: &mut Asking,
        request: &HostRequest,
        error: &LinkError,
    ) -> Result<(), FileError> {
        let status = ended(error);
        self.wait_as_told(asking, error);
        if !matches!(error, LinkError::Service(error) if error.is_answer) {
            asking.warn(&error.to_string());
            return Ok(());
        }
        let mut why = error.to_string();
        if status.is_some() {
            why = format!("{why} {AGAIN}");
        }
        let stands = self.stands(&request.id, move |request| {
            request.status = status.unwrap_or(request.status);
            request.last_error = Some(why);
        });
        stands.await.map(drop)
    }

    fn wait_as_told(&self, asking: &mut Asking, error: &LinkError) {
        if let LinkError::Service(error) = error {
            asking.due = self.now() + error.after.unwrap_or_default();
        }
    }

    /// Makes the link that somebody said yes to. Or why there is none yet: then
    /// the yes is still there, unless the service had begun with it.
    async fn approved(
        &self,
        course: &mut Course,
        asking: &mut Asking,
        request: &HostRequest,
        challenge: &str,
    ) -> Result<Result<(), String>, FileError> {
        if self.own.chosen().ok().flatten().is_some() {
            return Ok(Err(OWN_TUNNEL.to_owned()));
        }
        if !self.shut(CLOSES).await {
            return Ok(Err(STILL_OPEN.to_owned()));
        }
        let turn = self.desk.turn(&self.files);
        // That took a while. For a request that was ended or replaced meanwhile no
        // approval is used up: the account would list a machine that has no link.
        let open = self.files.open_request()?;
        if open.is_none_or(|open| open.id != request.id) {
            return Ok(Ok(()));
        }
        let wish = Wish {
            since: self.env.now().to_string(),
            place: None,
            request: Some(request.id.clone()),
        };
        let made = self.linker.link_request(request, &wish.since, challenge);
        let (link, token) = match self.beside_the_end(course, made).await {
            Ok(made) => made,
            Err(error) => {
                self.wait_as_told(asking, &error);
                return Ok(Err(error.to_string()));
            }
        };
        let since = wish.since.clone();
        let (desk, kept) = (Arc::clone(&self.desk), link.clone());
        let written = self
            .files
            .aside(move |files| desk.link(files, turn, &kept, &wish, Some(&token)));
        let unlinks = match written.await {
            Ok(Some(unlinks)) => unlinks,
            Ok(None) => {
                tracing::warn!(
                    "Talia Connect: this machine's request was approved, but it is not wanted any \
                     more. The account may still list this machine; remove it there."
                );
                return Ok(Ok(()));
            }
            Err(error) => return Ok(Err(error.to_string())),
        };
        self.desk.has_followed(unlinks);
        self.opens(course, &link, since)?;
        Ok(Ok(()))
    }

    fn opens(&self, course: &mut Course, link: &Link, wish: String) -> Result<(), FileError> {
        *course = Course {
            wish: Some(wish),
            told: course.told.take(),
            ..Course::default()
        };
        self.is_new(course);
        self.lend(link)?;
        self.tell(course, Word::Opening, link.host.as_deref(), None);
        Ok(())
    }

    /// What comes of `made`, which the service goes on with once it has begun.
    /// Whoever ends all of it meanwhile does not wait for that.
    async fn beside_the_end<T>(&self, course: &mut Course, made: impl Future<Output = T>) -> T {
        tokio::pin!(made);
        let mut ends = self.desk.ends();
        loop {
            let _ = self.desk.notice(&self.files);
            if self.desk.is_behind() {
                let _ = self.end(course).await;
            }
            tokio::select! {
                made = &mut made => return made,
                () = self.env.clock.sleep(LOOK) => {}
                Ok(()) = ends.changed() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_trouble_is_said_once() {
        let mut asking = Asking::default();
        // Each poll takes up its answer, and has trouble or none.
        let mut news = |why: Option<&str>| {
            asking.has_trouble = false;
            let is_news = why.is_some_and(|why| asking.is_news(why));
            asking.settle();
            is_news
        };
        assert!(news(Some("It is away. Trace ID: 1.")));
        assert!(!news(Some("It is away. Trace ID: 2.")));
        assert!(news(Some("HTTP 502. Cloudflare Ray ID: a.")));
        assert!(!news(Some("HTTP 502. Cloudflare Ray ID: b.")));
        assert!(news(Some("It is away. Trace ID: 3.")));
        assert!(!news(None));
        assert!(news(Some("It is away. Trace ID: 4.")));
    }
}
