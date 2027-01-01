//! Machines reached over SSH, in the window (`apps/desktop/src/ipc/methods/sshEnvironment.ts`,
//! `SshOnboardingClaims.ts` and the web's "Add environment"): adding one, what `ssh` asks on the
//! way, the door each one is behind, and connecting again.
//!
//! One connection is made at a time, on a thread of its own, so that one question is on the screen.
//! A machine's door keeps its address for as long as the app runs: its screen connects to it, and
//! a connection that is made again leads it there.

pub(crate) mod again;
mod replace;
mod revive;

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rune::{Key, KeyEvent, TextEdit, Tx, WakeKey, Waker};
use talia_native_client::connect::GivenOver;
use talia_native_client::http::{pair_blocking, pair_blocking_expecting};
use talia_native_client::ssh::{
    self, Door, Found, From, Kind, Link, Opening, Options, Question, Saved, SshError, Step, Target,
};
use talia_native_client::time::Millis;
use talia_native_client::{Pairing as Code, Session};

use super::last_work::LastWork;
use super::notices::Notice;
use super::ssh_many::{How, Many};
use super::{App, Pairing, Phase, Screen};

/// The key of the answer's field: one for each question, so that what is typed for one machine
/// is never in the field of another's.
pub(crate) fn answer_key(id: u32) -> String {
    format!("ssh-answer:{id}")
}
/// Whether something is typed for a question of that kind.
pub(crate) fn has_field(kind: Kind) -> bool {
    matches!(kind, Kind::Password | Kind::Passphrase | Kind::Code)
}

pub(crate) const HOST: &str = "ssh-host";
/// What has the keyboard after a half answered question ended by itself: see [`State::strays`].
pub(crate) const STRAYS: &str = "ssh-strays";

/// The most suggestions shown.
const SUGGESTED: usize = 6;
/// How long after a question ended by itself the next one takes no keys: what was being typed
/// for the one is not finished in the other. Nor anywhere else, until no key has come for so long.
const HUSH: Millis = 5000;
/// A "Trust" that comes sooner is the second press of a double click, which has not read the
/// question.
const READING: Millis = 500;
/// How long a machine is away over the ways before the one over SSH until that is made. Making it
/// may ask the person, so a connection that comes right back is waited for.
const PATIENCE: Millis = 3_000;
/// The same where a way comes after SSH, which has to be tried first, or where Talia Connect may
/// carry it, for which the sign-in is read at the start: neither needs a password.
const PATIENCE_FOR_MORE: Millis = 10_000;
/// Looked at so much later than it was to be, the computer has slept: that is not time in which the
/// other ways were tried.
const SLEPT: Millis = 5_000;
/// Looks again at who is away.
const WAITS: WakeKey = WakeKey::new(161);
/// Gives the keyboard free again: see [`App::ssh_lets_strays_go`].
const STRAYS_END: WakeKey = WakeKey::new(304);
const STILL_ADDED: &str = "This machine is still being added over SSH. Try again in a moment.";

/// "Add environment" over SSH.
pub struct Form {
    pub host: TextEdit,
    pub user: TextEdit,
    pub port: TextEdit,
    /// The hosts the person's `ssh` settings name.
    pub found: Vec<Found>,
    pub problem: Option<String>,
}

/// A question of `ssh`.
pub struct Asked {
    /// Which was asked first.
    order: u64,
    /// It came by itself while somebody typed, or took the place of one that was answered: it
    /// is shown aside, and takes no keys until its field is clicked.
    pub quiet: bool,
    pub question: Question,
    pub answer: TextEdit,
    /// Since when it is on the screen.
    shown_at: Millis,
}

enum Heard {
    Asks(Question),
    Up(Box<Up>),
    Failed(SshError),
}

/// A connection that was made, and the server behind it.
pub(super) struct Up {
    link: Link,
    /// The server's port there.
    port: u16,
    /// Of a machine that is added: its sign-in.
    session: Option<Session>,
}

#[derive(Clone, PartialEq, Eq)]
enum Purpose {
    Add,
    /// "Add route" of the machine with this environment.
    Route(String),
    /// Of the machine with this environment.
    Again(String),
    /// Of the list of several: its row there, and the machines that are in talia, with their names.
    Many(String, Vec<(String, String)>),
}

impl Purpose {
    /// Whether it is of the form on the pairing page.
    fn is_of_form(&self) -> bool {
        matches!(self, Self::Add | Self::Route(_))
    }
}

/// How it is with a machine whose way over SSH comes behind another one, and that is not signed in
/// there: that may ask for a password, which nobody needs while the other way is good.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Behind {
    /// It is reached over the other way.
    Good,
    /// It is away since then.
    Away(Millis),
    /// SSH was tried in vain. It goes on ([`again`]) until the machine is reached another way.
    Tried,
}

struct Attempt {
    purpose: Purpose,
    target: Target,
    answers: Sender<(u32, String)>,
    heard: Receiver<Heard>,
    asked: Option<Asked>,
    /// The person asked for this connection, just now.
    wanted: bool,
    /// What [`State::keys`] was when the person pressed for it. None when it began by itself.
    since: Option<u64>,
    /// It had a question for the person.
    has_asked: bool,
    /// It is signed in there.
    signed_in: Arc<AtomicBool>,
    /// Its question waits behind another one, and uses up none of its time.
    hidden: Arc<AtomicBool>,
    code: Arc<OneCode>,
    /// The page was left when the code was already on its way: what comes of it is kept.
    left: bool,
    /// Among the pairing requests: a machine that is removed later is not brought back.
    number: u64,
}

impl Attempt {
    /// It has something that another one would not have: a question that stands, or the sign-in.
    fn is_on_its_way(&self) -> bool {
        self.has_asked || self.signed_in.load(Ordering::Relaxed)
    }
}

/// The code of a machine or a way that is added. Until it is asked for, leaving the page gives the
/// attempt up. After that the machine has a client for this app.
#[derive(Default)]
struct OneCode(AtomicU8);

impl OneCode {
    const USED: u8 = 1;
    const GIVEN_UP: u8 = 2;

    /// Whichever comes first stands.
    fn becomes(&self, what: u8) -> bool {
        let order = Ordering::SeqCst;
        self.0.compare_exchange(0, what, order, order).is_ok()
    }
}

struct Held {
    door: Door,
    link: Option<Arc<Link>>,
}

pub struct Chance(pub fn() -> f64);

impl Default for Chance {
    fn default() -> Self {
        Self(|| {
            let word = talia_native_client::client::random_word();
            u8::from_str_radix(&word[..2], 16).map_or(0.5, |byte| f64::from(byte) / 255.0)
        })
    }
}

/// What is left of a half typed answer: see [`State::strays`].
#[derive(Clone, Copy)]
struct Strays {
    /// When the question ended, or the last key since.
    last: Millis,
    /// A key came that may take the person somewhere, as Tab does.
    may_go: bool,
}

