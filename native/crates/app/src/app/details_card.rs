//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: the state, and what changes it.

use std::collections::BTreeMap;

use serde_json::Value;
use talia_native_client::attached::Source;
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser::{self, LocalServer};
use talia_native_client::connection::State as Connection;
use talia_native_client::details_card::forward::{self, Forward, Told};
use talia_native_client::details_card::{self, PREVIEW, TERMINAL, forwarded_url};
use talia_native_client::places::actions::address;
use talia_native_client::{Action, Refusal, usage};

use super::Main;
use super::notices::Notice;

/// The numbers of the forwards, apart from the browser's and the devices'.
pub const WATCHES: u64 = 1 << 33;
/// How many servers the card lists before it is asked for more.
pub const PAGE: usize = 4;
/// The title of the section, and how it is remembered closed.
pub const SERVERS: &str = "Servers";
/// Whether the context's parts are listed. The web app's key, kept as it keeps it: absent is closed.
const BREAKDOWN: &str = "thread-details:collapsed:Context breakdown";

/// A port that is forwarded, or about to be.
#[derive(Debug)]
struct Forwarding {
    number: u64,
    /// The port of this machine, once it is listened on.
    local: Option<u16>,
    /// The address to open in the system's browser once it is.
    then_open: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// What `/api/auth/session` answered.
    session: Option<Value>,
    session_asked: bool,
    watches: u64,
    /// The watch that asks whose machine the server is.
    probe: Option<u64>,
    /// Whether the server's loopback is this machine's.
    shares: Option<bool>,
    /// By the port of the server's machine.
    forwards: BTreeMap<u16, Forwarding>,
    /// The server that is being stopped: its process and port.
    stopping: Option<(u32, u16)>,
    /// How many servers are listed, of which thread.
    shown: Option<(String, usize)>,
    /// An address for the system's browser, taken by whoever has the window at hand.
    to_open: Option<String>,
}

impl Main {
    /// The card lists this thread's servers, so their list is followed.
    #[must_use]
    pub(super) fn wants_servers(&self) -> bool {
        !self.details_hidden && self.thread_row().is_some()
    }

    /// The servers that a terminal or the agent of the open thread started.
    #[must_use]
    pub fn thread_servers(&self) -> Vec<&LocalServer> {
        let Some(thread) = self.thread_id() else {
            return Vec::new();
        };
        let servers = self.local_servers().iter();
        servers.filter(|server| server.of(thread)).collect()
    }

