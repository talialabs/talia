//! A link that an app brings (`applyRelayConfig` in `cloud/CloudLink.ts`). The
//! app asked the account service for it with its own sign-in, so nobody needs to
//! be signed in on this machine.

use std::time::Duration;

use talia_prims::timeout;
use talia_tunnel::State;

use super::{Course, Keeper, OWN_TUNNEL, REPAIR_FIRST, REPAIR_MOST};
use crate::desk::{Act, Brought, Linked, NotLinked, Offered, Runs};
use crate::files::{Link, Tunnel, Wish, Word};
use crate::link::LinkError;
use crate::service::{Kind, Registered};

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

impl Keeper {
    pub(super) async fn take_up(&self, course: &mut Course, act: Act) {
        let done = self.link_brought(course, act.brought, act.unlinks).await;
        if let Err(why) = &done {
            tracing::warn!("Talia Connect: the link that an app made is not in use: {why}");
        }
        // The app may have hung up. What was done holds all the same.
        let _ = act.answer.send(done);
    }

    async fn link_brought(&self, course: &mut Course, brought: Brought, unlinks: u64) -> Linked {
        let before = match self.files.link() {
            Err(error) if error.damaged => None,
            before => before?,
        };
        if let Some(before) = &before {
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

        self.shut().await;
        let wish = Wish {
            since: self.env.now().to_string(),
            place: None,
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
        {
            let _one = self.desk.writes();
            if self.desk.unlinks() != unlinks {
                return Err(NotLinked::Superseded);
            }
            // Where this breaks off, nobody wants a link, and what there is of
            // one goes.
            self.files.forget_wish()?;
            self.files.make_room()?;
            self.files.set_link(&link)?;
            self.files.set_wish(&wish)?;
        }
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
        let link = self.confirmed(course, link).await?;
        self.start(course, link, offered).await.map(Some)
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
                self.end(course, true).await?;
                Err(NotLinked::Superseded)
            }
        }
    }

    /// `link` with the tunnel that the service has for it, once the service has
    /// said that it leads here.
    async fn confirmed(&self, course: &mut Course, mut link: Link) -> Result<Link, NotLinked> {
        let found = asked(|| self.linker.recover(&link));
        match self.unless_ended(course, found).await? {
            Ok((with_tunnel, token)) => {
                link = with_tunnel;
                self.files.set_link_and_token(&link, &token)?;
            }
            Err(error) => {
                course.repair.grow(self.now(), REPAIR_FIRST, REPAIR_MOST);
                self.not_repaired(course, &mut link, error.clone().into())?;
                return Err(error.into());
            }
        }
        let registered = asked(|| self.linker.register(&link));
        match self.unless_ended(course, registered).await? {
            Ok((registered, clock)) => {
                self.registered(course, &mut link, registered, clock)?;
                match registered {
                    Registered::Ready => Ok(link),
                    // The next look has it repaired.
                    Registered::RecoveryRequired => Err(NotLinked::Unconfirmed),
                }
            }
            Err(error) => {
                self.refused(course, &mut link, error.clone().into())?;
                Err(error.into())
            }
        }
    }

    async fn start(
        &self,
        course: &mut Course,
        link: Link,
        offered: Offered,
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
        let begins = timeout(self.env.clock.as_ref(), STARTS, begins);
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
