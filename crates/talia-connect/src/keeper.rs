//! What the server does by itself about the link: it follows the wish that
//! `talia connect` writes, also while it runs, makes and drops the link, lends
//! its tunnel to `talia-tunnel`, and has a broken one repaired. Upstream:
//! `cloud/managedTunnelStartup.ts` and `cloud/ManagedEndpointRuntime.ts`.
//!
//! One task does all of it, one thing at a time, from what lies in the files.
//! So there is no order of events to get wrong: whatever broke off is found
//! again at the next look.

use std::sync::Arc;
use std::time::Duration;

use talia_kernel::Env;
use talia_prims::{Random, timeout};
use talia_tunnel::{Failure, Lent, Loan, Setting, State};
use tokio_util::sync::CancellationToken;

use crate::files::{FileError, Files, Link, Told, Wish, Word};
use crate::link::{LinkError, Linker};
use crate::service::{Kind, Registered};
use crate::sign_in::{SignIn, SignInError};

/// How often the files are looked at.
const LOOK: Duration = Duration::from_secs(2);
/// The pauses after the service did not answer.
const PAUSE_FIRST: Duration = Duration::from_secs(1);
const PAUSE_MOST: Duration = Duration::from_mins(5);
/// A service that comes back is not asked by every machine at once.
const SPREAD: Duration = Duration::from_secs(30);
/// How long after a new tunnel the service is told that it is in use. Before
/// that it does not clean it up when the machine is gone for good.
const SOON: Duration = Duration::from_mins(1);
/// How often it is asked whether the link still holds, and up to a quarter
/// more: somebody may have taken this machine out of the account while its
/// tunnel was open, which Cloudflare then does not end.
const HOLDS: Duration = Duration::from_hours(1);
/// How soon a link is tried again that the service said no to. A wrong clock
/// is put right by itself, and somebody may look into the matter there.
const REFUSED: Duration = Duration::from_mins(30);
/// The pauses between two repairs of the tunnel.
const REPAIR_FIRST: Duration = Duration::from_mins(2);
const REPAIR_MOST: Duration = Duration::from_mins(30);
/// A tunnel that has been open for so long was repaired.
const SETTLED: Duration = Duration::from_mins(10);
/// Cloudflare's settings of a tunnel come with its first connection.
const UNROUTED: Duration = Duration::from_mins(1);
/// How long the end of the program is waited for.
const CLOSES: Duration = Duration::from_secs(20);

const REVOKED: &str = "This machine was taken out of the account. Run `talia connect` to link it \
    again, or `talia connect unlink`.";
const OWN_TUNNEL: &str = "The tunnel of `talia tunnel` goes first. Let it go with `talia tunnel \
    remove`, or run `talia connect unlink`.";
const REPAIRS: &str = "Its tunnel does not lead here any more. talia has asked for another one \
    and goes on trying.";
const SIGNED_OUT: &str = "This machine is not signed in. Run `talia connect`.";

/// When something may be tried again.
#[derive(Default)]
struct Pause {
    /// On the clock that never goes back.
    until: Duration,
    last: Duration,
}

impl Pause {
    fn is_over(&self, now: Duration) -> bool {
        now >= self.until
    }

    fn wait(&mut self, now: Duration, long: Duration) {
        self.until = now + long;
    }

    /// Twice as long as the last one.
    fn grow(&mut self, now: Duration, first: Duration, most: Duration) {
        self.last = (self.last * 2).clamp(first, most);
        self.until = now + self.last;
    }
}

/// What the server knows only for as long as it runs.
#[derive(Default)]
struct Course {
    /// The wish all of this is about.
    wish: Option<String>,
    /// Why it was given up, if it was.
    gave_up: Option<String>,
    /// The last thing the service said that was not a yes.
    trouble: Option<String>,
    asking: Pause,
    /// The service said that the tunnel needs a repair.
    broken: bool,
    repair: Pause,
    /// Since when the tunnel is open, or connected and leads nowhere.
    open_since: Option<Duration>,
    unrouted_since: Option<Duration>,
    /// As the status file has it.
    told: Option<Told>,
}

/// Why something was not done, and whether it is worth another try.
struct Trouble {
    kind: Kind,
    why: String,
    after: Option<Duration>,
}

