//! Links in a terminal, as the web app has them: a web address opens in the browser; a path is one
//! only once the server says that it is there, and opens in the preferred editor at its line.

use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::commits::editors;
use talia_native_client::terminal::{Reading, links};

use super::Id;
use crate::app::Main;

/// What is under the pointer of a terminal, and what the server has said of it.
pub struct Hover {
    id: Id,
    /// The cell the pointer is over.
    cell: (u16, u16),
    /// The longest reading first.
    readings: Vec<Reading>,
    /// Whether each reading's path is there. None while it is asked.
    known: Vec<Option<bool>>,
    /// Where each path points.
    targets: Vec<String>,
    /// It was clicked before the server had answered.
    wanted: bool,
}

impl Hover {
    pub(super) fn is_of(&self, id: &Id) -> bool {
        self.id == *id
    }

    /// The reading that is a link: a shorter one stands in only once every longer one is known to
    /// be no file.
    fn active(&self) -> Option<usize> {
        for (at, reading) in self.readings.iter().enumerate() {
            match self.known[at] {
                _ if reading.url => return Some(at),
                Some(true) => return Some(at),
                Some(false) => {}
                None => return None,
            }
        }
        None
    }

    fn waits(&self) -> bool {
        self.active().is_none() && self.known.contains(&None)
    }
}

impl Main {
    /// The pointer is over a cell of a terminal.
    pub fn terminal_point(&mut self, terminal: &str, col: u16, row: u16) {
        let Some(id) = self.term_id(terminal) else {
            return;
        };
        let Some((term, place)) = self.terminal.terms.get(&id).zip(self.terminal_place()) else {
            return;
        };
        let readings = term.vt.link_at(col, row, Some(&place.cwd));
        if let Some(hover) = &mut self.terminal.hover
            && hover.id == id
            && hover.readings == readings
        {
            hover.cell = (col, row);
            return;
        }
        if readings.is_empty() {
            self.terminal.hover = None;
            return;
        }
        let home = self.server_config().value()["homeDirectory"].clone();
        let host = self.server_config().value()["hostname"].clone();
        let targets: Vec<String> = { readings.iter() }
            .map(|reading| {
                links::resolve_target(&reading.text, &place.cwd, host.as_str(), home.as_str())
            })
            .collect();
        let asked: Vec<Option<String>> = { readings.iter().zip(&targets) }
            .map(|(reading, target)| {
                let path = (!reading.url).then(|| links::metadata_path(target, &place.cwd));
                path.flatten()
            })
            .collect();
        // What is not asked about is no file.
        let known = asked
            .iter()
            .map(|path| path.is_none().then_some(false))
            .collect();
        self.terminal.hover = Some(Hover {
            id: id.clone(),
            cell: (col, row),
            readings: readings.clone(),
            known,
            targets,
            wanted: false,
        });
        let paths: Vec<&String> = asked.iter().flatten().collect();
        if paths.is_empty() {
            return;
        }
        let payload = json!({"paths": paths, "threadId": id.0});
        let call = Call::read("filesystem.getMetadata", payload);
        self.call(call, move |main, answer| {
            let Some(hover) = &mut main.terminal.hover else {
                return;
            };
            if hover.id != id || hover.readings != readings {
                return;
            }
            let entries = answer.ok().map(|answer| answer["entries"].clone());
            let mut entries = { entries.as_ref() }
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter();
            for (known, path) in hover.known.iter_mut().zip(&asked) {
                if path.is_some() {
                    let kind = entries.next().map(|entry| &entry["kind"]);
                    *known = Some(kind.is_some_and(|kind| kind == "file" || kind == "directory"));
                }
            }
            if hover.wanted {
                hover.wanted = false;
                main.open_terminal_path();
            }
        });
    }

    /// The pointer has left a terminal's grid.
    pub fn terminal_unpoint(&mut self, terminal: &str) {
        let id = self.term_id(terminal);
        if self.terminal.hover.as_ref().map(|hover| &hover.id) == id.as_ref() {
            self.terminal.hover = None;
        }
    }

    /// The screen has changed under the pointer.
    pub(super) fn point_again(&mut self, id: &Id) {
        let held = self.terminal.hover.as_ref().filter(|hover| hover.id == *id);
        // In the pane that shows the thread, which need not be the one that heard of it.
        if let Some((col, row)) = held.map(|hover| hover.cell)
            && let Some(pane) = self.pane_of(&id.0)
        {
            self.in_pane(pane, |main| main.terminal_point(&id.1, col, row));
        }
    }

    /// What is underlined: the link under the pointer, by row.
    #[must_use]
    pub fn terminal_link(&self, terminal: &str) -> Option<&[(u16, u16, u16)]> {
        let id = self.term_id(terminal)?;
        let hover = self
            .terminal
            .hover
            .as_ref()
            .filter(|hover| hover.id == id)?;
        Some(&hover.readings[hover.active()?].spans)
    }

    /// Whether anything at this cell is, or may turn out to be, a link: a press there is its.
    pub(super) fn takes_link(&mut self, terminal: &str, col: u16, row: u16) -> bool {
        self.terminal_point(terminal, col, row);
        let id = self.term_id(terminal);
        self.terminal.hover.as_ref().is_some_and(|hover| {
            Some(&hover.id) == id.as_ref() && (hover.active().is_some() || hover.waits())
        })
    }

    /// A click on what [`Main::takes_link`] found. Returns the address the browser is to open.
    pub(super) fn open_terminal_link(&mut self) -> Option<String> {
        let hover = self.terminal.hover.as_mut()?;
        let at = hover.active();
        if let Some(at) = at
            && hover.readings[at].url
        {
            return Some(hover.readings[at].text.clone());
        }
        if at.is_none() {
            hover.wanted = true;
        } else {
            self.open_terminal_path();
        }
        None
    }

    /// `shell.openInEditor` of the path under the pointer; the server reads its line from its end.
    fn open_terminal_path(&mut self) {
        let Some(hover) = &self.terminal.hover else {
            return;
        };
        let Some(at) = hover.active().filter(|&at| !hover.readings[at].url) else {
            return;
        };
        let (id, target) = (hover.id.clone(), hover.targets[at].clone());
        let Some(place) = self.terminal_place() else {
            return;
        };
        let Some((editor, _)) = self.preferred_editor() else {
            self.say_in_terminal(&id, "Unable to open path");
            return;
        };
        let root = place.root.as_str();
        let root = if place.worktree { &place.cwd } else { root };
        let payload = json!({"cwd": target, "editor": editor, "projectRoot": root});
        let call = Call::change(editors::OPEN, payload);
        self.call(call, move |main, answer| {
            if let Err(refusal) = answer {
                main.say_in_terminal(&id, &refusal.text);
            }
        });
    }
}