#[derive(Default)]
pub struct State {
    /// Which `ssh`. A test's.
    pub options: Options,
    /// Where the hosts to suggest are read, instead of the home folder. A test's.
    pub home: Option<PathBuf>,
    /// No door can be opened, as when this computer has no port left. A test's.
    pub no_door: bool,
    pub form: Option<Form>,
    /// The list to choose several from.
    pub many: Option<Many>,
    /// One for each machine, so that one that waits for an answer holds up no other.
    attempts: Vec<Attempt>,
    questions: u64,
    /// The question on the screen. It stays there until it is answered or given up.
    shown: Option<u32>,
    /// When a shown question last ended without an answer of the person.
    ended: Option<Millis>,
    /// The machines the person pressed "Connect" for.
    wanted: HashSet<String>,
    /// The machines the person pressed for in any way, and what [`Self::keys`] was then.
    pressed: HashMap<String, u64>,
    /// How many keys have written somewhere, but for those that answered a question of `ssh`. Not
    /// what they wrote, nor where.
    pub(super) keys: u64,
    /// The question that had the keyboard when that was last looked at, and whether something was
    /// typed into it by then.
    holds: Option<(u32, bool)>,
    /// A question ended by itself while its answer was being typed: until the person presses or goes
    /// somewhere, or writes nothing for [`HUSH`], the keyboard is at [`STRAYS`], and the rest of a
    /// password goes nowhere.
    strays: Option<Strays>,
    /// Whether [`Self::strays`] stood when the window was last drawn.
    strays_drawn: Cell<bool>,
    /// When a question last gave the keyboard back, by the window's clock. None once a key or a press
    /// has come since.
    gave_back: Option<f64>,
    /// What began the connection of the form, which is switched off until that has ended, and has the
    /// keyboard again then. With [`Self::keys`] at that time: who has typed since may be in the middle
    /// of a password that `ssh` had not asked for yet.
    from: Option<(String, u64)>,
    /// What a thread of its own has to tell the person.
    notes: Arc<Mutex<Vec<String>>>,
    held: HashMap<String, Held>,
    /// What each machine is still to be told that it is over ([`App::ssh_is_to_end`]).
    given: HashMap<String, GivenOver>,
    /// The machines that SSH is not needed for yet.
    behind: HashMap<String, Behind>,
    /// A way over SSH that was added is on its way to the file.
    pub(super) keeps: bool,
    /// The machines whose way over SSH is on its way to the file after its page was left.
    pub(super) keeps_aside: HashSet<String>,
    /// The machines to connect again, in turn.
    due: VecDeque<String>,
    /// Why a machine is not connected.
    trouble: HashMap<String, String>,
    /// When each machine is tried again, and how often it was.
    tries: HashMap<String, again::Tries>,
    /// The machines whose last connection had no question for the person.
    unasked: HashSet<String>,
    /// The machines that are connected and whose server is not reached.
    revivals: HashMap<String, revive::Revival>,
    /// The connections that are asked whether they still are.
    looks: Vec<again::Look>,
    /// How long one of them has for its answer. A test's.
    pub silence: Option<Duration>,
    /// Chance between 0 and 1, for the waits. A test's.
    pub chance: Chance,
    targets: HashMap<String, Target>,
    /// Added, while the screen asks whether it takes a saved server's place.
    pending: Option<(String, Target, Box<Up>)>,
    /// The machines whose server this app has started, with no connection behind it. A scene's.
    assumed_ours: HashSet<String>,
    /// The machines whose server is being replaced.
    replaced: HashMap<String, replace::Replaced>,
}

impl State {
    /// The question on the screen, and the machine that asks.
    #[must_use]
    pub fn asked(&self) -> Option<(&Asked, String)> {
        let attempt = &self.attempts[self.asking(self.shown?)?];
        Some((attempt.asked.as_ref()?, attempt.target.name()))
    }

    fn question_mut(&mut self, id: u32) -> Option<&mut Asked> {
        let at = self.asking(id)?;
        self.attempts[at].asked.as_mut()
    }

    /// Shows the question that waits, when the one that was shown is over: aside, so that no
    /// key meant for the last one reaches it.
    fn show_next(&mut self, now: Millis) {
        if let Some(id) = self.shown {
            if self.asking(id).is_some() {
                self.mark_hidden();
                return;
            }
            // An answer and "Cancel" forget it themselves: this one ended by itself.
            self.ended = Some(now);
        }
        let next = (self.attempts.iter_mut())
            .filter_map(|attempt| attempt.asked.as_mut())
            .min_by_key(|asked| (asked.quiet, asked.order));
        self.shown = next.map(|asked| {
            asked.quiet = true;
            asked.shown_at = now;
            asked.question.id
        });
        self.mark_hidden();
    }

    /// Whether the keyboard stays where it is when a question comes: something was written since the
    /// press that began the connection, wherever that was, or nobody pressed for it and the keyboard
    /// is where words go (`is_in_words`).
    fn leaves_keyboard(&self, since: Option<u64>, is_in_words: bool) -> bool {
        since.map_or(is_in_words, |since| self.keys > since)
    }

    /// Whether what a question left behind has the keyboard.
    #[must_use]
    pub(crate) fn has_strays(&self) -> bool {
        self.strays.is_some()
    }

    /// Whether no other control may take the keyboard by itself while the window is drawn: there are
    /// strays, or there were a moment ago.
    pub(crate) fn keeps_strays(&self) -> bool {
        self.strays_drawn.replace(self.has_strays()) || self.has_strays()
    }

    fn mark_hidden(&self) {
        for attempt in &self.attempts {
            let behind =
                (attempt.asked.as_ref()).is_some_and(|asked| self.shown != Some(asked.question.id));
            attempt.hidden.store(behind, Ordering::Relaxed);
        }
    }

    /// The attempt whose question is `id`.
    fn asking(&self, id: u32) -> Option<usize> {
        self.attempts.iter().position(|attempt| {
            (attempt.asked.as_ref()).is_some_and(|asked| asked.question.id == id)
        })
    }

    /// A connection for "Add environment" or "Add route" is being made.
    #[must_use]
    pub fn adding(&self) -> bool {
        let of_form = |attempt: &Attempt| attempt.purpose.is_of_form() && !attempt.left;
        self.keeps || self.attempts.iter().any(of_form)
    }

    /// Whether one is still being added whose page was left.
    pub(super) fn is_left(&self) -> bool {
        self.attempts.iter().any(|attempt| attempt.left)
    }

    /// Whether this is still being added, from a page that was left or by the list of several.
    /// Another attempt would use a second code.
    fn adds_aside(&self, route: Option<&str>, target: &Target) -> bool {
        let same = |attempt: &Attempt| {
            let of_route = matches!(&attempt.purpose, Purpose::Route(id) if Some(&**id) == route);
            let adds = !matches!(attempt.purpose, Purpose::Again(_));
            (attempt.left && of_route) || (adds && attempt.target == *target)
        };
        self.attempts.iter().any(same) || route.is_some_and(|id| self.keeps_aside.contains(id))
    }

    /// How a machine reached over SSH is named where another has its address.
    #[must_use]
    pub fn name(&self, environment_id: &str) -> Option<String> {
        let target = self.targets.get(environment_id)?;
        Some(format!("SSH · {}", target.destination()))
    }

    /// How a machine that is reached over SSH is reached.
    #[must_use]
    pub(super) fn target(&self, environment_id: &str) -> Option<Target> {
        self.targets.get(environment_id).cloned()
    }

    /// Why a machine is not connected.
    #[must_use]
    pub fn trouble(&self, environment_id: &str) -> Option<&str> {
        self.trouble.get(environment_id).map(String::as_str)
    }

    /// Whether a connection to it is wanted or being made.
    #[must_use]
    pub fn connecting(&self, environment_id: &str) -> bool {
        let under_way = self
            .attempts
            .iter()
            .any(|attempt| matches!(&attempt.purpose, Purpose::Again(id) if id == environment_id));
        under_way || self.due.iter().any(|id| id == environment_id)
    }

    /// The address of a machine's door, which is opened where there is none.
    fn door(&mut self, environment_id: &str) -> Result<String, SshError> {
        if let Some(held) = self.held.get(environment_id) {
            return Ok(held.door.origin());
        }
        if self.no_door {
            return Err(SshError::Failed("No port is free here.".to_owned()));
        }
        let door = Door::open()?;
        let origin = door.origin();
        let held = Held { door, link: None };
        self.held.insert(environment_id.to_owned(), held);
        Ok(origin)
    }

