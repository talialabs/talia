//! The switch "Tailscale HTTPS" of Sharing & access, for the server on this computer alone: this
//! app starts that one, or its service does. What there is to know of `tailscale` the server's
//! program says (`first_run::Look`); it is asked on another thread.
//!
//! The server is not asked to do it: whoever is paired with it could then open the computer to
//! others from afar.

use std::sync::mpsc;

use rune::{TextEdit, WakeKey};
use talia_native_client::first_run::{self, Left, Local, Look, Marker, Starts, Status, record};
use talia_native_client::network::{self, EndpointKind};
use talia_native_client::updates::continues;

use super::everything::is_connected;
use super::settings::Page;
use super::{App, Main};
use crate::keys::settled;

/// The port that nobody has to name in the address, as upstream's.
const USUAL_PORT: &str = "443";
/// Between two looks at the server's note of its route, in milliseconds.
const LOOK: i64 = 2_000;
pub(super) const WAKE: WakeKey = WakeKey::new(295);
const WRONG_PORT: &str = "Enter a port from 1 to 65535.";

/// What is known of lines of somebody's own in the service's file, which a change drops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnLines {
    /// It is being looked at.
    Asked,
    Unknown,
    None,
    /// What becomes of them.
    Go(String),
}

/// What is known of the server on this computer while the page is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub starts: Starts,
    /// The https port it is to be published at.
    pub on: Option<u16>,
    /// The administrator does not let it be, with the reason.
    pub managed: Option<String>,
    pub own_lines: OwnLines,
    /// A route from before that is not down yet.
    pub left: Option<Left>,
}

impl Shown {
    /// As a server of `starts` is at first.
    #[must_use]
    pub fn new(starts: Starts, on: Option<u16>) -> Self {
        Self {
            starts,
            on,
            managed: None,
            own_lines: OwnLines::Asked,
            left: None,
        }
    }
}

/// The question before the server restarts.
pub enum Question {
    On {
        port: Box<TextEdit>,
        /// What `tailscale` said of a port.
        checked: Option<(u16, Look)>,
        /// The port that it is being asked about.
        checking: Option<u16>,
    },
    Off,
}

enum Said {
    /// The first look at a server that is started so.
    First(Starts, Result<Look, String>),
    Port(u16, Look),
    /// Why a server that is to be published is not.
    Why(Look),
    Done(Result<(), String>),
}

pub struct State {
    shown: Option<Shown>,
    question: Option<Question>,
    /// The clock when the last answer about its port came.
    answered: Option<f64>,
    /// The server is being changed.
    working: bool,
    /// It is asked why the server is not published.
    asking_why: bool,
    /// Why the last change was not made, or why the server is not published.
    problem: Option<String>,
    /// How the server was when it was last looked at: another one is started with other options.
    seen: Option<(Option<Status>, bool)>,
    /// When to look again whether the route is gone.
    due: Option<i64>,
    tell: mpsc::Sender<Said>,
    heard: mpsc::Receiver<Said>,
}

impl Default for State {
    fn default() -> Self {
        let (tell, heard) = mpsc::channel();
        Self {
            shown: None,
            question: None,
            answered: None,
            working: false,
            asking_why: false,
            problem: None,
            seen: None,
            due: None,
            tell,
            heard,
        }
    }
}

impl State {
    #[must_use]
    pub fn working(&self) -> bool {
        self.working
    }

    #[must_use]
    pub fn asking_why(&self) -> bool {
        self.asking_why
    }

    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    #[must_use]
    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }
}

/// What a port field says, or what is wrong with it.
fn port_of(field: &TextEdit) -> Result<u16, &'static str> {
    let port = field.text.trim().parse().ok();
    port.filter(|port| *port > 0).ok_or(WRONG_PORT)
}

impl Question {
    /// What stands in the way of the port in the field, once that is known.
    #[must_use]
    pub fn refused(&self) -> Option<&str> {
        let Self::On { port, .. } = self else {
            return None;
        };
        if let Err(wrong) = port_of(port) {
            return Some(wrong);
        }
        let look = self.look()?;
        look.managed.as_deref().or(look.refused.as_deref())
    }

    /// What was said of the port in the field.
    #[must_use]
    pub fn look(&self) -> Option<&Look> {
        let Self::On { port, checked, .. } = self else {
            return None;
        };
        let (of, look) = checked.as_ref()?;
        (port_of(port) == Ok(*of)).then_some(look)
    }

    /// The port in the field is being asked about.
    #[must_use]
    pub fn checking(&self) -> bool {
        matches!(self, Self::On { port, checking: Some(of), .. } if port_of(port) == Ok(*of))
    }

    /// Nothing was typed into it.
    #[must_use]
    pub fn is_as_offered(&self) -> bool {
        !matches!(self, Self::On { port, .. } if port.text != USUAL_PORT)
    }

