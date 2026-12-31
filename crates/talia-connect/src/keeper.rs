//! What the server does by itself about the link: it follows the wish that
//! `talia connect` writes, also while it runs, makes and drops the link, lends
//! its tunnel to `talia-tunnel`, and has a broken one repaired. Upstream:
//! `cloud/managedTunnelStartup.ts` and `cloud/ManagedEndpointRuntime.ts`.
//!
//! One task does all of it, one thing at a time, from what lies in the files.
//! So there is no order of events to get wrong: whatever broke off is found
//! again at the next look. A link that an app brings waits its turn on the
//! [`Desk`]. What this machine asked an account for itself is asked after beside
//! it (`asking.rs`).

mod asking;
mod brought;

use std::sync::Arc;
use std::time::Duration;

use talia_kernel::Env;
use talia_prims::{Random, timeout};
use talia_tunnel::{Failure, Lent, Loan, Setting, State};
use tokio_util::sync::CancellationToken;

use crate::desk::{Brought, Desk};
use crate::files::{FileError, Files, Link, Told, Word};
use crate::link::{LinkError, Linker};
use crate::place::Place;
use crate::reach::{Reach, Wanted};
use crate::service::{Kind, Registered};
use crate::sign_in::{SignIn, SignInError};
use asking::Asking;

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
/// How soon a link is tried again that the service said no to: somebody may look
/// into the matter there.
const REFUSED: Duration = Duration::from_mins(30);
/// The pauses between two repairs of the tunnel, and after a link that could
/// not be kept: each makes a tunnel at Cloudflare.
const REPAIR_FIRST: Duration = Duration::from_mins(2);
const REPAIR_MOST: Duration = Duration::from_mins(30);
/// The first pause when a machine could not be taken out of the account again.
const TAKE_OUT: Duration = Duration::from_secs(5);
/// A tunnel that has been open for so long was repaired.
const SETTLED: Duration = Duration::from_mins(10);
/// Cloudflare's settings of a tunnel come with its first connection.
const UNROUTED: Duration = Duration::from_mins(1);
/// How long the end of the program is waited for.
const CLOSES: Duration = Duration::from_secs(20);

const REVOKED: &str = "This machine was taken out of the account. Run `talia connect` to link it \
    again, or `talia connect unlink`. Without a sign-in here, `talia connect --for <email>` asks \
    for it.";
const OWN_TUNNEL: &str = "The tunnel of `talia tunnel` goes first. Let it go with `talia tunnel \
    remove`, or run `talia connect unlink`.";
const REPAIRS: &str = "Its tunnel does not lead here any more. talia has asked for another one \
    and goes on trying.";
const DIVERTED: &str = "Its settings at Cloudflare lead its tunnel elsewhere, so it is closed. \
    talia has them put right and goes on trying. Should that not help, run `talia connect unlink` \
    and then `talia connect`.";
const STILL_OPEN: &str = "Its cloudflared does not end, so the tunnel may still be open. talia goes on \
    trying to end it. Should that not help, restart talia.";
const LOST: &str = "The link that an app made for this machine cannot be read. Switch Talia Connect \
    on again in the app, or run `talia connect`.";
const LOST_REQUESTED: &str = "The link that this machine had asked for cannot be read. Run `talia \
    connect --for <email>` to ask again.";
const SIGNED_OUT: &str = "This machine is not signed in. Run `talia connect`.";

/// When something may be tried again.
#[derive(Clone, Copy, Default)]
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
    /// It was that this machine's clock is wrong.
    clock: bool,
    asking: Pause,
    /// The service said that the tunnel needs a repair.
    broken: bool,
    /// Whether the service still knows the link, once it has said so. Counts
    /// more than the file, which may be one that cannot be written.
    revoked: Option<bool>,
    repair: Pause,
    /// Since when the tunnel is open, or connected and leads nowhere.
    open_since: Option<Duration>,
    unrouted_since: Option<Duration>,
    /// As the status file has it.
    told: Option<Told>,
    /// That of the link there was before this wish. It holds until there is
    /// another, and is looked after like any other until then.
    former: Option<Box<Course>>,
    /// This is a former one, about which nobody is told.
    quiet: bool,
}

