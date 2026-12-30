//! A link that an app brings (`applyRelayConfig` in `cloud/CloudLink.ts`). The
//! app asked the account service for it with its own sign-in, so nobody needs to
//! be signed in on this machine.

use std::sync::Arc;
use std::time::Duration;

use talia_prims::timeout;
use talia_tunnel::State;

use super::{CLOSES, Course, Keeper, OWN_TUNNEL, REPAIR_FIRST, REPAIR_MOST};
use crate::desk::{Act, Brought, Linked, NotLinked, Offered, Runs};
use crate::files::{Link, Tunnel, Wish, Word};
use crate::link::LinkError;
use crate::service::{Kind, Registered, ServiceError};
use crate::web::NoAnswer;

/// How often a service that does not answer is asked while the app waits.
const TRIES: u32 = 3;
/// How long the program may take to start while the app waits, which gives up
/// after a minute. The first time it is downloaded.
const STARTS: Duration = Duration::from_secs(40);

const INSTALLS: &str = "cloudflared is still being installed. talia goes on with it.";

impl From<LinkError> for NotLinked {
    fn from(error: LinkError) -> Self {
        match error {
            LinkError::Service(error) if error.kind == Kind::Unknown => Self::Unconfirmed,
            LinkError::Service(error) => Self::Service(error),
            LinkError::Unusable(_) => Self::Unconfirmed,
            LinkError::Environment(_) | LinkError::Note(_) => Self::Own(error.to_string()),
        }
    }
}

/// Asks again while the service may do it later.
async fn asked<T, F>(ask: impl Fn() -> F) -> Result<T, LinkError>
where
    F: Future<Output = Result<T, LinkError>>,
{
    let mut tries = 1;
    loop {
        match ask().await {
            Err(LinkError::Service(error)) if error.kind == Kind::Later && tries < TRIES => {
                tries += 1;
            }
            answer => return answer,
        }
    }
}

/// Why the service did not confirm a link: for the keeper, and for the app.
struct Unsure {
    error: LinkError,
    why: NotLinked,
}

/// `None` is a service that is still at it when the app has to have an answer.
/// To the keeper it is one that did not answer, which it asks again later.
fn in_time<T>(answer: Option<Result<T, LinkError>>) -> Result<T, Box<Unsure>> {
    match answer {
        Some(answer) => answer.map_err(|error| {
            Box::new(Unsure {
                error: error.clone(),
                why: error.into(),
            })
        }),
        None => {
            let error = ServiceError::from(NoAnswer::Late);
            Err(Box::new(Unsure {
                error: error.into(),
                why: NotLinked::Overdue,
            }))
        }
    }
}

impl Keeper {
    pub(super) async fn take_up(&self, course: &mut Course, act: Act) {
        let done = self.link_brought(course, act.brought, act.turn, act.until);
        let done = done.await;
        if let Err(why) = &done {
            tracing::warn!("Talia Connect: the link that an app made is not in use: {why}");
        }
        // The app may have hung up. What was done holds all the same.
        let _ = act.answer.send(done);
    }

    fn left(&self, until: Duration) -> Duration {
        until.saturating_sub(self.now())
    }

    /// Has said by `until` what came of it, but for what the disk takes.
    async fn link_brought(
        &self,
        course: &mut Course,
        brought: Brought,
        turn: u64,
        until: Duration,
    ) -> Linked {
        let before = match self.files.link() {
            Err(error) if error.damaged => None,
            before => before?,
        };
        // One that was ended, and is only not gone yet, is in nobody's way.
        let wanted = !matches!(self.desk.notice(&self.files), Ok(None)) && !self.desk.is_behind();
        if let Some(before) = before.as_ref().filter(|_| wanted) {
            let known = course.revoked;
            let known = known.filter(|_| course.wish.as_ref() == Some(&before.wish));
            if !known.unwrap_or(before.revoked) && before.user != brought.user {
                return Err(NotLinked::AnotherAccount);
            }
        }
        let offered = brought.tunnel.clone();
        if let Some(tunnel) = &offered
            && self.own.chosen().ok().flatten().is_some()
        {
            return Err(NotLinked::NotStarted {
                failure: "spawn-failed",
                why: OWN_TUNNEL.to_owned(),
                tunnel: tunnel.clone(),
            });
        }

        if !self.shut(CLOSES.min(self.left(until))).await {
            // The next look goes on with what there was.
            return Err(NotLinked::StillOpen);
        }
        let wish = Wish {
            since: self.env.now().to_string(),
            place: None,
            request: None,
        };
        let link = Link {
            service: brought.service,
            issuer: brought.issuer,
            user: brought.user,
            credential: brought.credential,
            service_key: brought.service_key,
            host: None,
            tunnel: offered.as_ref().map(|tunnel| Tunnel {
                id: tunnel.id.clone().unwrap_or_default(),
                port: self.linker.port,
                since: wish.since.clone(),
            }),
            wish: wish.since.clone(),
            revoked: false,
        };
        let (desk, kept, wished) = (Arc::clone(&self.desk), link.clone(), wish.clone());
        let written = self
            .files
            .aside(move |files| desk.link(files, turn, &kept, &wished, None));
        let Some(unlinks) = written.await? else {
            return Err(NotLinked::Superseded);
        };
        // The one that was ended before is closed, and gone.
        self.desk.has_followed(unlinks);
        *course = Course {
            wish: Some(wish.since),
            told: course.told.take(),
            ..Course::default()
        };
        let Some(offered) = offered else {
            self.tell(course, Word::Linked, None, None);
            return Ok(None);
        };
        self.tell(course, Word::Linking, None, None);
        let link = self.confirmed(course, link, until).await?;
        self.start(course, link, offered, until).await.map(Some)
    }