    /// Whether "yes" does it, and does not first look at the port.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Off)
            || self.look().is_some_and(|look| look.address.is_some()) && self.refused().is_none()
    }
}

impl App {
    /// The server on this computer, if it is `server` and there is a switch to show for it.
    #[must_use]
    pub fn tailnet_of(&self, server: &str) -> Option<&Shown> {
        self.tailnet
            .shown
            .as_ref()
            .filter(|_| self.is_this_computer(server))
    }

    /// Reads how the server is published when the page comes up and whenever the server is another,
    /// and forgets it with the page. True when there is something new to draw.
    pub(super) fn tailnet_tick(&mut self, now: i64, clock: f64) -> bool {
        let mut changed = self.hear_tailnet(clock);
        let open = self
            .main()
            .is_some_and(|main| main.settings_page() == Some(Page::Access));
        if !open {
            let state = &mut self.tailnet;
            changed |= state.question.take().is_some() || state.shown.take().is_some();
            state.problem = None;
            state.seen = None;
            state.due = None;
            return changed;
        }
        let Some(local) = self.here.config.clone() else {
            return changed;
        };
        let id = self.here.environment_id().map(str::to_owned);
        let Some(id) = id.filter(|id| self.is_this_computer(id)) else {
            return changed | self.tailnet.shown.take().is_some();
        };
        let connected = self.screen_here(&id).is_some_and(is_connected);
        let seen = Some((self.here.status.clone(), connected));
        let is_due = self.tailnet.due.is_some_and(|due| due <= now);
        if self.tailnet.seen == seen && !is_due {
            return changed;
        }
        self.tailnet.seen = seen;
        let starts = if first_run::service_installed(
            &local.home,
            local.config_home.as_deref(),
            &local.base_dir,
        ) {
            Starts::Service
        } else if self.here.ends_with_the_app(&id) {
            Starts::App
        } else {
            Starts::ByHand
        };
        let record = record(&local.base_dir);
        let local_port = record.as_ref().map(|record| record.port);
        let runs_with = record.and_then(|record| record.tailscale_serve_port);
        let on = match starts {
            // Also where the administrator has the server leave it off.
            Starts::App => Marker::read(&self.store).serve_port,
            Starts::Service | Starts::ByHand => runs_with,
        };
        let left = local.left_on_tailnet().filter(|left| {
            on != Some(left.serve_port)
                || left.stands.is_some()
                || local_port.is_some_and(|port| port != left.local_port)
        });
        self.tailnet.due = (on.is_some() || left.is_some()).then(|| now + LOOK);
        let before = self.tailnet.shown.take();
        let known = before.clone().filter(|before| before.starts == starts);
        let is_first = known.is_none();
        self.tailnet.shown = local.program.is_some().then(|| Shown {
            on,
            left,
            ..known.unwrap_or_else(|| Shown::new(starts, on))
        });
        if is_first && self.tailnet.shown.is_some() {
            // Without an answer the question before the switch asks again.
            self.ask_tailnet(move |local| Said::First(starts, local.look_at_tailnet(None)));
        }
        changed || before != self.tailnet.shown
    }

    /// When [`Self::tailnet_tick`] looks again by itself.
    pub(super) fn tailnet_due(&self) -> Option<i64> {
        self.tailnet.due
    }

    fn hear_tailnet(&mut self, clock: f64) -> bool {
        let said: Vec<Said> = self.tailnet.heard.try_iter().collect();
        let changed = !said.is_empty();
        let state = &mut self.tailnet;
        for said in said {
            match said {
                Said::First(of, look) => {
                    if let Some(shown) = state.shown.as_mut().filter(|shown| shown.starts == of) {
                        shown.own_lines = match &look {
                            Err(_) => OwnLines::Unknown,
                            Ok(look) => {
                                let said = look.rewrites.clone();
                                said.map_or(OwnLines::None, OwnLines::Go)
                            }
                        };
                        shown.managed = look.unwrap_or_default().managed;
                    }
                }
                Said::Port(of, look) => {
                    if let Some(Question::On {
                        checked, checking, ..
                    }) = &mut state.question
                        && *checking == Some(of)
                    {
                        *checking = None;
                        *checked = Some((of, look));
                        state.answered = Some(clock);
                    }
                }
                Said::Why(look) => {
                    state.asking_why = false;
                    // Nothing stands in its way: it takes a moment after a start.
                    let why = look.managed.or(look.refused);
                    let left = state.shown.as_ref().and_then(|shown| shown.left);
                    let nothing = match left {
                        Some(_) => "It waits until the route from before is down.",
                        None => "Nothing stands in its way. It is tried again every half minute.",
                    };
                    state.problem = Some(why.unwrap_or_else(|| nothing.to_owned()));
                }
                Said::Done(done) => {
                    state.working = false;
                    state.seen = None;
                    // The file is written anew now.
                    if let Some(shown) = state.shown.as_mut().filter(|_| done.is_ok()) {
                        shown.own_lines = OwnLines::None;
                    }
                    state.problem = done.err();
                }
            }
        }
        changed
    }