impl From<LinkError> for Trouble {
    fn from(error: LinkError) -> Self {
        Self {
            kind: error.kind(),
            why: error.to_string(),
            after: match &error {
                LinkError::Service(error) => error.after,
                _ => None,
            },
        }
    }
}

impl From<SignInError> for Trouble {
    fn from(error: SignInError) -> Self {
        Self {
            kind: match error {
                SignInError::Ended(_) => Kind::Unknown,
                _ => Kind::Later,
            },
            why: error.to_string(),
            after: None,
        }
    }
}

pub(crate) struct Keeper {
    pub files: Files,
    /// The user's own tunnel.
    pub own: talia_tunnel::Files,
    pub sign_in: SignIn,
    pub linker: Linker,
    pub lent: Arc<Lent>,
    pub env: Env,
    pub random: Arc<dyn Random>,
}

impl Keeper {
    fn now(&self) -> Duration {
        self.env.clock.monotonic()
    }

    /// Until `stop`.
    pub(crate) async fn keep(self, stop: CancellationToken) {
        let mut course = Course::default();
        if let Err(error) = self.files.tell(None) {
            tracing::warn!("{error}");
        }
        // A link that is there opens its tunnel at once; what is asked of the
        // service about it can wait a little.
        let spread = SPREAD.mul_f64(self.random.next_f64());
        course.asking.wait(self.now(), spread);
        let mut held = self.lent.held();
        while !stop.is_cancelled() {
            // What it is doing may be dropped at any point: the next start
            // finds it undone and does it again.
            tokio::select! {
                () = self.look(&mut course) => {}
                () = stop.cancelled() => {}
            }
            tokio::select! {
                () = self.env.clock.sleep(LOOK) => {}
                Ok(()) = held.changed() => {}
                () = stop.cancelled() => {}
            }
        }
        // Nobody is told of a server that is gone.
        let _ = self.files.tell(None);
    }

    fn tell(&self, course: &mut Course, state: Word, host: Option<&str>, why: Option<String>) {
        let told = Told {
            pid: std::process::id(),
            wish: course.wish.clone(),
            state,
            host: host.map(str::to_owned),
            why,
            since: self.env.now().to_string(),
        };
        let same = |was: &Told| {
            (&was.wish, was.state, &was.host, &was.why)
                == (&told.wish, told.state, &told.host, &told.why)
        };
        if course.told.as_ref().is_some_and(same) {
            return;
        }
        if let Some(why) = &told.why {
            tracing::warn!("Talia Connect: {why}");
        } else {
            tracing::info!(?state, host, "Talia Connect");
        }
        match self.files.tell(Some(&told)) {
            Ok(()) => course.told = Some(told),
            Err(error) => tracing::warn!("{error}"),
        }
    }

    async fn look(&self, course: &mut Course) {
        if let Err(error) = self.follow(course).await {
            // One of the files. The tunnel stays as it is.
            self.tell(course, Word::Failed, None, Some(error.to_string()));
        }
    }

    async fn follow(&self, course: &mut Course) -> Result<(), FileError> {
        let (wish, link) = (self.files.wish()?, self.files.link()?);
        let Some(wish) = wish else {
            return self.end(course, link.is_some()).await;
        };
        if course.wish.as_ref() != Some(&wish.since) {
            // Said again: whatever was given up is tried anew, and at once,
            // but for the first look after a start.
            let first = course.wish.is_none() && link.is_some();
            let asking = std::mem::take(&mut course.asking);
            *course = Course {
                wish: Some(wish.since.clone()),
                asking: if first { asking } else { Pause::default() },
                told: course.told.take(),
                ..Course::default()
            };
        }
        match link {
            Some(link) if link.wish == wish.since => self.hold(course, link).await,
            // Said again: another link, perhaps with another account.
            link => self.make(course, &wish, link).await,
        }
    }

    /// Nobody wants a link: what is left of one goes, the way in first.
    async fn end(&self, course: &mut Course, linked: bool) -> Result<(), FileError> {
        self.lent.end();
        let mut held = self.lent.held();
        let clock = self.env.clock.as_ref();
        // While its program runs, the token is still in use.
        let _ = timeout(clock, CLOSES, held.wait_for(Option::is_none)).await;
        if linked {
            self.files.forget_link()?;
            tracing::info!("The link with Talia Connect is ended");
        }
        if course.told.is_some() {
            self.files.tell(None)?;
        }
        *course = Course::default();
        Ok(())
    }

