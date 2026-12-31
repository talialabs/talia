//! "Forwarded ports" in the command palette (`CommandPalettePortForwardItems.tsx`): every forward
//! of every server, with what can be done with it, and ports to forward from the server that is
//! shown. It does not depend on a thread or on the details card: a port that is forwarded can
//! always be found and stopped here.

use rune::Tx;

use super::notices::Notice;
use super::palette::Page;
use super::{App, Main};
use crate::composer;

/// The forwards of a server that is not shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Elsewhere {
    environment: String,
    /// Each port that is listened on: the server's, and this machine's.
    forwards: Vec<(u16, u16)>,
}

/// What a row of the list does. A forward is named by its port of this machine, which no two
/// share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortAct {
    List,
    Show(u16),
    Open(u16),
    Copy(u16),
    Stop(u16),
    /// Stops the one of this port of the server that is shown, before it is listened on.
    GiveUp(u16),
    /// Forwards this port of the server that is shown.
    Start(u16),
    /// Puts the keyboard in the field, for a port's number.
    Type,
}

/// A row, for the palette to draw.
pub(super) struct PortRow {
    pub act: PortAct,
    pub title: String,
    pub under: String,
    pub terms: Vec<String>,
    /// It opens a list of its own.
    pub more: bool,
}

fn row(act: PortAct, title: impl Into<String>, under: impl Into<String>) -> PortRow {
    PortRow {
        act,
        title: title.into(),
        under: under.into(),
        terms: Vec::new(),
        more: false,
    }
}

fn address(local: u16) -> String {
    format!("http://localhost:{local}/")
}

impl Main {
    /// Every forward there is: the port there, the port here, and whose server.
    fn every_forward(&self) -> Vec<(u16, u16, &str)> {
        let here = self.forwards_listed().into_iter();
        let here = here.map(|(port, local)| (port, local, self.environment.as_str()));
        let elsewhere = self.details_card.elsewhere.iter().flat_map(|other| {
            let forwards = other.forwards.iter();
            forwards.map(|(port, local)| (*port, *local, other.environment.as_str()))
        });
        here.chain(elsewhere).collect()
    }

    /// There is something to list: a forward, also one that is being made, or a server whose ports
    /// can be forwarded.
    pub(super) fn has_port_list(&self) -> bool {
        !self.every_forward().is_empty() || !self.forwards_begun().is_empty() || self.can_forward()
    }

    /// The rows of the list, or of the forward listened on at `of`. `typed` may name a port.
    pub(super) fn port_rows(&self, of: Option<u16>, typed: &str) -> Vec<PortRow> {
        let forwards = self.every_forward();
        if let Some(of) = of {
            if !forwards.iter().any(|(_, local, _)| *local == of) {
                return Vec::new();
            }
            let at = format!("localhost:{of}");
            return vec![
                row(PortAct::Open(of), "Open in browser", at.clone()),
                row(PortAct::Copy(of), "Copy address", at.clone()),
                row(PortAct::Stop(of), "Stop forwarding", at),
            ];
        }
        let mut rows: Vec<PortRow> = forwards
            .into_iter()
            .map(|(port, local, environment)| {
                let under = format!("Port {port} on {environment}");
                let title = format!("localhost:{local}");
                let terms = vec![
                    title.clone(),
                    port.to_string(),
                    environment.to_owned(),
                    "forwarded port".to_owned(),
                ];
                PortRow {
                    terms,
                    more: true,
                    ..row(PortAct::Show(local), title, under)
                }
            })
            .collect();
        // Those of another server are here once they are listened on.
        let begun = self.forwards_begun();
        for port in &begun {
            let title = format!("Stop forwarding localhost:{port}");
            let under = format!("Not ready yet, from {}", self.environment);
            let mut stop = row(PortAct::GiveUp(*port), title, under);
            stop.terms = vec![port.to_string(), "forwarded port".to_owned()];
            rows.push(stop);
        }
        if !self.can_forward() {
            return rows;
        }
        let listed: Vec<u16> = (self.forwards_listed().into_iter())
            .map(|(port, _)| port)
            .chain(begun)
            .collect();
        let mut starts: Vec<u16> = (self.thread_servers().into_iter())
            .map(|server| server.port)
            .filter(|port| !listed.contains(port))
            .collect();
        starts.dedup();
        for port in &starts {
            let title = format!("Forward localhost:{port}");
            let mut start = row(PortAct::Start(*port), title, self.environment.clone());
            start.terms = vec![port.to_string(), "forward".to_owned()];
            rows.push(start);
        }
        let typed = typed.trim();
        let digits = !typed.is_empty() && typed.bytes().all(|byte| byte.is_ascii_digit());
        let typed_port = digits.then(|| typed.parse::<u16>().ok()).flatten();
        if let Some(port) = typed_port.filter(|port| *port > 0)
            && !listed.contains(&port)
            && !starts.contains(&port)
        {
            let title = format!("Forward port {port} from {}", self.environment);
            let mut start = row(PortAct::Start(port), title, "");
            start.terms = vec![port.to_string(), "forward".to_owned()];
            rows.push(start);
        } else if starts.is_empty() {
            rows.push(row(PortAct::Type, "Type a port number to forward it", ""));
        }
        rows
    }