    /// Whether there is a connection to it.
    #[must_use]
    pub fn linked(&self, environment_id: &str) -> bool {
        let link = self
            .held
            .get(environment_id)
            .and_then(|held| held.link.as_ref());
        link.is_some_and(|link| link.alive())
    }

    /// A question a scene shows, with no connection behind it.
    pub(crate) fn assume_asked(&mut self, target: Target, question: Question) {
        let (answers, _) = channel();
        let (_, heard) = channel();
        self.shown = Some(question.id);
        self.attempts = vec![Attempt {
            purpose: Purpose::Add,
            target,
            answers,
            heard,
            asked: Some(Asked {
                order: 0,
                quiet: false,
                question,
                answer: TextEdit::new("").secure(),
                shown_at: 0,
            }),
            wanted: true,
            since: Some(0),
            has_asked: true,
            signed_in: Arc::default(),
            hidden: Arc::default(),
            code: Arc::default(),
            left: false,
            number: 0,
        }];
    }

    /// In a scene this app has started the server of that machine.
    pub(crate) fn assume_ours(&mut self, environment_id: &str) {
        self.assumed_ours.insert(environment_id.to_owned());
    }

    /// In a scene the last try for that machine failed.
    pub(crate) fn assume_tried(&mut self, environment_id: &str, told: &again::Told, now: Millis) {
        let id = environment_id.to_owned();
        let words = told.why.as_ref().map(|why| why.words.clone());
        self.trouble.insert(id.clone(), words.unwrap_or_default());
        self.tries.insert(id, again::Tries::assumed(told, now));
    }

    /// The question a scene shows stands aside, as one that came by itself while somebody typed.
    pub(crate) fn assume_aside(&mut self) {
        for attempt in &mut self.attempts {
            if let Some(asked) = &mut attempt.asked {
                asked.quiet = true;
            }
        }
    }

    /// The app closes: every connection and door ends.
    pub(super) fn leave(&mut self, last: &mut LastWork) {
        self.attempts.clear();
        self.pending = None;
        self.due.clear();
        self.tries.clear();
        self.looks.clear();
        self.revivals.clear();
        self.replaced.clear();
        let held = std::mem::take(&mut self.held);
        if !held.is_empty() {
            last.add(move || drop(held));
        }
    }
}

/// What the window's thread is told. False when nobody listens any more.
fn told(to: &Sender<Heard>, waker: Option<&Waker>, heard: Heard) -> bool {
    let kept = to.send(heard).is_ok();
    if let Some(waker) = waker {
        waker();
    }
    kept
}

/// Signs in, starts the server there and, for a machine or a way that is added, pairs with it. `None`
/// when it was given up.
fn connect(
    options: &Options,
    target: &Target,
    launcher: &str,
    purpose: &Purpose,
    answers: &Receiver<(u32, String)>,
    (hidden, once, signed_in): (&AtomicBool, &OneCode, &AtomicBool),
    ask: impl Fn(Question) -> bool,
) -> Result<Option<Up>, SshError> {
    let given_up = || matches!(answers.try_recv(), Err(TryRecvError::Disconnected));
    let Some(mut opening) = Opening::start_unless(options, target, given_up)? else {
        return Ok(None);
    };
    let link = loop {
        match opening.step() {
            Step::Ready(link) => break link,
            Step::Failed(error) => return Err(error),
            Step::Asks(question) => {
                if !ask(question) {
                    return Ok(None);
                }
            }
            Step::Waiting => match answers.recv_timeout(Duration::from_millis(50)) {
                Err(RecvTimeoutError::Timeout) if hidden.load(Ordering::Relaxed) => {
                    opening.wait_on();
                }
                // A question that is over is asked again by ssh, or it ends and says why.
                Ok((id, answer)) => drop(opening.answer(id, &answer)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            },
        }
    };
    signed_in.store(true, Ordering::Relaxed);
    // Given up in the last moment: no server is started there.
    if given_up() {
        return Ok(None);
    }
    let (port, environment) = loop {
        match link.reach(launcher) {
            // Its new server comes by itself, and this sign-in is good until then.
            Err(SshError::Updating(_)) if link.alive() && !given_up() => {
                std::thread::sleep(Duration::from_secs(1));
            }
            reached => break reached?,
        }
    };
    let other = |id: &str| id != environment.environment_id;
    match purpose {
        Purpose::Again(id) if other(id) => {
            return Err(SshError::OtherServer(format!(
                "{} now runs another talia server than the one saved. Remove it and add it again.",
                target.destination()
            )));
        }
        // Before a code is asked for. The server there may be of another saved machine: it stays.
        Purpose::Route(id) if other(id) => {
            let label: Vec<&str> = environment.label.split_whitespace().collect();
            return Err(SshError::Failed(format!(
                "That host reaches {}, a different machine. Add it as its own environment instead.",
                label.join(" ")
            )));
        }
        // Nor a second time under another name.
        Purpose::Many(_, here) => {
            let known = { here.iter() }.find(|(id, _)| *id == environment.environment_id);
            if let Some((_, label)) = known {
                return Err(SshError::Failed(format!(
                    "It is in talia already, as \u{201c}{label}\u{201d}."
                )));
            }
        }
        _ => {}
    }
    if given_up() {
        return Ok(None);
    }
    let session = if matches!(purpose, Purpose::Again(_)) {
        None
    } else {
        if !once.becomes(OneCode::USED) {
            return Ok(None);
        }
        let code = link.code(launcher)?;
        let door = link.door(port)?;
        let pairing = Code {
            origin: door.origin(),
            code,
        };
        let paired = match purpose {
            Purpose::Route(id) => pair_blocking_expecting(&pairing, id),
            _ => pair_blocking(&pairing),
        };
        let mut session = paired.map_err(|error| SshError::Failed(error.to_string()))?;
        if other(&session.environment_id) {
            return Err(SshError::Failed(
                "The server changed while it was paired.".to_owned(),
            ));
        }
        session.origin = target.saved_origin();
        Some(session)
    };
    Ok(Some(Up {
        link,
        port,
        session,
    }))
}

/// Wakes the window when the connection ends, for as long as the app holds it.
fn watch(link: &Arc<Link>, waker: Option<Waker>) {
    let Some(waker) = waker else {
        return;
    };
    let watched = Arc::downgrade(link);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(2));
            match watched.upgrade() {
                None => return,
                Some(link) if !link.alive() => break,
                Some(_) => {}
            }
        }
        waker();
    });
}

impl App {
    /// Opens or puts away "Add environment" over SSH. What is under way is given up, unless its code
    /// is being used already: that one goes on by itself, as the web app's does.
    pub fn ssh_form(&mut self, open: bool, tx: &mut Tx) {
        if !open {
            self.ssh.form = None;
            self.ssh.attempts.retain_mut(|attempt| {
                attempt.left |=
                    attempt.purpose.is_of_form() && !attempt.code.becomes(OneCode::GIVEN_UP);
                attempt.left || !attempt.purpose.is_of_form()
            });
            let now = self.time();
            self.ssh.show_next(now);
            return;
        }
        let home = self.ssh.home.clone();
        let home = home.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        let found = home.map(|home| ssh::discover(&home)).unwrap_or_default();
        self.ssh.form = Some(Form {
            host: TextEdit::new(""),
            user: TextEdit::new(""),
            port: TextEdit::new(""),
            found,
            problem: None,
        });
        tx.focus(HOST, false);
    }

    /// The hosts to suggest for what is typed: none that is saved already.
    #[must_use]
    pub fn ssh_suggested(&self) -> Vec<&Found> {
        let Some(form) = &self.ssh.form else {
            return Vec::new();
        };
        let typed = form.host.text.trim().to_lowercase();
        // One known by its port is saved only under that port.
        let saved = |found: &Found| {
            (self.ssh.targets.values()).any(|target| {
                target.alias == found.alias
                    && (found.from == From::Config || target.port == found.port)
            })
        };
        let fits = |found: &&Found| {
            found.alias.to_lowercase().contains(&typed)
                && found.alias.to_lowercase() != typed
                && !saved(found)
        };
        form.found.iter().filter(fits).take(SUGGESTED).collect()
    }

