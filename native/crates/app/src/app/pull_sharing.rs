//! "Pull request sharing" in the running app: the calls a screen holds back for the router
//! (`talia_native_client::pull_sharing::route`), sent on the connections of the screens of the
//! machines it chooses, and answered on the screen that asked.
//!
//! While no machine is trusted a screen holds nothing back, and every call goes as before.

use std::cell::RefCell;
use std::collections::BTreeSet;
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
use talia_native_client::{Action, Refusal, Store};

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
    /// Tells this screen from a later one of the same server.
    screen: Rc<()>,
}

/// The machines as they were at the last step, for the router to look at while it runs.
struct Seen {
    id: String,
    /// Its saved address.
    origin: String,
    connected: bool,
    checks: bool,
}

struct Desk {
    store: Store,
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
        self.seen(machine, |one| permission_of(&trusted, machine, &one.origin))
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
    /// The machines that were connected at the last step.
    connected: BTreeSet<String>,
}

impl State {
    pub(super) fn new(store: Store) -> Self {
        Self {
            desk: Rc::new(Desk {
                store,
                seen: RefCell::default(),
                out: RefCell::default(),
            }),
            memory: Rc::default(),
            jobs: Vec::new(),
            connected: BTreeSet::new(),
        }
    }
}

/// An error of another machine says whose it is.
fn of(label: &str, refusal: Refusal) -> Refusal {
    if refusal.never_sent() {
        return refusal;
    }
    let text = match serde_json::from_str::<Value>(&refusal.text) {
        Ok(mut error @ Value::Object(_)) => {
            let detail = error["detail"].as_str().map_or_else(
                || format!("{label} could not do it."),
                |detail| format!("{label}: {detail}"),
            );
            error["detail"] = json!(detail);
            error.to_string()
        }
        _ => format!("{label}: {}", refusal.text),
    };
    Refusal { text, ..refusal }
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

    /// The saved address of a machine.
    pub(crate) fn machine_origin(&self, environment_id: &str) -> Option<String> {
        let mut known = self.machines.known.iter();
        let found = known.find(|one| one.environment_id == environment_id);
        found.map(|one| one.origin.clone())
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
        let origin = self.machine_origin(environment_id).unwrap_or_default();
        self.store
            .keep_pull_sharing(environment_id, &origin, permission)?;
        self.tell_sharing();
        Ok(())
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
                let connected = screen.is_some_and(|main| {
                    matches!(main.view.connection, Connection::Connected { .. })
                });
                let checks = screen.is_some_and(|main| {
                    main.server_config().value()["environment"]["capabilities"]["pullRequestChecks"]
                        == true
                });
                Seen {
                    id: one.environment_id.clone(),
                    origin: one.origin.clone(),
                    connected,
                    checks,
                }
            })
            .collect();
        *self.sharing.desk.seen.borrow_mut() = seen;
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
        let mut held = self.take_held();
        if held.is_empty() && self.sharing.jobs.is_empty() {
            return false;
        }
        self.look_at_machines();
        let desk = &self.sharing.desk;
        let connected: BTreeSet<String> = desk
            .known()
            .into_iter()
            .filter(|id| desk.connected(id))
            .collect();
        for anew in connected.difference(&self.sharing.connected) {
            self.sharing.memory.borrow_mut().connected(anew);
        }
        self.sharing.connected = connected;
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
        let Some(main) = self.screen_of_mut(&job.origin) else {
            return;
        };
        // A server that was paired again has a new screen, which did not ask.
        if job
            .screen
            .upgrade()
            .is_some_and(|screen| Rc::ptr_eq(&screen, &main.sharing.screen))
        {
            main.answered(job.number, answer);
        }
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