    /// Stops the forward of this server that is listened on at `local`; false when none is.
    fn stop_listening_at(&mut self, local: u16) -> bool {
        let mut forwards = self.forwards_listed().into_iter();
        let Some((port, _)) = forwards.find(|(_, at)| *at == local) else {
            return false;
        };
        self.stop_forwarding(port);
        true
    }
}

impl App {
    /// Tells the shown screen what the servers put aside have forwarded.
    pub(super) fn sync_forwards(&mut self) {
        let elsewhere: Vec<Elsewhere> = (self.machines.parked_screens())
            .map(|main| Elsewhere {
                environment: main.environment.clone(),
                forwards: main.forwards_listed(),
            })
            .filter(|one| !one.forwards.is_empty())
            .collect();
        if let Some(main) = self.main_mut() {
            main.details_card.elsewhere = elsewhere;
        }
    }

    fn stop_forward_at(&mut self, local: u16) {
        let here = (self.main_mut()).is_some_and(|main| main.stop_listening_at(local));
        if !here {
            for main in self.machines.every_parked() {
                if main.stop_listening_at(local) {
                    break;
                }
            }
        }
        self.sync_forwards();
    }
}

fn close(main: &mut Main, tx: &mut Tx) {
    main.close_palette();
    composer::focus(main, tx);
}

/// Does what a row says.
pub fn run(app: &mut App, tx: &mut Tx, act: PortAct) {
    if let PortAct::Stop(local) = act {
        if let Some(main) = app.main_mut() {
            close(main, tx);
        }
        app.stop_forward_at(local);
        return;
    }
    let Some(main) = app.main_mut() else { return };
    match act {
        PortAct::Type => {
            let field = crate::palette_view::FIELD.to_owned();
            tx.focus_when_shown_in(main.keyboard_key(), field, false);
        }
        PortAct::List => main.palette_enter(Page::Forwards),
        PortAct::Show(local) => main.palette_enter(Page::Forwarded(local)),
        PortAct::Open(local) => {
            close(main, tx);
            let url = address(local);
            if tx.open_url(&url).is_err() {
                main.notify(Notice::error("Unable to open in browser").text(url));
            }
        }
        PortAct::Copy(local) => {
            close(main, tx);
            let url = address(local);
            tx.copy(url.clone());
            main.copied_reference("Address copied", &url);
        }
        PortAct::Start(port) => {
            close(main, tx);
            main.forward_and_tell(port);
        }
        PortAct::GiveUp(port) => {
            close(main, tx);
            main.stop_forwarding(port);
        }
        PortAct::Stop(_) => {}
    }
}
