//! "Pull request sharing" in the running app: the calls a screen holds back for the router
//! (`talia_native_client::pull_sharing::route`), sent on the connections of the screens of the
//! machines it chooses, and answered on the screen that asked.
//!
//! While no machine is trusted a screen holds nothing back, and every call goes as before.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll, Waker};

use serde_json::{Value, json};
use talia_native_client::client::Call;
use talia_native_client::pull_sharing::route::{
    self, Heard, Machines, Memory, Said, Say, question,
};
use talia_native_client::pull_sharing::{Permission, Trusted, is_local, permission_of};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Refusal, Store, commits, pull_review};

use super::{App, Connection, Main};

/// What one screen holds back.
#[derive(Default)]
pub(crate) struct Held {
    /// Some machine is trusted, so its pull request calls go through the router.
    pub(crate) on: bool,
    pub(crate) asked: Vec<(u64, Call)>,
    /// The section of the settings is unfolded.
    pub(crate) unfolded: bool,
    /// The machine whose list of choices is open there.
    pub(crate) choosing: Option<String>,
    /// The saved address of the session it was opened with. A scene has none.
    pub(crate) saved: Option<String>,
    /// It was connected at the last step.
    connected: bool,
    /// Tells this screen from a later one of the same server.
    screen: Rc<()>,
}

/// The address of the server a screen talks to. The saved list may say another, where saving the
/// new pairing failed.
pub(super) fn address(main: &Main) -> &str {
    // Over SSH `main.origin` is the door here, which is not where the server is.
    main.sharing.saved.as_deref().unwrap_or(&main.origin)
}

fn is_connected(main: &Main) -> bool {
    matches!(main.view.connection, Connection::Connected { .. })
}

/// The machines as they were at the last step, for the router to look at while it runs.
struct Seen {
    id: String,
    /// The address of its screen.
    origin: String,
    /// All that it is reached at: what trust is held against.
    ways: Vec<String>,
    connected: bool,
    checks: bool,
}

struct Desk {
    store: Store,
    clock: Cell<fn() -> Millis>,
    seen: RefCell<Vec<Seen>>,
    /// Questions for machines, to be sent at the next step.
    out: RefCell<Vec<(String, Call, Say)>>,
}

impl Desk {
    fn seen<T>(&self, machine: &str, read: impl FnOnce(&Seen) -> T) -> Option<T> {
        let seen = self.seen.borrow();
        seen.iter().find(|one| one.id == machine).map(read)
    }
}

impl Machines for Desk {
    fn known(&self) -> Vec<String> {
        self.seen
            .borrow()
            .iter()
            .map(|one| one.id.clone())
            .collect()
    }

    fn permission(&self, machine: &str) -> Permission {
        // Read from the file every time: turned off counts for the very next call.
        let trusted = self.store.pull_sharing();
        self.seen(machine, |one| permission_of(&trusted, machine, &one.ways))
            .unwrap_or_default()
    }

    fn connected(&self, machine: &str) -> bool {
        self.seen(machine, |one| one.connected) == Some(true)
    }

    fn local(&self, machine: &str) -> bool {
        self.seen(machine, |one| is_local(&one.origin)) == Some(true)
    }

    fn checks(&self, machine: &str) -> bool {
        self.seen(machine, |one| one.checks) == Some(true)
    }

    fn now(&self) -> i64 {
        (self.clock.get())()
    }

    fn ask(&self, machine: &str, call: Call) -> Heard {
        let (say, heard) = question();
        self.out.borrow_mut().push((machine.to_owned(), call, say));
        heard
    }
}

struct Job {
    origin: String,
    screen: Weak<()>,
    number: u64,
    router: Pin<Box<dyn Future<Output = Said>>>,
}

pub(crate) struct State {
    desk: Rc<Desk>,
    memory: Rc<RefCell<Memory>>,
    jobs: Vec<Job>,
}

impl State {
    pub(super) fn new(store: Store, clock: fn() -> Millis) -> Self {
        Self {
            desk: Rc::new(Desk {
                store,
                clock: Cell::new(clock),
                seen: RefCell::default(),
                out: RefCell::default(),
            }),
            memory: Rc::default(),
            jobs: Vec::new(),
        }
    }
}

