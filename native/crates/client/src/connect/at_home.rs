//! The row "Local network access" of a machine: a switch of talia's own, off at first, by which the
//! devices of the machine's Talia Connect account get to it at home without the tunnel. The port
//! that it opens is the server's (`crates/talia-server/src/home.rs`).
//!
//! As with the tunnel, a port that may be open is never shown as closed.

use super::switch::{Facts, Known, NO_WRITE};

const OFF: &str = "Open this server's port on the local network and Tailscale, only for devices \
    signed in to the machine's Talia Connect account. They then connect without the tunnel. Nothing \
    encrypts what is sent over the local network.";
const TURNS_ON: &str = "Turning on. The port opens once the machine has answered.";
const TURNS_OFF: &str = "Turning off. Until the machine answers, its port may still be open.";
const AWAY: &str = "No connection to the server: what it has now is not known, its port may be open \
    on the local network.";
const NOWHERE: &str = "On, but this machine has no address on a local network or Tailscale now where \
    its port is open.";
const NO_ACCESS: &str = "Your session does not have permission to manage access.";
/// So many addresses are named.
const NAMED: usize = 3;

/// What the row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtHome {
    pub words: String,
    pub on: bool,
    /// A press does something.
    pub ready: bool,
    /// Why it does not, where that is of the session.
    pub why: Option<&'static str>,
}

/// Where it is open, and for whom.
fn open_at(addresses: &[String]) -> String {
    if addresses.is_empty() {
        return NOWHERE.to_owned();
    }
    let short = |one: &String| one.trim_start_matches("http://").to_owned();
    let named: Vec<String> = addresses.iter().take(NAMED).map(short).collect();
    let more = match addresses.len().saturating_sub(NAMED) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    format!(
        "Open at {}{more}, only for devices signed in to the machine's Talia Connect account. \
         Nothing encrypts what is sent over the local network.",
        named.join(", ")
    )
}