    /// Asks what the servers' buttons take, once there are servers to show them for.
    pub(super) fn sync_details_card(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            // Another connection answers these again.
            self.details_card.session_asked = false;
            self.details_card.shares = None;
            if let Some(number) = self.details_card.probe.take() {
                self.act(Action::Unwatch { number });
            }
            return;
        }
        if self.thread_servers().is_empty() {
            return;
        }
        if !self.details_card.session_asked {
            self.details_card.session_asked = true;
            self.get_file(
                Source::Own(usage::SESSION.to_owned()),
                |_| None,
                |main, file| {
                    // A check that failed grants nothing until the next connection.
                    main.details_card.session = file
                        .ok()
                        .and_then(|file| serde_json::from_slice(&file.bytes).ok());
                    main.sync_details_card();
                },
            );
        }
        if self.may_forward_ports() && self.details_card.probe.is_none() {
            let number = self.next_watch();
            self.details_card.probe = Some(number);
            self.act(Action::Forward {
                number,
                forward: Forward::Probe,
            });
        }
    }

    fn next_watch(&mut self) -> u64 {
        self.details_card.watches += 1;
        WATCHES + self.details_card.watches
    }

    fn may(&self, scope: &str) -> bool {
        let session = self.details_card.session.as_ref();
        session.is_some_and(|session| details_card::may(session, scope))
    }

    /// The session may open pages in the server's browser.
    #[must_use]
    pub fn may_open_servers(&self) -> bool {
        self.may(PREVIEW)
    }

    /// The server can end this one, and the session may ask it to.
    #[must_use]
    pub fn may_stop_server(&self, server: &LocalServer) -> bool {
        server.pid.is_some()
            && self.may(TERMINAL)
            && details_card::can_stop(self.server_config().value())
    }

    /// The server lets this session reach its ports.
    fn may_forward_ports(&self) -> bool {
        self.may(TERMINAL) && details_card::may_forward(self.server_config().value())
    }

    /// A port can be forwarded: the server lets, and it runs on another machine.
    #[must_use]
    pub fn can_forward(&self) -> bool {
        self.may_forward_ports() && self.details_card.shares == Some(false)
    }

    /// The port of this machine that `port` of the server's is forwarded to.
    #[must_use]
    pub fn forwarded_to(&self, port: u16) -> Option<u16> {
        self.details_card.forwards.get(&port)?.local
    }

    /// The port whose forward is being made; one at a time.
    #[must_use]
    pub fn forwarding(&self) -> Option<u16> {
        let mut forwards = self.details_card.forwards.iter();
        forwards.find_map(|(port, one)| one.local.is_none().then_some(*port))
    }

    #[must_use]
    pub fn stopping_server(&self) -> Option<(u32, u16)> {
        self.details_card.stopping
    }

    /// How many of the thread's servers are listed.
    #[must_use]
    pub fn servers_shown(&self) -> usize {
        let thread = self.thread_id();
        let shown = self.details_card.shown.as_ref();
        shown
            .filter(|(of, _)| thread == Some(of.as_str()))
            .map_or(PAGE, |(_, count)| *count)
    }

    /// "Show more", or back to the first ones when all are shown.
    pub fn more_servers(&mut self) {
        let all = self.thread_servers().len();
        let shown = self.servers_shown();
        let next = if shown < all { shown + PAGE } else { PAGE };
        if let Some(thread) = self.thread_id() {
            self.details_card.shown = Some((thread.to_owned(), next));
        }
    }

    /// The section of this title is closed, as it was left.
    #[must_use]
    pub fn section_closed(&self, title: &str) -> bool {
        self.device().on(&collapsed(title))
    }

    pub fn toggle_section(&mut self, title: &str) {
        let closed = self.section_closed(title);
        self.keep_preference(&collapsed(title), Value::Bool(!closed));
    }

    #[must_use]
    pub fn breakdown_shown(&self) -> bool {
        self.device().value(BREAKDOWN) == Value::Bool(false)
    }

    pub fn toggle_breakdown(&mut self) {
        let kept = if self.breakdown_shown() {
            Value::Null
        } else {
            Value::Bool(false)
        };
        self.keep_preference(BREAKDOWN, kept);
    }

    /// Opens a server in the browser tab, or `outside` in the system's browser. What is returned is
    /// an address to open there at once.
    pub fn open_server(&mut self, port: u16, url: &str, outside: bool) -> Option<String> {
        if !self.may_open_servers() {
            return None;
        }
        if !outside && self.browser_supported() {
            if let Some(thread) = self.thread_id().map(str::to_owned) {
                let failed = |refusal: &Refusal| {
                    Notice::error("Unable to open preview").text(refusal.text.clone())
                };
                self.new_browser_tab_in(thread, Some(url.to_owned()), failed);
            }
            return None;
        }
        // Another machine's loopback is reached through a forward. Making one asks first whose
        // machine it is.
        if self.may_forward_ports() && self.details_card.shares != Some(true) {
            self.forward_port(port, Some(url.to_owned()));
            return self.details_card.to_open.take();
        }
        if let Some(address) = address::outside(url, &self.origin) {
            return Some(address);
        }
        let why = format!(
            "localhost:{port} runs on another machine, and port forwarding isn't available for it \
             right now."
        );
        self.notify(Notice::error("Unable to open in browser").text(why));
        None
    }

    /// Forwards `port` of the server's machine, and then opens `then_open` through it.
    pub fn forward_port(&mut self, port: u16, then_open: Option<String>) {
        if let Some(one) = self.details_card.forwards.get_mut(&port) {
            match one.local {
                Some(local) => {
                    let url = then_open.and_then(|url| forwarded_url(local, &url));
                    self.details_card.to_open = url;
                }
                None => one.then_open = then_open.or_else(|| one.then_open.take()),
            }
            return;
        }
        let number = self.next_watch();
        let one = Forwarding {
            number,
            local: None,
            then_open,
        };
        self.details_card.forwards.insert(port, one);
        self.act(Action::Forward {
            number,
            forward: Forward::Port(port),
        });
    }

    pub fn stop_forwarding(&mut self, port: u16) {
        if let Some(one) = self.details_card.forwards.remove(&port) {
            self.act(Action::Unwatch { number: one.number });
        }
    }

    pub(super) fn forward_seen(&mut self, number: u64, seen: &Seen) {
        let Seen::Said(value) = seen else { return };
        let Some(told) = Told::read(value) else {
            return;
        };
        if self.details_card.probe == Some(number) {
            if let Told::Shares(shares) = told {
                self.details_card.shares = Some(shares);
            }
            return;
        }
        let mut forwards = self.details_card.forwards.iter_mut();
        let Some((port, one)) = forwards.find(|(_, one)| one.number == number) else {
            return;
        };
        let port = *port;
        match told {
            Told::Listening(local) => {
                one.local = Some(local);
                let url = one.then_open.take();
                let url = url.and_then(|url| forwarded_url(local, &url));
                self.details_card.to_open = url;
            }
            Told::Failed(why) => {
                self.stop_forwarding(port);
                let words = forward::why(&why, port);
                let title = format!("Could not forward port {port}");
                self.notify(Notice::error(title).text(words));
            }
            Told::Shares(_) => {}
        }
    }

    /// What is to be opened in the system's browser now.
    pub(super) fn take_forwarded_url(&mut self) -> Option<String> {
        self.details_card.to_open.take()
    }

    /// Stops the server that the process `pid` runs on `port`. It is the server's to check that
    /// this is still so.
    pub fn stop_server(&mut self, pid: u32, port: u16) {
        if self.details_card.stopping.is_some() {
            return;
        }
        self.details_card.stopping = Some((pid, port));
        self.call(browser::stop_local_server(pid, port), |main, answer| {
            main.details_card.stopping = None;
            if let Err(refusal) = answer {
                let why = crate::actions::not_stopped(&refusal);
                main.notify(Notice::error("Could not stop server").text(why));
            }
        });
    }
}

fn collapsed(title: &str) -> String {
    format!("thread-details:collapsed:{title}")
}