    fn lend(&self, link: &Link) -> Result<(), FileError> {
        let host = link.host.parse();
        let setting = Setting {
            host: host.map_err(|error| self.files.unreadable(&error))?,
            token_file: self.files.tunnel_token(),
        };
        self.lent.lend(Loan {
            setting,
            id: link.tunnel.since.clone(),
        });
        Ok(())
    }

    /// Whether the tunnel leads here. One that leads to another port of this
    /// machine leads to somebody else.
    fn fits(&self, link: &Link) -> bool {
        !link.revoked && link.tunnel.port == self.linker.port
    }

    /// Links the server. What it had stays until there is another.
    async fn make(
        &self,
        course: &mut Course,
        wish: &Wish,
        before: Option<Link>,
    ) -> Result<(), FileError> {
        match before.filter(|link| self.fits(link)) {
            Some(link) => self.lend(&link)?,
            None => self.lent.end(),
        }
        if course.gave_up.is_some() || !course.asking.is_over(self.now()) {
            return Ok(());
        }
        if course.trouble.is_none() {
            self.tell(course, Word::Linking, None, None);
        }
        let trouble = match self.linked(wish).await {
            Ok((link, token)) => {
                self.files.set_link_and_token(&link, &token)?;
                self.is_new(course);
                self.lend(&link)?;
                self.tell(course, Word::Opening, Some(&link.host), None);
                return Ok(());
            }
            Err(trouble) => trouble,
        };
        let why = trouble.why.clone();
        if trouble.kind == Kind::Later {
            self.later(course, trouble);
            self.tell(course, Word::Retrying, None, Some(why));
        } else {
            course.gave_up = Some(why.clone());
            self.tell(course, Word::Failed, None, Some(why));
        }
        Ok(())
    }

    async fn linked(&self, wish: &Wish) -> Result<(Link, String), Trouble> {
        let signed_in = self.sign_in.current(&wish.place).await?;
        let signed_in = signed_in.ok_or_else(|| Trouble {
            kind: Kind::Unknown,
            why: SIGNED_OUT.to_owned(),
            after: None,
        })?;
        Ok(self.linker.link(wish, &signed_in.access_token).await?)
    }

    /// There is a tunnel that the service has just made.
    fn is_new(&self, course: &mut Course) {
        course.trouble = None;
        course.broken = false;
        course.asking = Pause::default();
        course.asking.wait(self.now(), SOON);
    }

    /// The service may do it later.
    fn later(&self, course: &mut Course, trouble: Trouble) {
        let now = self.now();
        course.asking.grow(now, PAUSE_FIRST, PAUSE_MOST);
        // Up to a quarter more, and never sooner than the service said.
        let long = course
            .asking
            .last
            .mul_f64(1.0 + self.random.next_f64() / 4.0);
        let long = long.max(trouble.after.unwrap_or_default());
        course.asking.wait(now, long);
        course.trouble = Some(trouble.why);
    }

    async fn hold(&self, course: &mut Course, mut link: Link) -> Result<(), FileError> {
        if link.revoked {
            return self.revoked(course, link).await;
        }
        let fits = self.fits(&link);
        if fits {
            self.lend(&link)?;
        } else {
            self.lent.end();
        }
        let state = self.state(&link);
        let now = self.now();
        let ill = !fits || self.is_ill(course, state.as_ref(), now) || course.broken;
        if ill && course.repair.is_over(now) {
            return self.repair(course, link).await;
        }
        if !ill && course.asking.is_over(now) {
            self.register(course, &mut link).await?;
            if link.revoked {
                return self.revoked(course, link).await;
            }
        }
        self.show(course, &link, state.as_ref(), ill);
        Ok(())
    }

    /// How the tunnel of `link` is, if it is held open.
    fn state(&self, link: &Link) -> Option<State> {
        let held = self.lent.held();
        let held = held.borrow();
        let ours = held.as_ref().filter(|held| held.id == link.tunnel.since)?;
        Some(ours.state.clone())
    }