/// An error of another machine says whose it is.
fn of(label: &str, refusal: Refusal) -> Refusal {
    if refusal.never_sent() {
        return refusal;
    }
    // Judged before the name is in front: it would hide how the words start.
    let open = pull_review::unsure(&refusal);
    let error = serde_json::from_str::<Value>(&refusal.text).ok();
    let mut error = match error.filter(Value::is_object) {
        Some(mut error) => {
            let detail = error["detail"].as_str().map_or_else(
                || format!("{label} could not do it."),
                |detail| format!("{label}: {detail}"),
            );
            error["detail"] = json!(detail);
            error
        }
        None => {
            let detail = format!("{label}: {}", commits::refusal_words(&refusal));
            if !open {
                return Refusal {
                    text: detail,
                    ..refusal
                };
            }
            json!({ "detail": detail })
        }
    };
    if open {
        error[pull_review::MAYBE_DONE] = json!(true);
    }
    Refusal {
        text: error.to_string(),
        ..refusal
    }
}

impl App {
    /// Whether any machine is trusted: screens hold their pull request calls back only then.
    pub(super) fn sharing_on(&self) -> bool {
        !self.store.pull_sharing().is_empty()
    }

    /// The machines this app was told to trust.
    pub(crate) fn pull_sharing(&self) -> Vec<Trusted> {
        self.store.pull_sharing()
    }

    /// The address of a machine: of its screen, else the saved one.
    pub(crate) fn machine_origin(&self, environment_id: &str) -> Option<String> {
        if let Some(main) = self.screen_of(environment_id) {
            return Some(address(main).to_owned());
        }
        let mut known = self.machines.known.iter();
        let found = known.find(|one| one.environment_id == environment_id);
        found.map(|one| one.origin.clone())
    }

    /// The addresses of a machine that trust is held against: the saved ones, or that of its screen
    /// alone where the list does not have it, as a new pairing may not be saved.
    pub(crate) fn machine_ways(&self, environment_id: &str) -> Vec<String> {
        let mut known = self.machines.known.iter();
        let saved = known.find(|one| one.environment_id == environment_id);
        let saved = saved.map_or(&[][..], |one| self.ways_of(one));
        let origin = self.screen_of(environment_id).map(address);
        match origin {
            Some(origin) if !saved.iter().any(|way| way == origin) => vec![origin.to_owned()],
            _ => saved.to_vec(),
        }
    }

    /// A choice made on the page: saved, or said to be not saved.
    pub(crate) fn choose_pull_sharing(&mut self, environment_id: &str, permission: Permission) {
        if self.set_pull_sharing(environment_id, permission).is_err() {
            self.say("Could not save pull request routing permission".to_owned());
        }
    }

    /// Says what a machine takes part in. It holds for the very next call.
    ///
    /// # Errors
    /// When it cannot be saved; nothing has changed then.
    pub(crate) fn set_pull_sharing(
        &mut self,
        environment_id: &str,
        permission: Permission,
    ) -> std::io::Result<()> {
        let ways = self.machine_ways(environment_id);
        self.store
            .keep_pull_sharing(environment_id, &ways, permission)?;
        self.tell_sharing();
        Ok(())
    }

    /// Takes back what a machine was let do.
    pub(super) fn drop_pull_sharing(&mut self, environment_id: &str) {
        if let Err(error) = self.store.forget_pull_sharing(environment_id) {
            self.say(format!(
                "Could not take back pull request routing permission: {error}"
            ));
        }
        self.tell_sharing();
    }

    pub(super) fn tell_sharing(&mut self) {
        let on = self.sharing_on();
        if let Some(main) = self.main_mut() {
            main.sharing.on = on;
        }
        for (_, main) in self.machines.parked_mut() {
            main.sharing.on = on;
        }
    }

    fn look_at_machines(&self) {
        let seen: Vec<Seen> = self
            .machines
            .known
            .iter()
            .map(|one| {
                let screen = self.screen_of(&one.environment_id);
                let connected = screen.is_some_and(is_connected);
                let checks = screen.is_some_and(|main| {
                    main.server_config().value()["environment"]["capabilities"]["pullRequestChecks"]
                        == true
                });
                Seen {
                    id: one.environment_id.clone(),
                    origin: self.machine_origin(&one.environment_id).unwrap_or_default(),
                    ways: self.machine_ways(&one.environment_id),
                    connected,
                    checks,
                }
            })
            .collect();
        *self.sharing.desk.seen.borrow_mut() = seen;
        self.sharing.desk.clock.set(self.clock);
    }

