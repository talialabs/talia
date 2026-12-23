//! Machines reached over SSH, in the window (`apps/desktop/src/ipc/methods/sshEnvironment.ts`,
//! `SshOnboardingClaims.ts` and the web's "Add environment"): adding one, what `ssh` asks on the
//! way, the door each one is behind, and connecting again.
//!
//! One connection is made at a time, on a thread of its own, so that one question is on the screen.
//! A machine's door keeps its address for as long as the app runs: its screen connects to it, and
//! a connection that is made again leads it there.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::Duration;

use rune::{TextEdit, Tx, Waker};
use talia_native_client::http::pair_blocking;
use talia_native_client::ssh::{
    self, Door, Found, Kind, Link, Opening, Options, Question, Saved, SshError, Step, Target,
};
use talia_native_client::{Pairing as Code, Session};

use super::notices::Notice;
use super::{App, Pairing, Phase, Screen};

/// The key of the answer's field.
pub(crate) const ANSWER: &str = "ssh-answer";
pub(crate) const HOST: &str = "ssh-host";

/// The most suggestions shown.
const SUGGESTED: usize = 6;

/// "Add environment" over SSH.
pub struct Form {
    pub host: TextEdit,
    pub user: TextEdit,
    pub port: TextEdit,
    /// The hosts the person's `ssh` settings name.
    pub found: Vec<Found>,
    pub problem: Option<String>,
}

/// A question of `ssh` on the screen.
pub struct Asked {
    pub question: Question,
    pub answer: TextEdit,
}

enum Heard {
    Asks(Question),
    Up(Box<Up>),
    Failed(SshError),
}

/// A connection that was made, and the server behind it.
struct Up {
    link: Link,
    /// The server's port there.
    port: u16,
    /// Of a machine that is added: its sign-in.
    session: Option<Session>,
}

#[derive(Clone, PartialEq, Eq)]
enum Purpose {
    Add,
    /// Of the machine with this environment.
    Again(String),
}

struct Attempt {
    purpose: Purpose,
    target: Target,
    answers: Sender<(u32, String)>,
    heard: Receiver<Heard>,
    asked: Option<Asked>,
}

struct Held {
    door: Door,
    link: Option<Arc<Link>>,
}

#[derive(Default)]
pub struct State {
    /// Which `ssh`. A test's.
    pub options: Options,
    /// Where the hosts to suggest are read, instead of the home folder. A test's.
    pub home: Option<PathBuf>,
    pub form: Option<Form>,
    attempt: Option<Attempt>,
    held: HashMap<String, Held>,
    /// The machines to connect again, in turn.
    due: VecDeque<String>,
    /// Why a machine is not connected. It is not tried again by itself.
    trouble: HashMap<String, String>,
    targets: HashMap<String, Target>,
    /// Added, while the screen asks whether it takes a saved server's place.
    pending: Option<(String, Target, Box<Up>)>,
}

impl State {
    /// The question on the screen, and the machine that asks.
    #[must_use]
    pub fn asked(&self) -> Option<(&Asked, String)> {
        let attempt = self.attempt.as_ref()?;
        Some((attempt.asked.as_ref()?, attempt.target.destination()))
    }

    fn asked_mut(&mut self) -> Option<&mut Asked> {
        self.attempt.as_mut()?.asked.as_mut()
    }

    /// A connection for "Add environment" is being made.
    #[must_use]
    pub fn adding(&self) -> bool {
        matches!(&self.attempt, Some(attempt) if attempt.purpose == Purpose::Add)
    }

    /// How a machine reached over SSH is named where another has its address.
    #[must_use]
    pub fn name(&self, environment_id: &str) -> Option<String> {
        let target = self.targets.get(environment_id)?;
        Some(format!("SSH · {}", target.destination()))
    }

    /// Why a machine is not connected.
    #[must_use]
    pub fn trouble(&self, environment_id: &str) -> Option<&str> {
        self.trouble.get(environment_id).map(String::as_str)
    }

    /// Whether a connection to it is wanted or being made.
    #[must_use]
    pub fn connecting(&self, environment_id: &str) -> bool {
        let under_way = matches!(&self.attempt, Some(attempt)
            if matches!(&attempt.purpose, Purpose::Again(id) if id == environment_id));
        under_way || self.due.iter().any(|id| id == environment_id)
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
        self.attempt = Some(Attempt {
            purpose: Purpose::Add,
            target,
            answers,
            heard,
            asked: Some(Asked {
                question,
                answer: TextEdit::new("").secure(),
            }),
        });
    }