    /// Fills the form on the pairing screen for a saved machine whose pairing is to be made
    /// anew, and says what to press. Nothing for a server that is not reached over SSH.
    pub(super) fn ssh_pair_anew(&mut self, environment_id: &str, tx: &mut Tx) {
        let Some(target) = Saved::read(&self.store).machines.remove(environment_id) else {
            return;
        };
        self.ssh_form(true, tx);
        if let Some(form) = &mut self.ssh.form {
            form.host.replace_text(&target.alias);
            if let Some(user) = &target.username {
                form.user.replace_text(user);
            }
            if let Some(port) = target.port {
                form.port.replace_text(port.to_string());
            }
        }
        self.machines.said = Some(format!(
            "To pair with {} again, press “Add environment” below.",
            target.destination()
        ));
    }

    /// Fills the form with a suggestion and connects to it.
    pub fn ssh_choose(&mut self, found: &Found) {
        if let Some(form) = &mut self.ssh.form {
            form.host.replace_text(&found.alias);
            // `known_hosts` names a key by its port: without it the sign-in would go to
            // whatever listens on 22. A name of the settings carries its own.
            let port = found.port.filter(|_| found.from == From::Known);
            form.port
                .replace_text(port.map(|port| port.to_string()).unwrap_or_default());
        }
        self.ssh_add();
    }

    /// [`Self::ssh_add`], or what does it too, by something of the form with the key `from`. That is
    /// switched off now, and the keyboard would go on to "Close": the next Return, typed after an
    /// answer, would give up what was just answered.
    pub(crate) fn ssh_adds_from(&mut self, from: &str, tx: &mut Tx, adds: impl FnOnce(&mut Self)) {
        let before = self.ssh.adding();
        adds(self);
        if !before && self.ssh.adding() {
            self.ssh.from = Some((from.to_owned(), self.ssh.keys));
            tx.blur();
            // A field that is switched off does not hear that the keyboard has left it. It would take
            // it by itself once it is switched on again, also from somebody who types something else.
            if let Some(form) = &mut self.ssh.form {
                for field in [&mut form.host, &mut form.user, &mut form.port] {
                    field.focused = false;
                }
            }
        }
    }

    /// The connection of the form has ended, and the form is there still: it is gone on with.
    fn ssh_goes_on_with_form(&mut self, tx: &mut Tx) {
        // The rest of an answer comes first.
        if self.ssh.adding() || self.ssh.has_strays() {
            return;
        }
        let Some((from, keys)) = self.ssh.from.take() else {
            return;
        };
        // What has the keyboard may be of a question that is gone, or have held the rest of its answer.
        let of_gone = self.ssh.shown.is_none() && tx.focus_within("ssh-question");
        let is_free = tx.focused().is_none_or(|key| key == STRAYS) || of_gone;
        let is_there = self.ssh.form.is_some() && self.ssh.pending.is_none();
        if is_there && is_free && self.ssh.keys == keys {
            tx.focus(from, false);
        }
    }

    /// Connects to what the form names.
    pub fn ssh_add(&mut self) {
        let asking = matches!(&self.screen, Screen::Pairing(page) if page.phase == Phase::Asking);
        if self.ssh.adding() || asking {
            return;
        }
        let route = self.adds_route_to().map(str::to_owned);
        let no = route.as_ref().and_then(|id| self.takes_no_way_over_ssh(id));
        let Some(form) = &self.ssh.form else {
            return;
        };
        let typed = Target::typed(&form.host.text, &form.user.text, &form.port.text);
        let problem = match (no, typed) {
            (Some(no), _) => no.to_owned(),
            (None, Err(error)) => error.to_string(),
            (None, Ok(target)) if self.ssh.adds_aside(route.as_deref(), &target) => {
                STILL_ADDED.to_owned()
            }
            (None, Ok(target)) => {
                if let Some(form) = &mut self.ssh.form {
                    form.problem = None;
                }
                return self.ssh_start(route.map_or(Purpose::Add, Purpose::Route), target);
            }
        };
        if let Some(form) = &mut self.ssh.form {
            form.problem = Some(problem);
        }
    }

    fn ssh_start(&mut self, purpose: Purpose, target: Target) {
        let launcher = match Saved::launcher(&self.store) {
            Ok(launcher) => launcher,
            Err(error) => {
                let error = SshError::Failed(format!("Could not save SSH settings: {error}"));
                self.ssh_failed(&purpose, &error, false);
                return;
            }
        };
        if let Purpose::Again(id) = &purpose {
            self.ssh_notes(id, "try begins");
            let now = self.time();
            { self.ssh.tries.entry(id.clone()) }
                .or_insert_with(again::Tries::new)
                .begins(now);
        }
        let (answers, answered) = channel();
        let (tell, heard) = channel();
        let asked_for = purpose.clone();
        let (options, asked_of) = (self.ssh.options.clone(), target.clone());
        let waker = self.waker.clone();
        let wanted = match &purpose {
            Purpose::Add | Purpose::Route(_) => true,
            Purpose::Again(id) => self.ssh.wanted.remove(id),
            // The person may do something else by the time that its turn comes.
            Purpose::Many(..) => false,
        };
        let since = match &purpose {
            Purpose::Add | Purpose::Route(_) => Some(self.ssh.keys),
            Purpose::Again(id) => self.ssh.pressed.remove(id),
            Purpose::Many(..) => self.ssh.many.as_ref().map(|many| many.since),
        };
        let hidden = Arc::new(AtomicBool::new(false));
        let behind = Arc::clone(&hidden);
        let code = Arc::new(OneCode::default());
        let once = Arc::clone(&code);
        let signed_in = Arc::new(AtomicBool::new(false));
        let signs_in = Arc::clone(&signed_in);
        std::thread::spawn(move || {
            let ask = |question| told(&tell, waker.as_ref(), Heard::Asks(question));
            let gives = (&*behind, &*once, &*signs_in);
            let result = connect(
                &options, &asked_of, &launcher, &asked_for, &answered, gives, ask,
            );
            let heard = match result {
                Ok(Some(up)) => Heard::Up(Box::new(up)),
                Ok(None) => return,
                Err(error) => Heard::Failed(error),
            };
            told(&tell, waker.as_ref(), heard);
        });
        self.ssh.attempts.push(Attempt {
            purpose,
            target,
            answers,
            heard,
            asked: None,
            wanted,
            since,
            has_asked: false,
            signed_in,
            hidden,
            code,
            left: false,
            number: self.machines.next_number(),
        });
    }

    /// The next one of the list.
    pub(super) fn ssh_start_of_many(&mut self, target: Target) {
        if self.ssh.adds_aside(None, &target) {
            return self.ssh_many_ended(&target.key(), How::Failed(STILL_ADDED.to_owned()));
        }
        let here = { self.machines.known.iter() }
            .map(|one| (one.environment_id.clone(), one.label.clone()))
            .collect();
        self.ssh_start(Purpose::Many(target.key(), here), target);
    }

    /// The list was closed. One whose code is used is kept once it is there.
    pub(super) fn ssh_gives_up_many(&mut self) {
        self.ssh.attempts.retain_mut(|attempt| {
            if !matches!(attempt.purpose, Purpose::Many(..)) {
                return true;
            }
            attempt.left = true;
            !attempt.code.becomes(OneCode::GIVEN_UP)
        });
        let now = self.time();
        self.ssh.show_next(now);
    }