    /// Works on another thread, which `Local` is given to.
    fn ask_tailnet(&mut self, work: impl FnOnce(&Local) -> Said + Send + 'static) {
        let Some(local) = self.here.config.clone() else {
            return;
        };
        self.tailnet_job(move || work(&local));
    }

    fn tailnet_job(&mut self, work: impl FnOnce() -> Said + Send + 'static) {
        let (tell, waker) = (self.tailnet.tell.clone(), self.waker.clone());
        let started = std::thread::Builder::new()
            .name("tailnet".to_owned())
            .spawn(move || {
                if tell.send(work()).is_ok()
                    && let Some(waker) = &waker
                {
                    waker();
                }
            });
        if let Err(error) = started {
            let state = &mut self.tailnet;
            (state.question, state.working, state.asking_why) = (None, false, false);
            state.problem = Some(error.to_string());
            if let Some(shown) = &mut state.shown {
                shown.own_lines = OwnLines::Unknown;
            }
        }
    }

    /// Whether the question before "off" waits for what is in the service's file.
    #[must_use]
    pub fn tailnet_reads_the_file(&self) -> bool {
        matches!(self.tailnet.question, Some(Question::Off)) && { self.tailnet.shown.as_ref() }
            .is_some_and(|shown| {
                shown.starts == Starts::Service && shown.own_lines == OwnLines::Asked
            })
    }

    /// The screen of this computer's server, shown or not.
    fn screen_here(&self, id: &str) -> Option<&Main> {
        // One that a scene shows is not among the paired ones.
        let front = self.main().filter(|_| self.is_front_machine(id));
        front.or_else(|| self.screen_of(id))
    }

    /// Whether the switch can be pressed now: on this computer, by a session with the right that
    /// upstream asks for, for a server that something of talia starts.
    #[must_use]
    pub fn may_publish(&self) -> bool {
        let id = self.here.environment_id().unwrap_or_default();
        let screen = self.screen_here(id).filter(|main| is_connected(main));
        let shown = self.tailnet_of(id);
        !self.tailnet.working
            && screen.is_some_and(|main| main.may(network::MAINTAIN) == Some(true))
            && shown.is_some_and(|shown| {
                shown.starts != Starts::ByHand && (shown.on.is_some() || shown.managed.is_none())
            })
    }

    /// The switch: nothing changes before the question.
    pub fn press_tailnet(&mut self) {
        if !self.may_publish() {
            return;
        }
        let on = { self.tailnet.shown.as_ref() }.is_some_and(|shown| shown.on.is_some());
        self.tailnet.problem = None;
        if on {
            self.tailnet.question = Some(Question::Off);
            return;
        }
        self.tailnet.answered = None;
        self.tailnet.question = Some(Question::On {
            port: Box::new(TextEdit::new(USUAL_PORT)),
            checked: None,
            checking: None,
        });
        self.check_tailnet_port();
    }

    pub fn close_tailnet_question(&mut self) {
        self.tailnet.question = None;
    }

    /// A question that was not answered on its page is not there to be answered later: not after
    /// another page, and not after the page of another machine. True when one was taken away.
    pub(super) fn drop_unseen_tailnet(&mut self) -> bool {
        let seen = self.main().is_some_and(|main| {
            // Not the shown server: a page can be about one that is not on the window.
            let about = main.settings_about().unwrap_or(self.fronted());
            main.settings_page() == Some(Page::Access) && self.tailnet_of(about).is_some()
        });
        !seen && self.tailnet.question.take().is_some()
    }

    /// The field of the https port.
    pub fn tailnet_port(&mut self) -> &mut TextEdit {
        // The app's own, whichever machine the page is about.
        crate::pane_view::routed();
        match &mut self.tailnet.question {
            Some(Question::On { port, .. }) => port,
            _ => &mut self.nowhere,
        }
    }

    /// Asks whether the server can be published at the port in the field. Changes nothing.
    pub(crate) fn check_tailnet_port(&mut self) {
        let Some(Question::On { port, checking, .. }) = &mut self.tailnet.question else {
            return;
        };
        let Ok(port) = port_of(port) else { return };
        if checking.replace(port) == Some(port) {
            return;
        }
        self.ask_tailnet(move |local| {
            let look = local.look_at_tailnet(Some(port));
            Said::Port(port, look.unwrap_or_else(refused))
        });
    }