/// Why something was not done, and whether it is worth another try.
struct Trouble {
    kind: Kind,
    why: String,
    after: Option<Duration>,
    /// The service may have begun with it.
    heard: bool,
    clock: bool,
}

impl From<LinkError> for Trouble {
    fn from(error: LinkError) -> Self {
        let said = match &error {
            LinkError::Service(error) => Some(error),
            _ => None,
        };
        Self {
            kind: error.kind(),
            why: error.to_string(),
            after: said.and_then(|said| said.after),
            heard: said.is_some_and(|said| said.heard),
            clock: said.is_some_and(|said| said.clock.is_some()),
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
            heard: false,
            clock: false,
        }
    }
}

pub(crate) struct Keeper {
    pub files: Files,
    /// The user's own tunnel.
    pub own: talia_tunnel::Files,
    pub sign_in: SignIn,
    pub linker: Arc<Linker>,
    /// What the checks of the address ask for.
    pub reach: Arc<Reach>,
    pub desk: Arc<Desk>,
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
        let (mut course, mut asking) = (Course::default(), Asking::default());
        if let Err(error) = self.files.tell(None) {
            tracing::warn!("{error}");
        }
        // A link that is there opens its tunnel at once; what is asked of the
        // service about it can wait a little.
        let spread = SPREAD.mul_f64(self.random.next_f64());
        course.asking.wait(self.now(), spread);
        let mut held = self.lent.held();
        let mut has_own = self.files.has_own_tunnel();
        while !stop.is_cancelled() {
            // What it is doing may be dropped at any point: the next start
            // finds it undone and does it again.
            tokio::select! {
                () = self.turn(&mut course, &mut asking) => {}
                () = stop.cancelled() => {}
            }
            let had_own = std::mem::replace(&mut has_own, self.files.has_own_tunnel());
            if has_own != had_own {
                self.files.link_changed();
            }
            tokio::select! {
                () = self.env.clock.sleep(LOOK) => {}
                Ok(()) = held.changed() => {}
                () = self.desk.news() => {}
                () = asking.answered() => {}
                () = stop.cancelled() => {}
            }
        }
        // Nobody is told of a server that is gone.
        let _ = self.files.tell(None);
    }

    fn tell(&self, course: &mut Course, state: Word, host: Option<&str>, why: Option<String>) {
        if course.quiet {
            return;
        }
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

    async fn turn(&self, course: &mut Course, asking: &mut Asking) {
        while let Some(act) = self.desk.take(&self.files, self.now()) {
            self.take_up(course, act).await;
        }
        self.look(course).await;
        self.ask_after(course, asking).await;
    }

    async fn look(&self, course: &mut Course) {
        if let Err(error) = self.follow(course).await {
            // One of the files. The tunnel stays as it is.
            self.tell(course, Word::Failed, None, Some(error.to_string()));
        }
    }

    async fn follow(&self, course: &mut Course) -> Result<(), FileError> {
        let wish = self.desk.notice(&self.files);
        // Also when a link is wanted again since: the one that was ended goes, and
        // its way in is closed, before anything is done for another. Nor does a
        // wish that cannot be read keep it open.
        let ended = matches!(wish, Ok(None)) || self.desk.is_behind();
        if ended && !self.end(course).await? {
            return Ok(());
        }
        let Some(wish) = wish? else {
            return Ok(());
        };
        let link = match self.files.link() {
            // It helps nobody any more, and another takes its place.
            Err(error) if error.damaged => {
                if course.wish.as_ref() != Some(&wish.since) {
                    tracing::warn!("Talia Connect makes another link: {error}");
                }
                None
            }
            link => link?,
        };
        if course.wish.as_ref() != Some(&wish.since) {
            // Said again: whatever was given up is tried anew, and at once,
            // but for the first look after a start.
            let mut was = std::mem::take(course);
            let first = was.wish.is_none() && link.is_some();
            course.wish = Some(wish.since.clone());
            course.told = was.told.take();
            if first {
                course.asking = was.asking;
            }
            // What is known of the link stays with it.
            let former = was.former.take();
            let of_link = link
                .as_ref()
                .is_some_and(|link| was.wish.as_ref() == Some(&link.wish));
            course.former = if first || of_link {
                Some(Box::new(was))
            } else {
                former
            };
        }
        match link {
            Some(link) if link.wish == wish.since => self.hold(course, link).await,
            // Said again: another link, perhaps with another account.
            link => match &wish.place {
                Some(place) => self.make(course, place, link).await,
                None => {
                    self.lent.end();
                    let lost = if wish.request.is_some() {
                        LOST_REQUESTED
                    } else {
                        LOST
                    };
                    self.tell(course, Word::Failed, None, Some(lost.to_owned()));
                    Ok(())
                }
            },
        }
    }

    /// Nobody wants a link: what is left of one goes. False while its way in may
    /// still be open; until it is closed, nobody is told that it is.
    async fn end(&self, course: &mut Course) -> Result<bool, FileError> {
        // The commands end it without a word. What waits here from before that is
        // not wanted either.
        let _ = self.desk.notice(&self.files);
        let unlinks = self.desk.unlinks();
        if !self.close().await? {
            self.tell(course, Word::Failed, None, Some(STILL_OPEN.to_owned()));
            return Ok(false);
        }
        // `unlink` waits for this, also when it is a former link that ends here.
        self.files.tell(None)?;
        *course = Course {
            quiet: course.quiet,
            ..Course::default()
        };
        self.desk.has_followed(unlinks);
        Ok(true)
    }

    /// Closes the way in, and returns when nothing holds it open: true. Or false
    /// after `most`.
    async fn shut(&self, most: Duration) -> bool {
        self.lent.end();
        let mut held = self.lent.held();
        let clock = self.env.clock.as_ref();
        let ended = timeout(clock, most, held.wait_for(Option::is_none)).await;
        ended.is_some_and(|ended| ended.is_ok())
    }

    /// The way in first, then the link. That goes also when the program of the
    /// tunnel does not end: nobody gets a code with it any more.
    async fn close(&self) -> Result<bool, FileError> {
        let closed = self.shut(CLOSES).await;
        if self.files.has_remains() {
            self.files.aside(Files::forget_link).await?;
            tracing::info!("The link with Talia Connect is ended");
        }
        Ok(closed)
    }

    /// Whether the way in has to close: nobody wants a link any more, or one with
    /// another account since `wish`.
    fn is_unwanted(&self, wish: Option<&str>) -> bool {
        match self.desk.notice(&self.files) {
            // Perhaps with another wish since.
            _ if self.desk.is_behind() => true,
            Ok(None) => true,
            Ok(Some(now)) if wish != Some(now.since.as_str()) => {
                let link = self.files.link().ok().flatten();
                let both = link.zip(now.place);
                both.is_some_and(|(link, place)| self.is_anothers(&link, &place))
            }
            _ => false,
        }
    }

    /// Until [`Self::is_unwanted`].
    async fn unwanted(&self, wish: Option<&str>) {
        let mut ends = self.desk.ends();
        while !self.is_unwanted(wish) {
            tokio::select! {
                () = self.env.clock.sleep(LOOK) => {}
                Ok(()) = ends.changed() => {}
            }
        }
    }

    /// What comes of `asked`, and whether the link was still wanted then. When
    /// it is not, the way in is closed at once and not only after the answer,
    /// which can take minutes; the answer is waited for all the same, as the
    /// service goes on with what it has begun.
    async fn while_wanted<T>(
        &self,
        course: &mut Course,
        asked: impl Future<Output = T>,
    ) -> (T, bool) {
        let wish = course.wish.clone();
        let wish = wish.as_deref();
        tokio::pin!(asked);
        let brought = tokio::select! {
            brought = &mut asked => Some(brought),
            () = self.unwanted(wish) => None,
        };
        let brought = match brought {
            Some(brought) if !self.is_unwanted(wish) => return (brought, true),
            brought => brought,
        };
        if let Err(error) = self.end(course).await {
            // The next look tries it again.
            self.tell(course, Word::Failed, None, Some(error.to_string()));
        }
        match brought {
            Some(brought) => (brought, false),
            None => (self.after_the_end(course, asked).await, false),
        }
    }

    /// What comes of `work`, which goes on after the link was ended. Whoever ends
    /// it again meanwhile does not wait for that.
    async fn after_the_end<T>(&self, course: &mut Course, work: impl Future<Output = T>) -> T {
        tokio::pin!(work);
        let (mut ends, mut held) = (self.desk.ends(), self.lent.held());
        loop {
            let is_open = held.borrow_and_update().is_some();
            // Told is what did not end the first time.
            if !is_open && (self.desk.is_behind() || course.told.is_some()) {
                let _ = self.end(course).await;
            }
            tokio::select! {
                done = &mut work => return done,
                Ok(()) = ends.changed() => {}
                Ok(()) = held.changed() => {}
            }
        }
    }

    /// Writes down `link`, with the token of its tunnel if that is another one.
    async fn keeps(&self, link: &Link, token: Option<String>) -> Result<(), FileError> {
        let link = link.clone();
        let kept = self.files.aside(move |files| match token {
            Some(token) => files.set_link_and_token(&link, &token),
            None => files.set_link(&link),
        });
        kept.await
    }

    fn lend(&self, link: &Link) -> Result<(), FileError> {
        let (Some(host), Some(tunnel)) = (&link.host, &link.tunnel) else {
            self.lent.end();
            return Ok(());
        };
        let host = host.parse();
        let setting = Setting {
            host: host.map_err(|error| self.files.unreadable(&error))?,
            token_file: self.files.tunnel_token(),
        };
        self.lent.lend(Loan {
            setting,
            id: tunnel.since.clone(),
        });
        Ok(())
    }

    /// Whether the tunnel leads here. One that leads to another port of this
    /// machine leads to somebody else.
    fn fits(&self, link: &Link) -> bool {
        let tunnel = link.tunnel.as_ref().filter(|_| link.host.is_some());
        !link.revoked && tunnel.is_some_and(|tunnel| tunnel.port == self.linker.port)
    }

    /// Whether `link` is with an account that this machine is not signed in to
    /// any more.
    fn is_anothers(&self, link: &Link, place: &Place) -> bool {
        let signed_in = self.files.sign_in().ok().flatten();
        let signed_in = signed_in.filter(|signed_in| signed_in.place == *place);
        link.service != place.service
            || signed_in.is_some_and(|signed_in| link.is_anothers(&signed_in))
    }

    /// Links the server. What it had stays until there is another, unless it was
    /// with another account: that one has no way in from now on, however long
    /// the new one takes.
    async fn make(
        &self,
        course: &mut Course,
        place: &Place,
        before: Option<Link>,
    ) -> Result<(), FileError> {
        let before = match before {
            // Without a new wish, signing in alone changes nothing: after a no
            // nobody would make another link.
            Some(link) if course.gave_up.is_none() && self.is_anothers(&link, place) => {
                self.close().await?;
                None
            }
            before => before,
        };
        if course.gave_up.is_some() || !course.asking.is_over(self.now()) {
            return self.meanwhile(course, before).await;
        }
        let gone = course.former.as_ref().and_then(|former| former.revoked);
        match &before {
            Some(link) if self.fits(link) && gone != Some(true) => self.lend(link)?,
            _ => {
                if !self.shut(CLOSES).await {
                    let why = Some(STILL_OPEN.to_owned());
                    self.tell(course, Word::Retrying, None, why);
                    return Ok(());
                }
            }
        }
        if course.trouble.is_none() {
            self.tell(course, Word::Linking, None, None);
        }
        let bearer = match self.bearer(place).await {
            Ok(bearer) => bearer,
            Err(trouble) => {
                self.not_linked(course, trouble);
                return Ok(());
            }
        };
        let wish = course.wish.clone().unwrap_or_default();
        let asked = self.linker.link(&place.service, &wish, &bearer);
        let (linked, wanted) = self.while_wanted(course, asked).await;
        if !wanted {
            let made = linked.ok().map(|(link, _)| link);
            if !self.is_wanted_again(made.as_ref()) {
                self.take_out(course, &place.service, &bearer).await;
            }
            return Ok(());
        }
        match linked {
            Ok((link, token)) => {
                // One that cannot be kept is not made again at once.
                course.asking.grow(self.now(), REPAIR_FIRST, REPAIR_MOST);
                self.keeps(&link, Some(token)).await?;
                self.is_new(course);
                self.lend(&link)?;
                self.tell(course, Word::Opening, link.host.as_deref(), None);
            }
            Err(error) => self.not_linked(course, error.into()),
        }
        Ok(())
    }

    fn not_linked(&self, course: &mut Course, trouble: Trouble) {
        if trouble.kind == Kind::Later {
            self.later(course, trouble);
        } else {
            course.gave_up = Some(trouble.why);
        }
        self.tell_not_linked(course);
    }

    /// Why there is no such link as was wanted, and whether the one before it
    /// leads here.
    fn tell_not_linked(&self, course: &mut Course) {
        let (state, why) = match (&course.gave_up, &course.trouble) {
            (Some(why), _) => (Word::Failed, why),
            (None, Some(why)) => (Word::Retrying, why),
            (None, None) => return,
        };
        let mut why = why.clone();
        let link = self.files.link().ok().flatten();
        let link = link.filter(|link| self.state(link) == Some(State::Connected));
        let host = link.and_then(|link| link.host);
        if let Some(host) = &host {
            why += &format!(" Until there is another link, https://{host} leads here.");
        }
        self.tell(course, state, host.as_deref(), Some(why));
    }

    /// Looks after the link there was `before`, while there is no other yet.
    async fn meanwhile(&self, course: &mut Course, before: Option<Link>) -> Result<(), FileError> {
        if course.told.is_none() {
            self.tell(course, Word::Linking, None, None);
        }
        if let Some(before) = before {
            let mut former = course.former.take().unwrap_or_default();
            former.quiet = true;
            let held = self.hold(&mut former, before).await;
            course.former = Some(former);
            held?;
        } else {
            self.lent.end();
        }
        if !matches!(self.files.wish(), Ok(None)) {
            self.tell_not_linked(course);
        }
        Ok(())
    }

    /// Whether somebody wants what was `made` again, with the same account, or
    /// perhaps the same. At the service it is one link, which is theirs now.
    fn is_wanted_again(&self, made: Option<&Link>) -> bool {
        let is_its = |brought: &Brought| {
            made.is_none_or(|made| made.service == brought.service && made.user == brought.user)
        };
        if self.desk.awaits(&self.files, self.now(), is_its) {
            return true;
        }
        match self.files.wish() {
            Ok(None) => false,
            Ok(Some(wish)) => made
                .zip(wish.place)
                .is_none_or(|(made, place)| !self.is_anothers(made, &place)),
            Err(_) => true,
        }
    }

    /// Takes the machine out of the account again: `talia connect unlink` had
    /// asked for that when the account did not have it yet.
    async fn take_out(&self, course: &mut Course, service: &str, bearer: &str) {
        let mut pause = Pause::default();
        loop {
            let asked = self.linker.unlink(service, bearer);
            let Err(error) = self.after_the_end(course, asked).await else {
                return;
            };
            tracing::warn!("The account may still list this machine. {error}");
            if error.kind() != Kind::Later || pause.last == PAUSE_MOST {
                return;
            }
            pause.grow(self.now(), TAKE_OUT, PAUSE_MOST);
            while !pause.is_over(self.now()) {
                // Another link is wanted, which takes its place there.
                let waits = self.desk.awaits(&self.files, self.now(), |_| true);
                if waits || !matches!(self.files.wish(), Ok(None)) {
                    return;
                }
                if self.desk.is_behind() {
                    let _ = self.end(course).await;
                }
                tokio::select! {
                    () = self.env.clock.sleep(LOOK) => {}
                    () = self.desk.news() => {}
                }
            }
        }
    }

    async fn bearer(&self, place: &Place) -> Result<String, Trouble> {
        let signed_in = self.sign_in.current(place).await?;
        let signed_in = signed_in.ok_or_else(|| Trouble {
            kind: Kind::Unknown,
            why: SIGNED_OUT.to_owned(),
            after: None,
            heard: false,
            clock: false,
        })?;
        Ok(signed_in.access_token)
    }

    /// There is a tunnel that the service has just made.
    fn is_new(&self, course: &mut Course) {
        course.trouble = None;
        course.clock = false;
        course.broken = false;
        course.revoked = None;
        course.former = None;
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
        course.clock = trouble.clock;
        course.trouble = Some(trouble.why);
    }

    async fn hold(&self, course: &mut Course, mut link: Link) -> Result<(), FileError> {
        let revoked = course.revoked.unwrap_or(link.revoked);
        if revoked != link.revoked {
            link.revoked = revoked;
            let _ = self.keeps(&link, None).await;
        }
        if link.revoked {
            return self.revoked(course, link).await;
        }
        if link.tunnel.is_none() {
            self.lent.end();
            self.tell(course, Word::Linked, None, None);
            return Ok(());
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
        let wanted = self.reach.wanted(link.host.as_deref());
        if ill && course.repair.is_over(now) {
            // A repair asks for the tunnel, so it is this ask too. Not where
            // somebody changed its settings: then registering may be enough.
            let elsewhere = matches!(state, Some(State::Failed(Failure::Elsewhere(_))));
            if let Some(wanted) = wanted.filter(|_| !elsewhere) {
                self.reach.asked(wanted);
            }
            return self
                .repair(course, link, wanted == Some(Wanted::Name))
                .await;
        }
        if let Some(wanted) = wanted
            && !ill
        {
            self.reach.asked(wanted);
            return self.ask_again(course, link, wanted).await;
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
        let tunnel = link.tunnel.as_ref()?;
        let ours = held.as_ref().filter(|held| held.id == tunnel.since)?;
        Some(ours.state.clone())
    }

    /// Whether only another tunnel helps. One without a connection comes back
    /// by itself.
    fn is_ill(&self, course: &mut Course, state: Option<&State>, now: Duration) -> bool {
        let since = |was: Option<Duration>, holds: bool| holds.then(|| was.unwrap_or(now));
        course.open_since = since(course.open_since, state == Some(&State::Connected));
        course.unrouted_since = since(course.unrouted_since, state == Some(&State::Unrouted));
        let for_long = |since: Option<Duration>, long| since.is_some_and(|then| now - then >= long);
        if for_long(course.open_since, SETTLED) && !course.broken {
            course.repair = Pause::default();
        }
        for_long(course.unrouted_since, UNROUTED)
            || matches!(
                state,
                Some(State::Failed(Failure::Token(_) | Failure::Elsewhere(_)))
            )
    }

    fn show(&self, course: &mut Course, link: &Link, state: Option<&State>, ill: bool) {
        let host = link.host.as_deref();
        if self.own.chosen().ok().flatten().is_some() {
            return self.tell(course, Word::Failed, host, Some(OWN_TUNNEL.to_owned()));
        }
        match state {
            _ if ill || course.clock => {
                let repairs = match state {
                    Some(State::Failed(Failure::Elsewhere(_))) => DIVERTED,
                    _ => REPAIRS,
                };
                let why = course.trouble.clone();
                let why = why.unwrap_or_else(|| repairs.to_owned());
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
        if link.tunnel.is_some() && course.asking.is_over(self.now()) {
            self.register(course, &mut link).await?;
            if !link.revoked {
                return Ok(());
            }
        }
        let why = Some(REVOKED.to_owned());
        self.tell(course, Word::Failed, link.host.as_deref(), why);
        Ok(())
    }

    async fn register(&self, course: &mut Course, link: &mut Link) -> Result<(), FileError> {
        match self.linker.register(link).await {
            Ok((registered, clock)) => self.registered(course, link, registered, clock).await,
            Err(error) => self.refused(course, link, error.into()).await,
        }
    }

    /// The service knows `link`. `clock`: what is wrong with the one here.
    async fn registered(
        &self,
        course: &mut Course,
        link: &mut Link,
        registered: Registered,
        clock: Option<String>,
    ) -> Result<(), FileError> {
        course.clock = clock.is_some();
        // `status` says it until somebody has put it right.
        let holds = if course.clock { PAUSE_MOST } else { HOLDS };
        let holds = holds.mul_f64(1.0 + self.random.next_f64() / 4.0);
        course.trouble = clock;
        course.asking = Pause::default();
        course.asking.wait(self.now(), holds);
        course.broken = registered == Registered::RecoveryRequired;
        self.is_known(course, link, true).await
    }

    /// The service said whether it still knows `link`.
    async fn is_known(
        &self,
        course: &mut Course,
        link: &mut Link,
        known: bool,
    ) -> Result<(), FileError> {
        course.revoked = Some(!known);
        if !known {
            // Here, and first: it also ends where the link cannot be written, as on a full disk.
            let shut = self.files.aside(|files| files.set_at_home(false)).await;
            if let Err(error) = shut {
                tracing::warn!("{error}");
            }
        }
        if link.revoked == known {
            link.revoked = !known;
            self.keeps(link, None).await?;
        }
        Ok(())
    }

    /// The service did not say yes to a link that is there.
    async fn refused(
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
                course.clock = false;
                course.asking.wait(self.now(), REFUSED);
            }
            Kind::Unknown => {
                course.trouble = None;
                course.clock = false;
                course.asking.wait(self.now(), REFUSED);
                self.lent.end();
                self.is_known(course, link, false).await?;
            }
        }
        Ok(())
    }

    /// What a check found, which only the service can put right. The tunnel
    /// stays as it is, unless the service hands out another one.
    async fn ask_again(
        &self,
        course: &mut Course,
        mut link: Link,
        wanted: Wanted,
    ) -> Result<(), FileError> {
        tracing::warn!(
            "Talia Connect: {}",
            match wanted {
                Wanted::Name =>
                    "public DNS does not have this machine's name; asking for it to be published \
                     again",
                Wanted::Tunnel => "the tunnel does not get through; asking for it again",
            }
        );
        let asked = self.linker.recover(&link, wanted == Wanted::Name);
        let (answered, wanted) = self.while_wanted(course, asked).await;
        if !wanted {
            return Ok(());
        }
        match answered {
            Ok((given, token)) => {
                let tunnel = |link: &Link| link.tunnel.as_ref().map(|it| it.id.clone());
                if (tunnel(&given), &given.host) == (tunnel(&link), &link.host)
                    && self.files.holds_token(&token)
                {
                    return Ok(());
                }
                self.keeps(&given, Some(token)).await?;
                self.is_new(course);
                self.lend(&given)?;
                self.tell(course, Word::Opening, given.host.as_deref(), None);
            }
            Err(error) => {
                self.refused(course, &mut link, error.into()).await?;
                if link.revoked {
                    return self.revoked(course, link).await;
                }
            }
        }
        Ok(())
    }

    async fn repair(
        &self,
        course: &mut Course,
        mut link: Link,
        lost: bool,
    ) -> Result<(), FileError> {
        let state = self.state(&link);
        self.show(course, &link, state.as_ref(), true);
        course.repair.grow(self.now(), REPAIR_FIRST, REPAIR_MOST);
        let drifted = matches!(state, Some(State::Failed(Failure::Elsewhere(_))));
        let asked = self.linker.mend(&link, drifted, lost);
        let (recovered, wanted) = self.while_wanted(course, asked).await;
        if !wanted {
            return Ok(());
        }
        match recovered {
            Ok((link, token)) => {
                self.keeps(&link, token).await?;
                self.is_new(course);
                self.lend(&link)?;
                self.tell(course, Word::Opening, link.host.as_deref(), None);
            }
            Err(error) => {
                self.not_repaired(course, &mut link, error.into()).await?;
                if link.revoked {
                    return self.revoked(course, link).await;
                }
                self.show(course, &link, state.as_ref(), true);
            }
        }
        Ok(())
    }

    async fn not_repaired(
        &self,
        course: &mut Course,
        link: &mut Link,
        trouble: Trouble,
    ) -> Result<(), FileError> {
        let (later, heard) = (trouble.kind == Kind::Later, trouble.heard);
        self.refused(course, link, trouble).await?;
        if later {
            // This was no repair, so the next pause is no longer. But a
            // service that heard it may have been at it with Cloudflare.
            let soon = if heard { REPAIR_FIRST } else { Duration::ZERO };
            course.repair = Pause {
                until: course.asking.until.max(self.now() + soon),
                last: course.repair.last / 2,
            };
        }
        Ok(())
    }
}