    /// Answers the question `id`: a second press finds another one, or none.
    pub fn ssh_answer(&mut self, id: u32, tx: &mut Tx) {
        let Some(at) = self.ssh.asking(id) else {
            return;
        };
        let attempt = &mut self.ssh.attempts[at];
        let Some(asked) = &attempt.asked else {
            return;
        };
        let answer = match asked.question.kind {
            Kind::HostKey => "yes".to_owned(),
            Kind::Notice => return,
            Kind::Password | Kind::Passphrase | Kind::Code => {
                if asked.answer.text.is_empty() {
                    return;
                }
                asked.answer.text.to_string()
            }
        };
        let is_aside = asked.quiet;
        // Gone with the field: it is kept nowhere here.
        attempt.asked = None;
        let _ = attempt.answers.send((id, answer));
        self.ssh.shown = self.ssh.shown.filter(|shown| *shown != id);
        self.ssh_gives_back(is_aside, tx);
        let now = self.time();
        self.ssh.show_next(now);
    }

    /// The keyboard is back where it was before a question: the second of two presses of Return was
    /// for the question. One that stood aside is no dialog, from which the keyboard goes back: it would
    /// go on to what comes next, as the "Cancel" of the form, and a later Return would press that.
    fn ssh_gives_back(&mut self, is_aside: bool, tx: &mut Tx) {
        if is_aside && tx.focus_within("ssh-question") {
            tx.blur();
        }
        self.ssh.holds = None;
        self.ssh.gave_back = Some(tx.clock());
    }

    /// Gives up the connection that asks the question `id`.
    pub fn ssh_cancel(&mut self, id: u32, tx: &mut Tx) {
        if let Some(at) = self.ssh.asking(id) {
            let attempt = self.ssh.attempts.remove(at);
            let is_aside = attempt.asked.as_ref().is_some_and(|asked| asked.quiet);
            self.ssh_failed(&attempt.purpose, &SshError::Cancelled, true);
            self.ssh.shown = self.ssh.shown.filter(|shown| *shown != id);
            self.ssh_gives_back(is_aside, tx);
            let now = self.time();
            self.ssh.show_next(now);
        }
    }

    /// Notes the question that has the keyboard, unless the one that had it is gone: what becomes of
    /// the keyboard then is for [`Self::ssh_takes_strays`].
    fn ssh_notes_keyboard(&mut self, tx: &Tx) {
        let ssh = &mut self.ssh;
        if ssh.holds.is_some_and(|(id, _)| ssh.asking(id).is_none()) {
            return;
        }
        let holds = { ssh.asked() }.filter(|_| tx.focus_within("ssh-question"));
        ssh.holds = holds.map(|(asked, _)| {
            let id = asked.question.id;
            // Also what is taken back by now: the next try is on its way.
            let is_begun = ssh.holds == Some((id, true)) || !asked.answer.text.is_empty();
            (id, is_begun)
        });
    }

    /// A question that had the keyboard has ended by itself. Was it half answered, the rest must not
    /// be read in what had the keyboard before, nor sent from there. Else the keyboard goes back, and
    /// a press that was on its way does nothing.
    fn ssh_takes_strays(&mut self, tx: &mut Tx) {
        let gone = { self.ssh.holds }.filter(|(id, _)| self.ssh.asking(*id).is_none());
        let Some((_, is_begun)) = gone else {
            return;
        };
        self.ssh.holds = None;
        if is_begun {
            self.ssh.strays = Some(Strays {
                last: self.time(),
                may_go: false,
            });
            tx.focus(STRAYS, false);
        } else {
            self.ssh.gave_back = Some(tx.clock());
        }
    }

    /// Nobody has written anything for a while: what is typed from now on is not the rest of an
    /// answer. True when that is so since now.
    fn ssh_lets_strays_go(&mut self, tx: &mut Tx) -> bool {
        let Some(Strays { last, .. }) = self.ssh.strays else {
            return false;
        };
        let quiet = self.time() - last;
        if (0..HUSH).contains(&quiet) {
            tx.wake_after_key(
                STRAYS_END,
                Duration::from_millis((HUSH - quiet).unsigned_abs()),
            );
            return false;
        }
        self.ssh_ends_strays();
        if tx.focused() == Some(STRAYS) {
            tx.blur();
        }
        true
    }

    /// The rest of the answer has been typed, or given up: nothing typed until now is on its way any
    /// more, and the form may have the keyboard again.
    fn ssh_ends_strays(&mut self) {
        self.ssh.strays = None;
        if let Some((_, keys)) = &mut self.ssh.from {
            *keys = self.ssh.keys;
        }
    }

    /// Whether the question `id` has been on the screen for long enough to be read.
    pub(crate) fn ssh_was_read(&self, id: u32) -> bool {
        let asked = { self.ssh.asking(id) }.and_then(|at| self.ssh.attempts[at].asked.as_ref());
        asked.is_some_and(|asked| !(0..READING).contains(&(self.time() - asked.shown_at)))
    }

    /// The button that answers, which does nothing for its first moment.
    pub fn ssh_press_yes(&mut self, id: u32, tx: &mut Tx) {
        if self.ssh_was_read(id) {
            self.ssh_answer(id, tx);
        }
    }

    pub(crate) fn ssh_answer_field(&mut self, id: u32) -> &mut TextEdit {
        match self.ssh.question_mut(id) {
            Some(asked) => &mut asked.answer,
            None => &mut self.nowhere,
        }
    }

    /// Something is written. Only what answers a question of `ssh` is for it.
    pub(crate) fn ssh_typed(&mut self, tx: &Tx) {
        if !tx.focus_within("ssh-question") {
            self.ssh.keys += 1;
        }
    }