    /// Every connection and door ends.
    pub(crate) fn shut(&mut self) {
        self.attempt = None;
        self.pending = None;
        self.due.clear();
        self.held.clear();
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

/// Signs in, starts the server there and, for a machine that is added, pairs with it. `None` when
/// it was given up.
fn connect(
    options: &Options,
    target: &Target,
    launcher: &str,
    expected: Option<&str>,
    answers: &Receiver<(u32, String)>,
    ask: impl Fn(Question) -> bool,
) -> Result<Option<Up>, SshError> {
    let given_up = || matches!(answers.try_recv(), Err(TryRecvError::Disconnected));
    let mut opening = Opening::start(options, target)?;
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
                // A question that is over is asked again by ssh, or it ends and says why.
                Ok((id, answer)) => drop(opening.answer(id, &answer)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
            },
        }
    };
    let (port, environment) = link.reach(launcher)?;
    let other = |id: &str| id != environment.environment_id;
    if expected.is_some_and(other) {
        return Err(SshError::Failed(format!(
            "{} now runs another talia server than the one saved. Remove it and add it again.",
            target.destination()
        )));
    }
    if given_up() {
        return Ok(None);
    }
    let session = if expected.is_some() {
        None
    } else {
        let code = link.code(launcher)?;
        let door = link.door(port)?;
        let pairing = Code {
            origin: door.origin(),
            code,
        };
        let mut session =
            pair_blocking(&pairing).map_err(|error| SshError::Failed(error.to_string()))?;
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
    /// Opens or puts away "Add environment" over SSH.
    pub fn ssh_form(&mut self, open: bool, tx: &mut Tx) {
        if !open {
            self.ssh.form = None;
            if self.ssh.adding() {
                self.ssh.attempt = None;
            }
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
        let saved =
            |found: &Found| (self.ssh.targets.values()).any(|target| target.alias == found.alias);
        let fits = |found: &&Found| {
            found.alias.to_lowercase().contains(&typed)
                && found.alias.to_lowercase() != typed
                && !saved(found)
        };
        form.found.iter().filter(fits).take(SUGGESTED).collect()
    }

    /// Fills the form with a suggestion and connects to it.
    pub fn ssh_choose(&mut self, alias: &str) {
        if let Some(form) = &mut self.ssh.form {
            form.host.replace_text(alias);
        }
        self.ssh_add();
    }

    /// Connects to what the form names.
    pub fn ssh_add(&mut self) {
        if self.ssh.adding() {
            return;
        }
        let Some(form) = &mut self.ssh.form else {
            return;
        };
        form.problem = None;
        match Target::typed(&form.host.text, &form.user.text, &form.port.text) {
            // What was being connected again waits for this one.
            Ok(target) => {
                if let Some(Attempt {
                    purpose: Purpose::Again(id),
                    ..
                }) = self.ssh.attempt.take()
                {
                    self.ssh.due.push_front(id);
                }
                self.ssh_start(Purpose::Add, target);
            }
            Err(error) => form.problem = Some(error.to_string()),
        }
    }

    fn ssh_start(&mut self, purpose: Purpose, target: Target) {
        let launcher = match Saved::launcher(&self.store) {
            Ok(launcher) => launcher,
            Err(error) => {
                let error = SshError::Failed(format!("Could not save SSH settings: {error}"));
                self.ssh_failed(&purpose, &error);
                return;
            }
        };
        let (answers, answered) = channel();
        let (tell, heard) = channel();
        let expected = match &purpose {
            Purpose::Add => None,
            Purpose::Again(id) => Some(id.clone()),
        };
        let (options, asked_of) = (self.ssh.options.clone(), target.clone());
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let ask = |question| told(&tell, waker.as_ref(), Heard::Asks(question));
            let result = connect(
                &options,
                &asked_of,
                &launcher,
                expected.as_deref(),
                &answered,
                ask,
            );
            let heard = match result {
                Ok(Some(up)) => Heard::Up(Box::new(up)),
                Ok(None) => return,
                Err(error) => Heard::Failed(error),
            };
            told(&tell, waker.as_ref(), heard);
        });
        self.ssh.attempt = Some(Attempt {
            purpose,
            target,
            answers,
            heard,
            asked: None,
        });
    }