    /// What comes of `asked`, unless the link is not wanted any more: then it
    /// ends at once. Nothing is begun at the service that has to be undone.
    async fn unless_ended<T>(
        &self,
        course: &mut Course,
        asked: impl Future<Output = T>,
    ) -> Result<T, NotLinked> {
        let wish = course.wish.clone();
        let wish = wish.as_deref();
        let brought = tokio::select! {
            brought = asked => Some(brought),
            () = self.unwanted(wish) => None,
        };
        match brought {
            Some(brought) if !self.is_unwanted(wish) => Ok(brought),
            _ => {
                self.end(course).await?;
                Err(NotLinked::Superseded)
            }
        }
    }

    /// `link` with the tunnel that the service has for it, once the service has
    /// said that it leads here.
    async fn confirmed(
        &self,
        course: &mut Course,
        mut link: Link,
        until: Duration,
    ) -> Result<Link, NotLinked> {
        let clock = self.env.clock.as_ref();
        let found = asked(|| self.linker.recover(&link, false));
        let found = timeout(clock, self.left(until), found);
        match in_time(self.unless_ended(course, found).await?) {
            Ok((with_tunnel, token)) => {
                link = with_tunnel;
                self.keeps(&link, Some(token)).await?;
            }
            Err(unsure) => {
                let Unsure { error, why } = *unsure;
                course.repair.grow(self.now(), REPAIR_FIRST, REPAIR_MOST);
                self.not_repaired(course, &mut link, error.into()).await?;
                return Err(why);
            }
        }
        let registered = asked(|| self.linker.register(&link));
        let registered = timeout(clock, self.left(until), registered);
        match in_time(self.unless_ended(course, registered).await?) {
            Ok((registered, clock)) => {
                self.registered(course, &mut link, registered, clock)
                    .await?;
                match registered {
                    Registered::Ready => Ok(link),
                    // The next look has it repaired.
                    Registered::RecoveryRequired => Err(NotLinked::Unconfirmed),
                }
            }
            Err(unsure) => {
                let Unsure { error, why } = *unsure;
                self.refused(course, &mut link, error.into()).await?;
                Err(why)
            }
        }
    }

    async fn start(
        &self,
        course: &mut Course,
        link: Link,
        offered: Offered,
        until: Duration,
    ) -> Result<Runs, NotLinked> {
        self.lend(&link)?;
        self.tell(course, Word::Opening, link.host.as_deref(), None);
        let id = link.tunnel.map(|tunnel| (tunnel.since, tunnel.id));
        let (loan, id) = id.unwrap_or_default();
        let tunnel = Offered {
            id: Some(id),
            name: offered.name,
        };
        let mut held = self.lent.held();
        let begins = async {
            let begun = held.wait_for(|held| {
                held.as_ref().is_some_and(|held| {
                    held.id == loan
                        && (held.program.is_some() || matches!(held.state, State::Failed(_)))
                })
            });
            begun.await.ok().and_then(|held| held.clone())
        };
        let begins = timeout(
            self.env.clock.as_ref(),
            STARTS.min(self.left(until)),
            begins,
        );
        let held = self.unless_ended(course, begins).await?;
        let Some(held) = held.flatten() else {
            return Err(NotLinked::NotStarted {
                failure: "not-installed",
                why: INSTALLS.to_owned(),
                tunnel,
            });
        };
        match held.program {
            Some(program) => Ok(Runs {
                pid: program.pid,
                tunnel,
            }),
            None => Err(NotLinked::NotStarted {
                failure: "spawn-failed",
                why: held.state.why().unwrap_or_default(),
                tunnel,
            }),
        }
    }
}