impl AtHome {
    /// `wanted`: what a press that is not answered yet turns it to. None without a tunnel, and for a
    /// server that says nothing of it: it is older, or was started with an address of its own.
    ///
    /// It is shown to somebody who is not signed in too, or in another account: they see that it is
    /// open, and can shut it.
    #[must_use]
    pub fn of(facts: &Facts<'_>, wanted: Option<bool>) -> Option<Self> {
        let Known::Read(state) = facts.known else {
            return None;
        };
        let is_on = state.account_devices_at_home?;
        if !state.is_on() || facts.may.read == Some(false) {
            return None;
        }
        let words = match wanted {
            Some(true) => TURNS_ON.to_owned(),
            Some(false) => TURNS_OFF.to_owned(),
            None if facts.away => AWAY.to_owned(),
            None if is_on => open_at(state.home_addresses.as_deref().unwrap_or_default()),
            None => OFF.to_owned(),
        };
        let busy = facts.doing.is_some() || wanted.is_some() || facts.away;
        let on = wanted.unwrap_or(is_on);
        // It opens a way in, so turning it on takes the right to give access. Shutting it does not.
        let gives = on || facts.may.access == Some(true);
        let why = if facts.may.write == Some(false) {
            Some(NO_WRITE)
        } else {
            (!on && facts.may.access == Some(false)).then_some(NO_ACCESS)
        };
        Some(Self {
            words,
            on,
            ready: facts.may.write == Some(true) && gives && !busy,
            why,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::account::SignIn;
    use super::super::link::Step;
    use super::super::switch::{LinkState, May};
    use super::*;

    const OUT: SignIn = SignIn::Out { why: None };
    const ALL: May = May {
        read: Some(true),
        write: Some(true),
        configure: Some(true),
        access: Some(true),
    };

    fn state(at_home: &Value, addresses: &Value) -> Value {
        json!({"linked": true, "cloudUserId": "user_1", "relayUrl": "https://relay.example.org",
            "managedTunnelActive": true, "publishAgentActivity": false,
            "accountDevicesAtHome": at_home, "homeAddresses": addresses})
    }

    fn shown(
        state: &Value,
        wanted: Option<bool>,
        change: impl FnOnce(&mut Facts<'_>),
    ) -> Option<AtHome> {
        let link: LinkState = serde_json::from_value(state.clone()).expect("a state");
        let known = Known::Read(Box::new(link));
        let mut facts = Facts {
            known: &known,
            service: Some("https://relay.example.org"),
            may: ALL,
            sign_in: &OUT,
            waits: false,
            doing: None,
            failure: None,
            unencrypted: None,
            away: false,
            own: true,
            this_computer: false,
            name: None,
            ssh: None,
        };
        change(&mut facts);
        AtHome::of(&facts, wanted)
    }

    #[test]
    fn it_is_there_only_where_the_server_says_it_and_has_a_tunnel() {
        let mut older = state(&json!(false), &json!([]));
        let fields = older.as_object_mut().expect("a state");
        fields.remove("accountDevicesAtHome");
        assert_eq!(shown(&older, None, |_| {}), None);
        // Something of another kind is none, and the rest is read.
        assert_eq!(shown(&state(&json!("on"), &json!(7)), None, |_| {}), None);
        let mut closed = state(&json!(true), &json!([]));
        closed["managedTunnelActive"] = json!(false);
        assert_eq!(shown(&closed, None, |_| {}), None);
        let off = shown(&state(&json!(false), &json!([])), None, |_| {}).expect("a row");
        assert_eq!((off.words.as_str(), off.on, off.ready), (OFF, false, true));
    }

    #[test]
    fn it_says_where_it_is_open() {
        let words = |addresses: Value| {
            let row = shown(&state(&json!(true), &addresses), None, |_| {}).expect("a row");
            assert!(row.on && row.ready);
            row.words
        };
        assert_eq!(words(json!([])), NOWHERE);
        let one = words(json!(["http://192.168.1.20:3773"]));
        assert!(
            one.starts_with("Open at 192.168.1.20:3773, only for"),
            "{one}"
        );
        let many: Vec<_> = (1..=5).map(|n| format!("http://10.0.0.{n}:3773")).collect();
        let many = words(json!(many));
        let named = "Open at 10.0.0.1:3773, 10.0.0.2:3773, 10.0.0.3:3773 and 2 more, only for";
        assert!(many.starts_with(named), "{many}");
    }

    #[test]
    fn what_may_be_open_is_not_shown_as_closed() {
        let (on, off) = (
            state(&json!(true), &json!(["http://192.168.1.20:3773"])),
            state(&json!(false), &json!([])),
        );
        let row = |state: &Value, wanted, change: fn(&mut Facts<'_>)| {
            let row = shown(state, wanted, change).expect("a row");
            (row.words, row.on, row.ready)
        };
        assert_eq!(
            row(&off, Some(true), |_| {}),
            (TURNS_ON.to_owned(), true, false)
        );
        assert_eq!(
            row(&on, Some(false), |_| {}),
            (TURNS_OFF.to_owned(), false, false)
        );
        for state in [&on, &off] {
            let (words, _, ready) = row(state, None, |facts| facts.away = true);
            assert_eq!((words.as_str(), ready), (AWAY, false));
        }
        assert!(!row(&on, None, |facts| facts.doing = Some(Step::Closing)).2);
    }

    #[test]
    fn it_takes_more_to_open_than_to_shut() {
        let (on, off) = (
            state(&json!(true), &json!([])),
            state(&json!(false), &json!([])),
        );
        let row = |state: &Value, change: fn(&mut Facts<'_>)| {
            let row = shown(state, None, change).expect("a row");
            (row.ready, row.why)
        };
        let without: fn(&mut Facts<'_>) = |facts| facts.may.access = Some(false);
        assert_eq!(row(&off, without), (false, Some(NO_ACCESS)));
        assert_eq!(row(&on, without), (true, None));
        let without: fn(&mut Facts<'_>) = |facts| facts.may.write = Some(false);
        assert_eq!(row(&off, without), (false, Some(NO_WRITE)));
        assert_eq!(row(&on, without), (false, Some(NO_WRITE)));
    }
}