    /// Looked at in every step, calls or none: a machine that came back while nothing was asked
    /// may know more than before.
    fn note_connections(&mut self) {
        let mut anew = Vec::new();
        let mut note = |id: &str, main: &mut Main| {
            let connected = is_connected(main);
            if connected && !std::mem::replace(&mut main.sharing.connected, connected) {
                anew.push(id.to_owned());
            }
            main.sharing.connected = connected;
        };
        let shown = self.machines.current.clone();
        if let (Some(id), Some(main)) = (shown, self.main_mut()) {
            note(&id, main);
        }
        for (id, main) in self.machines.parked_mut() {
            note(id, main);
        }
        for id in anew {
            self.sharing.memory.borrow_mut().connected(&id);
        }
    }

    fn take_held(&mut self) -> Vec<(String, Weak<()>, u64, Call)> {
        let shown = self.machines.current.clone();
        let mut held = Vec::new();
        if let Some(main) = self.main_mut() {
            match shown {
                Some(id) => held.extend(take(&id, main)),
                // A server that was not saved shares nothing, and is asked as it was.
                None => {
                    for (number, call) in std::mem::take(&mut main.sharing.asked) {
                        main.act(Action::Call { number, call });
                    }
                }
            }
        }
        for (id, main) in self.machines.parked_mut() {
            held.extend(take(id, main));
        }
        held
    }

    /// Takes what the screens hold back to the router, and each of its calls as far as the
    /// answers allow. True when one moved.
    pub(crate) fn step_sharing(&mut self) -> bool {
        self.note_connections();
        let mut held = self.take_held();
        if held.is_empty() && self.sharing.jobs.is_empty() {
            return false;
        }
        self.look_at_machines();
        let mut changed = false;
        loop {
            let mut moved = !held.is_empty();
            for (origin, screen, number, call) in held {
                let desk: Rc<dyn Machines> = self.sharing.desk.clone();
                let memory = Rc::clone(&self.sharing.memory);
                let router = Box::pin(route::send(desk, memory, origin.clone(), call));
                self.sharing.jobs.push(Job {
                    origin,
                    screen,
                    number,
                    router,
                });
            }
            for mut job in std::mem::take(&mut self.sharing.jobs) {
                // The screen that asked is gone: nothing more is sent for it.
                if !self.asked_by(&job) {
                    moved = true;
                    continue;
                }
                let mut context = Context::from_waker(Waker::noop());
                match job.router.as_mut().poll(&mut context) {
                    Poll::Pending => self.sharing.jobs.push(job),
                    Poll::Ready(said) => {
                        moved = true;
                        self.answer_job(&job, said);
                    }
                }
            }
            let out = std::mem::take(&mut *self.sharing.desk.out.borrow_mut());
            moved |= !out.is_empty();
            for (machine, call, say) in out {
                match self.screen_of_mut(&machine) {
                    Some(main) => main.call_straight(call, move |_, answer| say.answer(answer)),
                    None => say.answer(Err(route::not_sent())),
                }
            }
            if !moved {
                return changed;
            }
            changed = true;
            // What an answer led a screen to ask is taken at once: nothing may wake us again.
            held = self.take_held();
        }
    }

    fn answer_job(&mut self, job: &Job, said: Said) {
        let label = said.from.as_ref().map(|from| {
            let mut known = self.machines.known.iter();
            let found = known.find(|one| one.environment_id == *from);
            found.map_or_else(|| from.clone(), |one| one.label.clone())
        });
        let answer = match label {
            Some(label) => said.answer.map_err(|refusal| of(&label, refusal)),
            None => said.answer,
        };
        if !self.asked_by(job) {
            return;
        }
        if let Some(main) = self.screen_of_mut(&job.origin) {
            main.answered(job.number, answer);
        }
    }

    /// Whether the screen that asked is still the one of its server: one that was paired again has
    /// a new screen, which did not ask.
    fn asked_by(&self, job: &Job) -> bool {
        let screen = job.screen.upgrade();
        screen.is_some_and(|screen| {
            self.screen_of(&job.origin)
                .is_some_and(|main| Rc::ptr_eq(&screen, &main.sharing.screen))
        })
    }
}

/// What this screen holds back, with whose screen it is.
fn take(id: &str, main: &mut Main) -> Vec<(String, Weak<()>, u64, Call)> {
    let screen = Rc::downgrade(&main.sharing.screen);
    let asked = std::mem::take(&mut main.sharing.asked);
    asked
        .into_iter()
        .map(|(number, call)| (id.to_owned(), screen.clone(), number, call))
        .collect()
}