    /// Whether only another tunnel helps. One without a connection comes back
    /// by itself.
    fn is_ill(&self, course: &mut Course, state: Option<&State>, now: Duration) -> bool {
        let since = |was: Option<Duration>, holds: bool| holds.then(|| was.unwrap_or(now));
        course.open_since = since(course.open_since, state == Some(&State::Connected));
        course.unrouted_since = since(course.unrouted_since, state == Some(&State::Unrouted));
        let for_long = |since: Option<Duration>, long| since.is_some_and(|then| now - then >= long);
        if for_long(course.open_since, SETTLED) {
            course.repair = Pause::default();
        }
        for_long(course.unrouted_since, UNROUTED)
            || matches!(
                state,
                Some(State::Failed(Failure::Token(_) | Failure::Elsewhere(_)))
            )
    }

    fn show(&self, course: &mut Course, link: &Link, state: Option<&State>, ill: bool) {
        let host = Some(link.host.as_str());
        if self.own.chosen().ok().flatten().is_some() {
            return self.tell(course, Word::Failed, host, Some(OWN_TUNNEL.to_owned()));
        }
        match state {
            _ if ill => {
                let why = course.trouble.clone();
                let why = why.unwrap_or_else(|| REPAIRS.to_owned());
                self.tell(course, Word::Retrying, host, Some(why));
            }
            Some(State::Connected) => self.tell(course, Word::Open, host, None),
            Some(State::Failed(_)) => {
                let why = state.and_then(State::why);
                self.tell(course, Word::Failed, host, why);
            }
            _ => self.tell(course, Word::Opening, host, state.and_then(State::why)),
        }
    }

    /// The service no longer knows the link. The way in is closed, and the
    /// service asked once in a while whether that was a mistake.
    async fn revoked(&self, course: &mut Course, mut link: Link) -> Result<(), FileError> {
        self.lent.end();
        if course.asking.is_over(self.now()) {
            self.register(course, &mut link).await?;
            if !link.revoked {
                return Ok(());
            }
        }
        self.tell(
            course,
            Word::Failed,
            Some(&link.host),
            Some(REVOKED.to_owned()),
        );
        Ok(())
    }

    async fn register(&self, course: &mut Course, link: &mut Link) -> Result<(), FileError> {
        match self.linker.register(link).await {
            Ok(registered) => {
                course.trouble = None;
                course.asking = Pause::default();
                let holds = HOLDS.mul_f64(1.0 + self.random.next_f64() / 4.0);
                course.asking.wait(self.now(), holds);
                course.broken = registered == Registered::RecoveryRequired;
                if link.revoked {
                    link.revoked = false;
                    self.files.set_link(link)?;
                }
            }
            Err(error) => self.refused(course, link, error.into())?,
        }
        Ok(())
    }

    /// The service did not say yes to a link that is there.
    fn refused(
        &self,
        course: &mut Course,
        link: &mut Link,
        trouble: Trouble,
    ) -> Result<(), FileError> {
        tracing::warn!("Talia Connect: {}", trouble.why);
        match trouble.kind {
            Kind::Later => self.later(course, trouble),
            Kind::Refused => {
                course.trouble = Some(trouble.why);
                course.asking.wait(self.now(), REFUSED);
            }
            Kind::Unknown => {
                course.trouble = None;
                course.asking.wait(self.now(), REFUSED);
                if !link.revoked {
                    link.revoked = true;
                    self.files.set_link(link)?;
                }
            }
        }
        Ok(())
    }

    async fn repair(&self, course: &mut Course, mut link: Link) -> Result<(), FileError> {
        let state = self.state(&link);
        self.show(course, &link, state.as_ref(), true);
        course.repair.grow(self.now(), REPAIR_FIRST, REPAIR_MOST);
        match self.linker.recover(&link).await {
            Ok((link, token)) => {
                self.files.set_link_and_token(&link, &token)?;
                self.is_new(course);
                self.lend(&link)?;
                self.tell(course, Word::Opening, Some(&link.host), None);
            }
            Err(error) => {
                let trouble = Trouble::from(error);
                let later = trouble.kind == Kind::Later;
                self.refused(course, &mut link, trouble)?;
                if link.revoked {
                    return self.revoked(course, link).await;
                }
                if later {
                    // The tunnel was not touched: this was no repair.
                    course.repair = Pause {
                        until: course.asking.until,
                        last: course.repair.last / 2,
                    };
                }
                self.show(course, &link, state.as_ref(), true);
            }
        }
        Ok(())
    }
}