    /// A key before anything else has it. True when it was for a question of `ssh` that is gone, and
    /// goes nowhere.
    pub(crate) fn ssh_keeps_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.ssh_notes_keyboard(tx);
        if matches!(event.key, Key::Modifier { .. }) {
            return false;
        }
        // Before the key counts: the computer may have slept.
        if self.ssh_lets_strays_go(tx) {
            return false;
        }
        if let Some(Strays { may_go, .. }) = self.ssh.strays {
            let elsewhere = tx.focused().is_some_and(|key| key != STRAYS);
            // The person has gone somewhere, as with Tab, or out of everything. Before the window is
            // drawn with the strays nothing has the keyboard either.
            let is_out = tx.focused().is_none() && self.ssh.strays_drawn.get();
            if (elsewhere || is_out) && may_go {
                self.ssh.strays = None;
                return false;
            }
            let mods = event.mods;
            // With Alt a Mac writes, and with Ctrl and Alt other keyboards do.
            let commands = mods.cmd || mods.logo || (mods.ctrl && !mods.alt);
            let was_for_it = match event.key {
                Key::Text(_) => !commands,
                Key::Enter | Key::Escape | Key::Backspace | Key::Delete => true,
                _ => false,
            };
            if was_for_it {
                self.ssh.keys += 1;
            }
            self.ssh.strays = Some(Strays {
                last: self.time(),
                may_go: may_go || !was_for_it,
            });
            if event.key == Key::Escape {
                // Who gives it up is done with it.
                self.ssh_ends_strays();
                tx.blur();
                self.ssh_goes_on_with_form(tx);
            } else if elsewhere && was_for_it {
                // Nobody has gone there: this key came before the window was drawn without the
                // question, or a field that was switched off for it has the keyboard again.
                tx.focus(STRAYS, false);
            }
            return was_for_it;
        }
        let Some(since) = self.ssh.gave_back else {
            return false;
        };
        // A space writes in a field, and elsewhere presses what has the keyboard.
        let presses = match &event.key {
            Key::Enter => true,
            Key::Text(words) => words == " " && !crate::keyboard_view::is_in_words(self, tx),
            _ => false,
        };
        let wait = tx.double_click_interval();
        if presses && (tx.key_repeat() || !crate::keys::settled(since, tx.clock(), wait)) {
            return true;
        }
        self.ssh.gave_back = None;
        false
    }

    /// A press somewhere: the person is done with what a question left behind.
    pub(crate) fn ssh_is_left_behind(&mut self) {
        if self.ssh.strays.take().is_some() {
            // Nor does the form take the keyboard from what was pressed.
            self.ssh.from = None;
        }
        self.ssh.gave_back = None;
    }

    /// The person has pressed something that connects that machine.
    pub(super) fn ssh_is_pressed_for(&mut self, environment_id: &str) {
        let (id, keys) = (environment_id.to_owned(), self.ssh.keys);
        self.ssh.pressed.insert(id, keys);
    }

    /// Connects a machine that is needed now, unless that is under way.
    pub fn ssh_connect(&mut self, environment_id: &str) {
        self.ssh.behind.remove(environment_id);
        self.ssh.trouble.remove(environment_id);
        if self.is_switched_off(environment_id) {
            return;
        }
        if !self.ssh.connecting(environment_id) && !self.ssh.linked(environment_id) {
            let id = environment_id.to_owned();
            let tries = again::Tries::after(self.ssh.tries.get(&id));
            self.ssh.tries.insert(id.clone(), tries);
            self.ssh.due.push_front(id);
        }
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// Reads how a saved machine is reached.
    pub(super) fn ssh_know(&mut self, environment_id: &str) {
        if let Some(target) = Saved::read(&self.store).machines.remove(environment_id) {
            self.ssh.targets.insert(environment_id.to_owned(), target);
        }
    }

    /// The address on this computer that the screen of a saved machine connects to; its
    /// connection is made when it has none, also where there is no such address yet. Not yet where
    /// another way comes first: see [`App::ssh_when_needed`].
    ///
    /// # Errors
    /// When no port can be listened on.
    pub(super) fn ssh_door(&mut self, environment_id: &str) -> Result<String, SshError> {
        self.ssh_know(environment_id);
        let known = self.ssh.behind.contains_key(environment_id);
        if self.place_of_ssh(environment_id).is_some_and(|at| at > 0) {
            if !known && !self.ssh.linked(environment_id) && !self.ssh.connecting(environment_id) {
                let id = environment_id.to_owned();
                self.ssh.behind.insert(id, Behind::Good);
            }
        } else if !self.ssh.linked(environment_id)
            && self.ssh.trouble(environment_id).is_none()
            // One that waits has its time.
            && self.ssh.tries_again(environment_id).is_none()
        {
            self.ssh_connect(environment_id);
        }
        self.ssh.door(environment_id)
    }

    /// `asked`: it had a question for the person.
    fn ssh_failed(&mut self, purpose: &Purpose, error: &SshError, asked: bool) {
        let cancelled = *error == SshError::Cancelled;
        match purpose {
            Purpose::Add | Purpose::Route(_) => {
                if let Some(form) = &mut self.ssh.form {
                    form.problem = (!cancelled).then(|| error.to_string());
                }
            }
            Purpose::Many(row, _) => {
                self.ssh_many_ended(row, How::Failed(error.to_string()));
            }
            Purpose::Again(id) => self.ssh_try_failed(id, error, asked),
        }
    }

    /// The connection of a saved or added machine is there: its door leads to it.
    pub(super) fn ssh_hold(&mut self, environment_id: &str, target: Target, up: Up) {
        // Switched off while the connection was made, which ends here.
        if self.is_switched_off(environment_id) {
            self.ssh.targets.insert(environment_id.to_owned(), target);
            return;
        }
        if let Err(error) = self.ssh.door(environment_id) {
            let asked = !self.ssh.unasked.contains(environment_id);
            self.ssh_try_failed(environment_id, &error, asked);
            return;
        }
        let link = Arc::new(up.link);
        watch(&link, self.waker.clone());
        if let Some(held) = self.ssh.held.get_mut(environment_id) {
            link.lead(&held.door, up.port);
            held.link = Some(link);
        }
        self.ssh.targets.insert(environment_id.to_owned(), target);
        self.ssh.pressed.remove(environment_id);
        self.ssh.trouble.remove(environment_id);
        self.ssh.due.retain(|id| id != environment_id);
        self.ssh.behind.remove(environment_id);
        let now = self.time();
        { self.ssh.tries.entry(environment_id.to_owned()) }
            .or_insert_with(again::Tries::new)
            .opened(now);
        self.ssh_notes(environment_id, "connected");
        // Until now the door led nowhere, and what tried it waits, longer each time.
        self.connect_now(environment_id);
    }

    /// Notes how an added machine is reached, and leads its door there. False when that could not be
    /// written, which is said.
    fn ssh_keeps(&mut self, id: &str, target: Target, up: Up) -> bool {
        let saved = target.clone();
        let written = Saved::change(&self.store, |all| {
            all.machines.insert(id.to_owned(), saved);
        });
        if let Err(error) = written {
            self.is_not_on_again(id);
            self.say(format!("Could not save SSH settings: {error}"));
            return false;
        }
        self.ssh_hold(id, target, up);
        true
    }

    /// Keeps an added machine and shows it.
    fn ssh_added(&mut self, target: Target, up: Up, session: Session) {
        let words = format!(
            "{} is ready over an SSH-managed tunnel.",
            target.destination()
        );
        self.is_on_again(&session.environment_id);
        if !self.ssh_keeps(&session.environment_id, target, up) {
            return;
        }
        self.ssh.form = None;
        self.take_session(session);
        if let Some(main) = self.main_mut() {
            main.notify(Notice::success(words));
        }
    }

    /// Keeps a machine that was added over SSH after its page was left, as one that was paired by its
    /// address is kept ([`App::keep_left_pairing`]). False when it is not, which is said.
    fn ssh_added_aside(&mut self, target: Target, up: Up, session: Session, number: u64) -> bool {
        let id = session.environment_id.clone();
        if self.machines.was_removed_since(&id, number) || self.says_it_is_saved(&session) {
            return false;
        }
        let stays_off = self.is_off_since(&id, number);
        if !stays_off {
            self.is_on_again(&id);
        }
        let keeps = self.ssh_keeps(&id, target, up);
        if keeps && stays_off {
            self.save(session);
        } else if keeps {
            self.keep_left_session(session);
        }
        keeps
    }

    /// Asks whether the machine at `target` takes the place of the route `was`.
    pub(super) fn ssh_asks(&mut self, target: &Target, was: String, session: Session) {
        let id = &session.environment_id;
        self.ssh_know(id);
        // What is noted may lead to another one by now.
        let old = self.ssh.target(id);
        let old = old.filter(|old| old.saved_origin() == was);
        let again = match &mut self.screen {
            Screen::Pairing(pairing) => pairing.again.take(),
            Screen::Main(_) => None,
        };
        let asked = self.time();
        self.screen = Screen::Pairing(Box::new(Pairing {
            hosts: old.map(|old| [target.name(), old.name()]),
            again: again.filter(|(of, _)| of == id),
            phase: Phase::Replace {
                was,
                session: Box::new(session),
                asked,
            },
            ..Pairing::default()
        }));
    }

    /// The answer to whether an added machine takes a saved server's place.
    pub(super) fn ssh_replace(&mut self, session: &Session, replace: bool) -> bool {
        let id = &session.environment_id;
        let Some((_, target, up)) = self.ssh.pending.take_if(|(of, ..)| of == id) else {
            return false;
        };
        if replace {
            self.ssh_added(target, *up, session.clone());
        }
        replace
    }

    /// Ends what there is to a machine here and forgets how to reach it. What is left: how it
    /// was reached and the connection, when it was one over SSH.
    fn ssh_end(&mut self, environment_id: &str) -> Option<(Target, Saved, Option<Arc<Link>>)> {
        let held = self.ssh_let_go(environment_id);
        self.ssh.targets.remove(environment_id);
        let saved = Saved::read(&self.store);
        let target = saved.machines.get(environment_id)?.clone();
        let written = Saved::change(&self.store, |all| {
            all.machines.remove(environment_id);
        });
        if let Err(error) = written {
            self.say(format!("Could not save SSH settings: {error}"));
        }
        Some((target, saved, held.and_then(|held| held.link)))
    }

    /// Ends the connection to a machine that is switched off, and what was to make it anew. How it
    /// is reached stays, and so does the server there with its agents, unlike upstream, which stops
    /// it: they may be at work, and other devices may be connected to it.
    pub(super) fn ssh_rest(&mut self, environment_id: &str) {
        self.ssh_let_go(environment_id);
    }

    fn ssh_let_go(&mut self, environment_id: &str) -> Option<Held> {
        let held = self.ssh.held.remove(environment_id);
        self.ssh.due.retain(|id| id != environment_id);
        self.ssh.wanted.remove(environment_id);
        self.ssh.pressed.remove(environment_id);
        self.ssh.trouble.remove(environment_id);
        self.ssh.behind.remove(environment_id);
        self.ssh.tries.remove(environment_id);
        if let Some(one) = self.ssh.revivals.remove(environment_id) {
            one.is_let_go();
        }
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.told_of_ssh(None);
        }
        self.ssh.attempts.retain(
            |attempt| !matches!(&attempt.purpose, Purpose::Again(id) if id == environment_id),
        );
        let now = self.time();
        self.ssh.show_next(now);
        held
    }

    /// A machine that is now reached by its own address: only the connection ends. Its server
    /// is the one that is used now.
    pub(super) fn ssh_unlink(&mut self, environment_id: &str) {
        let ending = self.ssh_ending(environment_id);
        self.ssh_end(environment_id);
        if let Some(ending) = ending {
            std::thread::spawn(ending);
        }
    }

    /// The way over SSH was taken away, and another one is about to be saved: the connection stays, and what
    /// was given over the one before ends.
    pub(super) fn ssh_ends_given(&mut self, environment_id: &str) {
        if let Some(ending) = self.ssh_ending(environment_id) {
            std::thread::spawn(ending);
        }
    }

    /// The way over SSH was taken away, or the machine: the machine is told that what it `given` this
    /// device for its other addresses is over, before the connection ends.
    pub(super) fn ssh_is_to_end(&mut self, environment_id: &str, given: Option<GivenOver>) {
        if let Some(given) = given {
            self.ssh.given.insert(environment_id.to_owned(), given);
        }
    }

    /// What tells it, for a thread of its own.
    fn ssh_ending(&mut self, environment_id: &str) -> Option<impl FnOnce() + Send + use<>> {
        let given = self.ssh.given.remove(environment_id)?;
        let key = self.device_key()?;
        let held = self.ssh.held.get(environment_id);
        let there = held.and_then(|held| Some((held.link.clone()?, held.door.leads_to()?)));
        let there = there.filter(|(link, _)| link.alive());
        Some(move || {
            // The door of the screen is closed by now.
            let door = { there.as_ref() }.and_then(|(link, port)| link.door(*port).ok());
            let origin = door.as_ref().map(Door::origin);
            given.end_blocking(&key, origin.as_deref());
        })
    }

    /// A machine that was removed: the server this app started there is stopped, or the person
    /// is told that it still runs.
    pub(super) fn ssh_drop(&mut self, environment_id: &str) {
        if let Some(one) = self.ssh.revivals.get(environment_id) {
            one.is_removed();
        }
        let ending = self.ssh_ending(environment_id);
        let Some((target, saved, link)) = self.ssh_end(environment_id) else {
            if let Some(ending) = ending {
                std::thread::spawn(ending);
            }
            return;
        };
        let there = target.destination();
        let notes = Arc::clone(&self.ssh.notes);
        let waker = self.waker.clone();
        let tell = move |words: String| {
            notes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(words);
            if let Some(waker) = &waker {
                waker();
            }
        };
        match link.filter(|link| link.alive()) {
            Some(link) => {
                std::thread::spawn(move || {
                    // While the server is there.
                    if let Some(ending) = ending {
                        ending();
                    }
                    if let Err(error) = link.stop_server(&saved.launcher) {
                        tell(format!(
                            "The talia server on {there} could not be stopped: {error}"
                        ));
                    }
                });
            }
            None => {
                if let Some(ending) = ending {
                    std::thread::spawn(ending);
                }
                tell(format!(
                    "{there} was removed, but its talia server may still run there, as this app \
                     was not signed in. To stop it, add the machine again and remove it while \
                     connected."
                ));
            }
        }
    }

    /// Another running app took the way over SSH of a machine away: nothing is left to connect.
    fn ssh_drop_removed(&mut self) {
        let held = self.ssh.held.keys().chain(self.ssh.behind.keys());
        let held: HashSet<String> = held.cloned().collect();
        for id in held {
            if self.lost_ssh(&id) {
                // The list may be older than what is held.
                self.read_machines();
                if self.lost_ssh(&id) {
                    self.ssh_goes(&id);
                }
            }
        }
    }

    /// Whether another running app took the way over SSH, or the whole machine, away: looked up in
    /// the file, as this app hears of it only when it reads that. SSH may ask for a password, so it
    /// is not begun by a list that is older. Not when the file does not say it for sure, or while a
    /// pairing of this app is on its way there.
    fn ssh_was_taken_away(&mut self, environment_id: &str) -> bool {
        !self.machines.is_being_saved(environment_id)
            && self.read_all_machines()
            && self.place_of_ssh(environment_id).is_none()
    }

    fn ssh_goes(&mut self, environment_id: &str) {
        self.ssh_unlink(environment_id);
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.open_in.ssh = None;
        }
    }

    /// Notes the machines whose way over SSH stands behind another one by now, and is not connected.
    fn ssh_stands_behind(&mut self) {
        let held: Vec<String> = { self.ssh.held.iter() }
            .filter(|(id, held)| held.link.is_none() && !self.ssh.behind.contains_key(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in held {
            if self.is_ssh_behind(&id) && !self.ssh.connecting(&id) {
                let is_tried =
                    self.ssh.trouble(&id).is_some() || self.ssh.tries_again(&id).is_some();
                let how = if is_tried {
                    Behind::Tried
                } else {
                    Behind::Good
                };
                self.ssh.behind.insert(id, how);
            }
        }
    }

    /// Makes the connections over SSH that come behind another way and are needed now: the machine
    /// stays away over every other one, or SSH was put before them. That begins it also after a
    /// failed try, as upstream connects anew after each change of the order. When to look again, for
    /// one that has just gone away.
    fn ssh_when_needed(&mut self) -> Option<Millis> {
        self.ssh_drops_unneeded();
        self.ssh_stands_behind();
        let now = self.time();
        let mut next = None;
        let behind: Vec<_> = { self.ssh.behind.iter() }
            .map(|(id, how)| (id.clone(), *how))
            .collect();
        for (id, how) in behind {
            let Some(place) = self.place_of_ssh(&id) else {
                continue;
            };
            let patience = match self.has_slower_way_than_ssh(&id) {
                true => PATIENCE_FOR_MORE,
                false => PATIENCE,
            };
            let waits = |since: Millis| (since..since + patience + SLEPT).contains(&now);
            let needed = match how {
                _ if place == 0 => true,
                _ if self.is_carried_without_ssh(&id) => {
                    // Nobody is asked for a password that is not needed.
                    if !self.ssh.connecting(&id) {
                        self.ssh.tries.remove(&id);
                    }
                    self.ssh.behind.insert(id, Behind::Good);
                    continue;
                }
                Behind::Tried => false,
                Behind::Away(since) if waits(since) && now < since + patience => {
                    next = next.into_iter().chain([since + patience]).min();
                    false
                }
                Behind::Away(since) if waits(since) => true,
                Behind::Good | Behind::Away(_) => {
                    self.ssh.behind.insert(id.clone(), Behind::Away(now));
                    next = next.into_iter().chain([now + patience]).min();
                    false
                }
            };
            if needed {
                self.ssh_connect(&id);
            }
        }
        next
    }

    /// Hears the connection that is being made, notices one that ended, and starts the next.
    /// True when there is something new to draw.
    pub(crate) fn ssh_tick(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        self.ssh_notes_keyboard(tx);
        // The form is of the pairing screen: left, it is given up.
        if !matches!(self.screen, Screen::Pairing(_)) && self.ssh.form.is_some() {
            self.ssh_form(false, tx);
            self.ssh.pending = None;
            changed = true;
        }
        let notes =
            std::mem::take(&mut *(self.ssh.notes.lock()).unwrap_or_else(PoisonError::into_inner));
        for words in notes {
            self.say(words);
            changed = true;
        }
        let mut at = 0;
        while at < self.ssh.attempts.len() {
            // Nothing yet; a scene's question has nobody behind it at all.
            let Ok(heard) = self.ssh.attempts[at].heard.try_recv() else {
                at += 1;
                continue;
            };
            changed = true;
            match heard {
                Heard::Asks(question) => {
                    self.ssh.questions += 1;
                    let order = self.ssh.questions;
                    let now = self.time();
                    // Asked again, the one before has ended.
                    self.ssh.attempts[at].asked = None;
                    self.ssh.show_next(now);
                    let hushed =
                        (self.ssh.ended).is_some_and(|ended| (0..HUSH).contains(&(now - ended)));
                    let attempt = &mut self.ssh.attempts[at];
                    attempt.has_asked = true;
                    // It takes the keys from nobody who types: what was meant for another field
                    // would go to ssh.
                    let since = attempt.since;
                    let in_words = crate::keyboard_view::is_in_words(self, tx);
                    let quiet = hushed || self.ssh.leaves_keyboard(since, in_words);
                    let attempt = &mut self.ssh.attempts[at];
                    let id = question.id;
                    attempt.asked = Some(Asked {
                        order,
                        quiet,
                        question,
                        answer: TextEdit::new("").secure(),
                        shown_at: now,
                    });
                    // It takes the place of one that is aside and that nobody has begun to
                    // answer, and of no other.
                    let stays = self.ssh.asked().is_some_and(|(now, _)| {
                        let begun = !now.answer.text.is_empty()
                            || tx.focus_within(&answer_key(now.question.id));
                        now.question.id != id && (!now.quiet || quiet || begun)
                    });
                    if !stays {
                        // The one it takes the place of waits, and is not one that ended.
                        // Its field takes the keyboard as it comes, and gives it back.
                        self.ssh.shown = Some(id);
                    }
                }
                Heard::Failed(error) => {
                    let attempt = self.ssh.attempts.remove(at);
                    // Nobody waits for the words of one whose page was left.
                    if !attempt.left {
                        self.ssh_failed(&attempt.purpose, &error, attempt.has_asked);
                    }
                }
                Heard::Up(mut up) => {
                    let attempt = self.ssh.attempts.remove(at);
                    let id = match (&attempt.purpose, &up.session) {
                        (Purpose::Again(id), _) => Some(id),
                        (_, session) => session.as_ref().map(|session| &session.environment_id),
                    };
                    if let Some(id) = id {
                        if attempt.has_asked {
                            self.ssh.unasked.remove(id);
                        } else {
                            self.ssh.unasked.insert(id.clone());
                        }
                    }
                    match (attempt.purpose, up.session.take()) {
                        (Purpose::Again(id), _) => {
                            self.ssh_hold(&id, attempt.target, *up);
                            if self.ssh.linked(&id) {
                                self.ssh_mends_own_way(&id, attempt.wanted);
                            }
                        }
                        (Purpose::Add, Some(session)) if attempt.left => {
                            self.ssh_added_aside(attempt.target, *up, session, attempt.number);
                        }
                        (Purpose::Add, Some(session)) => match self.gives_way_asked(&session) {
                            // As with a pasted link: it gets no saved server's place unasked.
                            Some(was) => {
                                let id = session.environment_id.clone();
                                self.ssh_asks(&attempt.target, was, session);
                                self.ssh.pending = Some((id, attempt.target, up));
                            }
                            None => self.ssh_added(attempt.target, *up, session),
                        },
                        (Purpose::Route(_), Some(session)) => {
                            let of = (attempt.left, attempt.number);
                            self.take_way(session, Some((attempt.target, up)), of);
                        }
                        (Purpose::Many(row, _), Some(session)) => {
                            let label = session.label.clone();
                            let is_kept =
                                self.ssh_added_aside(attempt.target, *up, session, attempt.number);
                            let how = if is_kept {
                                How::Added(label)
                            } else {
                                How::Failed("It was not saved.".to_owned())
                            };
                            self.ssh_many_ended(&row, how);
                        }
                        (Purpose::Add | Purpose::Route(_) | Purpose::Many(..), None) => {}
                    }
                }
            }
        }
        self.ssh_drop_removed();
        // One that is connected: what still asks for it asks for nothing.
        let held = &self.ssh.held;
        self.ssh.attempts.retain(|attempt| {
            !matches!(&attempt.purpose, Purpose::Again(id)
                if (held.get(id)).is_some_and(|held| held.link.as_ref().is_some_and(|link| link.alive())))
        });
        let silent = self.ssh_silent();
        let ended: Vec<String> = (self.ssh.held.iter())
            .filter(|(id, held)| {
                { held.link.as_ref() }.is_some_and(|link| !link.alive() || silent.contains(id))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ended {
            if let Some(held) = self.ssh.held.get_mut(&id) {
                held.link = None;
            }
            // Another way may carry the machine, or come back in a moment: a computer that woke up.
            if self.is_ssh_behind(&id) {
                self.ssh_notes(&id, "ended, and another way comes first");
                self.ssh.tries.remove(&id);
                self.ssh.behind.insert(id, Behind::Good);
            } else {
                self.ssh_ended(&id);
            }
            changed = true;
        }
        let (revives, new) = self.ssh_revives();
        changed |= new;
        let due = [self.ssh_when_needed(), self.ssh_begins_due(), revives];
        if let Some(due) = due.into_iter().flatten().min() {
            tx.wake_at_unix_key(WAITS, due);
        }
        let before = self.ssh.shown;
        let now = self.time();
        self.ssh.show_next(now);
        changed |= before != self.ssh.shown;
        while let Some(id) = self.ssh.due.pop_front() {
            changed = true;
            if self.ssh.connecting(&id) {
                continue;
            }
            if self.ssh_was_taken_away(&id) {
                self.ssh_goes(&id);
                continue;
            }
            if self.ssh_waits_for_network(&id) {
                continue;
            }
            match self.ssh.targets.get(&id).cloned() {
                Some(target) => self.ssh_start(Purpose::Again(id), target),
                None => {
                    let gone = "This device no longer has how to reach it. Add it again.";
                    let gone = SshError::Refused(gone.to_owned());
                    self.ssh_try_failed(&id, &gone, false);
                }
            }
        }
        self.ssh_takes_strays(tx);
        changed |= self.ssh_lets_strays_go(tx);
        self.ssh_goes_on_with_form(tx);
        changed |= self.ssh_tells();
        // One that was left and failed says nothing, and the list may wait for it.
        if changed {
            self.ssh_many_next();
        }
        changed
    }
}
