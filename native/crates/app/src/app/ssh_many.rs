//! Several machines over SSH, one after the other: the person ticks which. Each says what became
//! of it, and none is tried again by itself.

use std::path::PathBuf;

use talia_native_client::ssh::{Host, Saved, Target, hosts};

use super::App;

const NOT_SAVED: &str =
    "Another machine could not be saved. Save that one again first, then connect this one.";

/// The list, while it is open.
pub struct Many {
    pub rows: Vec<Row>,
    /// How many keys had been typed when "Connect" was pressed.
    pub(crate) since: u64,
}

pub struct Row {
    pub host: Host,
    pub ticked: bool,
    pub how: How,
}

/// How far a machine of the list is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum How {
    #[default]
    Offered,
    Waits,
    Connecting,
    /// It is here now, by this name.
    Added(String),
    Failed(String),
}

impl Row {
    /// Whether its box can be changed.
    #[must_use]
    pub fn is_free(&self) -> bool {
        matches!(self.how, How::Offered | How::Failed(_))
    }
}

impl Many {
    /// How many "Connect" would begin with.
    #[must_use]
    pub fn chosen(&self) -> usize {
        { self.rows.iter() }
            .filter(|row| row.ticked && row.is_free())
            .count()
    }

    #[must_use]
    pub fn is_busy(&self) -> bool {
        { self.rows.iter() }.any(|row| matches!(row.how, How::Waits | How::Connecting))
    }
}

/// Whether the machine that is reached by `here` is the one of the list at `there`.
fn is_same(here: &Target, there: &Target) -> bool {
    let port = |of: &Target| of.port.unwrap_or(22);
    let same_user = match (&here.username, &there.username) {
        (Some(here), Some(there)) => here == there,
        // The settings of `ssh` say who, or nobody does.
        _ => true,
    };
    here.alias == there.alias && port(here) == port(there) && same_user
}

impl App {
    /// "Choose…": reads the hosts. Nothing is ticked, and those that are in talia are left out.
    pub fn ssh_many_open(&mut self) {
        let test = self.ssh.home.clone();
        let own = { std::env::var_os("T3CODE_HOME") }
            .filter(|own| test.is_none() && !own.to_string_lossy().trim().is_empty());
        let Some(home) = test.or_else(|| std::env::var_os("HOME").map(PathBuf::from)) else {
            return;
        };
        let other = own.map_or_else(|| home.join(".t3"), PathBuf::from);
        // The way to one that could not be saved may be left there, and it is not in talia.
        let mut saved = Saved::read(&self.store).machines;
        saved.retain(|id, _| {
            let mut known = self.machines.known.iter();
            known.any(|one| one.environment_id == *id) || self.machines.is_being_saved(id)
        });
        let is_here = |target: &Target| saved.values().any(|here| is_same(here, target));
        let rows = hosts(&home, &other.join("userdata"))
            .into_iter()
            .filter(|host| !is_here(&host.target))
            .map(|host| Row {
                host,
                ticked: false,
                how: How::Offered,
            });
        self.ssh.many = Some(Many {
            rows: rows.collect(),
            since: self.ssh.keys,
        });
    }

    /// "Close". What waits is not begun, and the one under way is given up unless its code is used.
    pub fn ssh_many_close(&mut self) {
        self.ssh.many = None;
        self.ssh_gives_up_many();
    }

    pub fn ssh_many_tick(&mut self, key: &str) {
        let many = self.ssh.many.as_mut();
        let mut rows = many.into_iter().flat_map(|many| many.rows.iter_mut());
        if let Some(row) = rows.find(|row| row.is_free() && row.host.target.key() == key) {
            row.ticked = !row.ticked;
        }
    }

    /// "Connect": those that are ticked, in turn.
    pub fn ssh_many_connect(&mut self) {
        let Some(many) = &mut self.ssh.many else {
            return;
        };
        for row in many.rows.iter_mut().filter(|row| row.is_free()) {
            // What failed before and is not ticked now keeps its words.
            if row.ticked {
                row.how = How::Waits;
            }
        }
        many.since = self.ssh.keys;
        self.ssh_many_next();
    }

    /// Begins the next one, once the one before is saved: from then on it is known here, under
    /// whatever name it comes again. One whose page was left can be the same machine, too.
    pub(super) fn ssh_many_next(&mut self) {
        let unsaved = self.machines.unsaved();
        let waits = self.machines.is_saving() || self.ssh.is_left();
        let Some(many) = &mut self.ssh.many else {
            return;
        };
        if waits || many.rows.iter().any(|row| row.how == How::Connecting) {
            return;
        }
        // What kept one from being saved would most likely keep the next, and each that is paired then
        // uses up its code.
        if unsaved {
            for row in many.rows.iter_mut().filter(|row| row.how == How::Waits) {
                row.how = How::Failed(NOT_SAVED.to_owned());
            }
            return;
        }
        let Some(row) = many.rows.iter_mut().find(|row| row.how == How::Waits) else {
            return;
        };
        row.how = How::Connecting;
        let target = row.host.target.clone();
        self.ssh_start_of_many(target);
    }

    /// The machine `key` of the list is through, and the next one begins. Nobody waits for the
    /// words where the list was closed.
    pub(super) fn ssh_many_ended(&mut self, key: &str, how: How) {
        let many = self.ssh.many.as_mut();
        let mut rows = many.into_iter().flat_map(|many| many.rows.iter_mut());
        if let Some(row) = rows.find(|row| row.host.target.key() == key) {
            row.ticked = false;
            row.how = how;
        }
        self.ssh_many_next();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_account_or_port_of_a_host_is_another_machine() {
        let at = |user: &str, port: &str| Target::typed("devbox", user, port).unwrap();
        assert!(is_same(&at("a", ""), &at("a", "22")));
        assert!(is_same(&at("a", ""), &at("", "")));
        assert!(!is_same(&at("a", ""), &at("b", "")));
        assert!(!is_same(&at("a", ""), &at("a", "2222")));
        let other = Target::typed("tower", "a", "").unwrap();
        assert!(!is_same(&at("a", ""), &other));
    }
}