    /// Whether the button hears a key. Not where it has said "Restart and enable" for less than a double
    /// click takes: the key was meant for "Check". That one only looks, and hears each.
    #[must_use]
    pub(crate) fn is_tailnet_answer_read(&self, clock: f64, double_click: f64) -> bool {
        let looks = self.tailnet.question().is_some_and(|one| !one.is_ready());
        let answered = self.tailnet.answered;
        looks || answered.is_none_or(|since| settled(since, clock, double_click))
    }

    /// Yes. A port that was not looked at yet is looked at first, and the question stays.
    pub fn answer_tailnet_question(&mut self) {
        let Some(question) = &self.tailnet.question else {
            return;
        };
        if !question.is_ready() {
            self.check_tailnet_port();
            return;
        }
        if self.tailnet_reads_the_file() {
            return;
        }
        let port = match question {
            Question::On { port, .. } => port_of(port).ok(),
            Question::Off => None,
        };
        self.tailnet.question = None;
        // The server may have gone, or its session may do less, since the question was asked.
        if !self.may_publish() {
            self.tailnet.problem = Some("Nothing was changed: the server is not there.".to_owned());
            return;
        }
        let starts = self.tailnet.shown.as_ref().map(|shown| shown.starts);
        self.tailnet.working = true;
        if starts == Some(Starts::Service) {
            self.ask_tailnet(move |local| Said::Done(local.publish_service(port)));
            return;
        }
        let Some(told) = self.here.publish(port) else {
            self.tailnet.working = false;
            return;
        };
        self.tailnet_job(move || {
            let done = told.recv();
            Said::Done(match done {
                Ok(kept) => kept.map_err(|error| format!("Nothing was changed: {error}")),
                Err(_) => Err("Nothing was changed: the server is not there.".to_owned()),
            })
        });
    }

    /// Asks why a server that is to be published is not.
    pub fn ask_why_not_on_tailnet(&mut self) {
        let on = self.tailnet.shown.as_ref().and_then(|shown| shown.on);
        let Some(port) = on.filter(|_| !self.tailnet.asking_why) else {
            return;
        };
        self.tailnet.asking_why = true;
        self.tailnet.problem = None;
        self.ask_tailnet(move |local| {
            let look = local.look_at_tailnet(Some(port));
            Said::Why(look.unwrap_or_else(refused))
        });
    }

    /// The threads that the restart interrupts, and whether they go on by themselves.
    #[must_use]
    pub fn interrupted_here(&self) -> (usize, bool) {
        let id = self.here.environment_id().unwrap_or_default();
        self.screen_here(id).map_or((0, false), |main| {
            let config = main.server_config().value();
            (main.running_threads(), continues(config))
        })
    }

    /// For scenes and tests, which have no program to ask.
    pub fn show_tailnet(&mut self, shown: Shown, question: Option<Question>) {
        self.tailnet.shown = Some(shown);
        self.tailnet.question = question;
    }

    /// For tests: the program says this of `port`, as soon as the app listens again.
    #[doc(hidden)]
    pub fn tailscale_says(&mut self, port: u16, look: Look) {
        self.tailnet.tell.send(Said::Port(port, look)).ok();
    }

    /// Whether the server says that it is there.
    #[must_use]
    pub fn is_on_tailnet(&self) -> bool {
        let id = self.here.environment_id().unwrap_or_default();
        self.screen_here(id).is_some_and(|main| {
            let mut all = main.server_endpoints().into_iter();
            all.any(|one| one.kind == EndpointKind::TailscaleHttps)
        })
    }
}

fn refused(why: String) -> Look {
    Look {
        refused: Some(why),
        ..Look::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(port: &str, checked: Option<(u16, Look)>) -> Question {
        Question::On {
            port: Box::new(TextEdit::new(port)),
            checked,
            checking: None,
        }
    }

    #[test]
    fn yes_does_it_only_for_the_port_that_was_looked_at() {
        let there = Look {
            address: Some("https://box.example.ts.net".into()),
            ..Look::default()
        };
        assert!(Question::Off.is_ready());
        assert!(!on("443", None).is_ready());
        assert!(on("443", Some((443, there.clone()))).is_ready());
        assert!(!on("8443", Some((443, there.clone()))).is_ready());
        for wrong in ["", "0", "65536", "https"] {
            let question = on(wrong, Some((443, there.clone())));
            assert!(!question.is_ready(), "{wrong}");
            assert_eq!(question.refused(), Some(WRONG_PORT), "{wrong}");
        }
        let managed = Look {
            managed: Some("Not allowed.".into()),
            ..there
        };
        let question = on("443", Some((443, managed)));
        assert_eq!(question.refused(), Some("Not allowed."));
        assert!(!question.is_ready());
        let question = on("443", Some((443, refused("Funnel is on.".into()))));
        assert_eq!(question.refused(), Some("Funnel is on."));
        assert!(!question.is_ready());
    }
}