    /// Answers the question `id`: a second press finds another one, or none.
    pub fn ssh_answer(&mut self, id: u32) {
        let Some(attempt) = &mut self.ssh.attempt else {
            return;
        };
        let Some(asked) = &attempt.asked else {
            return;
        };
        if asked.question.id != id {
            return;
        }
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
        // Gone with the field: it is kept nowhere here.
        attempt.asked = None;
        let _ = attempt.answers.send((id, answer));
    }

    /// Gives up the connection that asks.
    pub fn ssh_cancel(&mut self) {
        if let Some(attempt) = self.ssh.attempt.take() {
            self.ssh_failed(&attempt.purpose, &SshError::Cancelled);
        }
    }

    pub(crate) fn ssh_answer_field(&mut self) -> &mut TextEdit {
        match self.ssh.asked_mut() {
            Some(asked) => &mut asked.answer,
            None => &mut self.nowhere,
        }
    }

    /// Connects a machine again, as the person asks.
    pub fn ssh_connect(&mut self, environment_id: &str) {
        self.ssh.trouble.remove(environment_id);
        if !self.ssh.connecting(environment_id) && !self.ssh.linked(environment_id) {
            self.ssh.due.push_front(environment_id.to_owned());
        }
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// The address on this computer that the screen of a saved machine connects to; its
    /// connection is made when it has none.
    ///
    /// # Errors
    /// When no port can be listened on.
    pub(super) fn ssh_door(&mut self, environment_id: &str) -> std::io::Result<String> {
        if let Some(target) = Saved::read(&self.store).machines.remove(environment_id) {
            self.ssh.targets.insert(environment_id.to_owned(), target);
        }
        if !self.ssh.held.contains_key(environment_id) {
            let door = Door::open().map_err(std::io::Error::other)?;
            let held = Held { door, link: None };
            self.ssh.held.insert(environment_id.to_owned(), held);
        }
        let origin = self.ssh.held[environment_id].door.origin();
        if !self.ssh.linked(environment_id) && self.ssh.trouble(environment_id).is_none() {
            self.ssh_connect(environment_id);
        }
        Ok(origin)
    }

    fn ssh_failed(&mut self, purpose: &Purpose, error: &SshError) {
        let cancelled = *error == SshError::Cancelled;
        match purpose {
            Purpose::Add => {
                if let Some(form) = &mut self.ssh.form {
                    form.problem = (!cancelled).then(|| error.to_string());
                }
            }
            Purpose::Again(id) => {
                self.ssh.trouble.insert(id.clone(), error.to_string());
                if !cancelled {
                    let name = self.ssh.name(id).unwrap_or_else(|| "SSH".to_owned());
                    let title = format!("{name} is not connected");
                    match self.main_mut() {
                        Some(main) => {
                            main.notify(Notice::error(title).text(error.to_string()));
                        }
                        None => self.say(format!("{title}: {error}")),
                    }
                }
            }
        }
    }

    /// The connection of a saved or added machine is there: its door leads to it.
    fn ssh_hold(&mut self, environment_id: &str, target: Target, up: Up) {
        if !self.ssh.held.contains_key(environment_id) {
            match Door::open() {
                Ok(door) => {
                    let held = Held { door, link: None };
                    self.ssh.held.insert(environment_id.to_owned(), held);
                }
                Err(error) => {
                    self.say(error.to_string());
                    return;
                }
            }
        }
        let link = Arc::new(up.link);
        watch(&link, self.waker.clone());
        if let Some(held) = self.ssh.held.get_mut(environment_id) {
            link.lead(&held.door, up.port);
            held.link = Some(link);
        }
        self.ssh.targets.insert(environment_id.to_owned(), target);
        self.ssh.trouble.remove(environment_id);
        self.ssh.due.retain(|id| id != environment_id);
    }

    /// Keeps an added machine and shows it.
    fn ssh_added(&mut self, target: Target, up: Up, session: Session) {
        let id = session.environment_id.clone();
        let saved = target.clone();
        let written = Saved::change(&self.store, |all| {
            all.machines.insert(id.clone(), saved);
        });
        if let Err(error) = written {
            self.say(format!("Could not save SSH settings: {error}"));
            return;
        }
        let words = format!(
            "{} is ready over an SSH-managed tunnel.",
            target.destination()
        );
        self.ssh_hold(&id, target, up);
        self.ssh.form = None;
        self.take_session(session);
        if let Some(main) = self.main_mut() {
            main.notify(Notice::success(words));
        }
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

    /// A machine that was removed, or is now reached by its own address: its connection ends, and
    /// the server this app started there is stopped.
    pub(super) fn ssh_drop(&mut self, environment_id: &str) {
        let held = self.ssh.held.remove(environment_id);
        self.ssh.due.retain(|id| id != environment_id);
        self.ssh.trouble.remove(environment_id);
        self.ssh.targets.remove(environment_id);
        if matches!(&self.ssh.attempt, Some(attempt)
            if matches!(&attempt.purpose, Purpose::Again(id) if id == environment_id))
        {
            self.ssh.attempt = None;
        }
        let saved = Saved::read(&self.store);
        if !saved.machines.contains_key(environment_id) {
            return;
        }
        let written = Saved::change(&self.store, |all| {
            all.machines.remove(environment_id);
        });
        if let Err(error) = written {
            self.say(format!("Could not save SSH settings: {error}"));
        }
        if let Some(link) = held.and_then(|held| held.link) {
            // What cannot be told now keeps its server; adding it again finds it.
            std::thread::spawn(move || link.stop_server(&saved.launcher));
        }
    }

    /// Hears the connection that is being made, notices one that ended, and starts the next.
    /// True when there is something new to draw.
    pub(crate) fn ssh_tick(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        // The form is of the pairing screen: left, it is given up.
        if !matches!(self.screen, Screen::Pairing(_)) && self.ssh.form.is_some() {
            self.ssh_form(false, tx);
            self.ssh.pending = None;
            changed = true;
        }
        while let Some(attempt) = &mut self.ssh.attempt {
            let heard = match attempt.heard.try_recv() {
                Ok(heard) => heard,
                // Nothing yet; a scene's question has nobody behind it at all.
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            };
            changed = true;
            match heard {
                Heard::Asks(question) => {
                    attempt.asked = Some(Asked {
                        question,
                        answer: TextEdit::new("").secure(),
                    });
                    tx.focus(ANSWER, false);
                }
                Heard::Failed(error) => {
                    if let Some(attempt) = self.ssh.attempt.take() {
                        self.ssh_failed(&attempt.purpose, &error);
                    }
                }
                Heard::Up(mut up) => {
                    let Some(attempt) = self.ssh.attempt.take() else {
                        break;
                    };
                    match (attempt.purpose, up.session.take()) {
                        (Purpose::Again(id), _) => self.ssh_hold(&id, attempt.target, *up),
                        (Purpose::Add, Some(session)) => match self.store.elsewhere(&session) {
                            // As with a pasted link: it gets no saved server's place unasked.
                            Some(was) => {
                                let id = session.environment_id.clone();
                                self.ssh.pending = Some((id, attempt.target, up));
                                let asked = self.time();
                                self.screen = Screen::Pairing(Box::new(Pairing {
                                    phase: Phase::Replace {
                                        was,
                                        session: Box::new(session),
                                        asked,
                                    },
                                    ..Pairing::default()
                                }));
                            }
                            None => self.ssh_added(attempt.target, *up, session),
                        },
                        (Purpose::Add, None) => {}
                    }
                }
            }
        }
        let ended: Vec<String> = (self.ssh.held.iter())
            .filter(|(_, held)| held.link.as_ref().is_some_and(|link| !link.alive()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ended {
            if let Some(held) = self.ssh.held.get_mut(&id) {
                held.link = None;
            }
            self.ssh.due.push_back(id);
            changed = true;
        }
        if self.ssh.attempt.is_none()
            && let Some(id) = self.ssh.due.pop_front()
        {
            changed = true;
            match self.ssh.targets.get(&id).cloned() {
                Some(target) => self.ssh_start(Purpose::Again(id), target),
                None => {
                    let gone = "This device no longer has how to reach it. Add it again.";
                    self.ssh.trouble.insert(id, gone.to_owned());
                }
            }
        }
        changed
    }
}
