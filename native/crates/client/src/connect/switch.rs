//! The row "Talia Connect" of a machine: what the machine says of its link, and what a person is
//! shown and may press. Upstream: `apps/web/src/cloud/t3ConnectState.ts` and the row in
//! `components/settings/SavedEnvironmentRows.tsx`; its answers and sentences are in
//! `tests/upstream/expected/connect_switch.json`.
//!
//! One rule goes above upstream's: a tunnel that may be open is never shown as closed. So a state
//! that is not known is no switch that is off, and a machine whose tunnel is open says so to
//! somebody who is not signed in too.

use serde::{Deserialize, Deserializer};
use url::{Host, Url};

use super::account::SignIn;
use super::link::{ELSEWHERE, Failure, Step};
use super::place::origin;
use super::saved::over_connect;

/// What the machine says of its link (`EnvironmentCloudLinkStateResult`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkState {
    pub linked: bool,
    /// Whose account.
    #[serde(default)]
    pub cloud_user_id: Option<String>,
    /// The address of the account service that it is linked with.
    #[serde(default)]
    relay_url: Option<String>,
    /// Not said by an older server.
    #[serde(default)]
    managed_tunnel_active: Option<bool>,
    #[serde(default)]
    pub publish_agent_activity: bool,
    /// Whether the service keeps webhook requests while the machine is away. Not said by a server
    /// that knows nothing of it.
    #[serde(default)]
    pub hold_webhooks_while_offline: Option<bool>,
    /// The account has let go of it, and the machine knows.
    #[serde(default)]
    pub link_revoked: bool,
    #[serde(default, deserialize_with = "known")]
    pub reachability: Option<Reachability>,
    /// Whether this session may do all of a link. Not said by an older server.
    #[serde(default)]
    linkable_here: Option<bool>,
    /// The name its tunnel leads to it by. Said only while the tunnel is open.
    #[serde(default)]
    tunnel_hostname: Option<String>,
}

/// What the machine found when it last looked at its tunnel from outside.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum Reachability {
    #[serde(rename_all = "camelCase")]
    Reachable {
        ready_connections: Option<i64>,
        protocol: Option<String>,
    },
    Unreachable {
        reason: String,
        hint: Option<String>,
        fix: String,
    },
}

/// A look of a kind that is not known here is none, and the rest of the state is read.
fn known<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Reachability>, D::Error> {
    let said = Option::<serde_json::Value>::deserialize(from)?;
    Ok(said.and_then(|said| serde_json::from_value(said).ok()))
}

/// Whether an address looks like one that an account service gives a machine:
/// `https://<stage>-<16 digits>.<zone>` (`managedEndpointHostname`). The zone is the service's, and
/// nobody tells the app.
#[must_use]
pub fn looks_like_a_tunnel(address: &str) -> bool {
    let name = { address.strip_prefix("https://") }.and_then(|name| name.split_once('.'));
    let key = name.and_then(|(label, _)| label.rsplit_once('-'));
    let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    key.is_some_and(|(stage, key)| {
        !stage.is_empty() && key.len() == 16 && key.bytes().all(is_digit)
    })
}

impl LinkState {
    /// `isManagedTunnelActive`, for somebody who has only the machine's word.
    #[must_use]
    pub fn is_on(&self) -> bool {
        !self.link_revoked && self.managed_tunnel_active.unwrap_or(self.linked)
    }

    /// Where the tunnel leads to the machine, without a slash at its end, for a pairing link. None
    /// unless it is linked and the tunnel is open.
    #[must_use]
    pub fn address(&self) -> Option<String> {
        self.tunnel().filter(|_| self.linked && self.is_on())
    }

    /// The same, however the link stands: only to know the address again.
    #[must_use]
    pub fn tunnel(&self) -> Option<String> {
        let name = self.tunnel_hostname.as_deref()?;
        let address = format!("https://{name}");
        let url = Url::parse(&address).ok()?;
        // A name and nothing else, and not the one that a machine of an account is saved under.
        let is_name = url.host() == Some(Host::Domain(name));
        (is_name && !over_connect(&address)).then_some(address)
    }

    /// `cloudChangeReplacesLink` for turning it on. Also of one whose link is gone and whose tunnel
    /// is not yet.
    pub(super) fn needs_link(&self) -> bool {
        !self.linked || !self.is_on()
    }

    /// Whether it is on for another account than `user`'s.
    #[must_use]
    pub fn is_anothers(&self, user: Option<&str>) -> bool {
        let whose = self.cloud_user_id.as_deref();
        self.linked && !self.link_revoked && whose.is_some() && user.is_some() && whose != user
    }

    /// Whether it says that it is in the account of `user`.
    pub(super) fn is_of(&self, user: Option<&str>) -> bool {
        self.linked && user.is_some() && self.cloud_user_id.as_deref() == user
    }

    /// Whether it is linked with another account service than `service`: a server of T3 Code is, when
    /// its owner uses T3's own. Its tunnel may be closed then, as it may be linked for other things.
    #[must_use]
    pub fn is_elsewhere(&self, service: &str) -> bool {
        let with = self.relay_url.as_deref();
        let differs = with.is_some_and(|with| origin(with).as_deref() != Some(service));
        self.linked && !self.link_revoked && differs
    }

    /// Whether it says that nothing of a link is left, the tunnel's program too.
    pub(super) fn is_closed(&self) -> bool {
        !self.linked && !self.managed_tunnel_active.unwrap_or(false)
    }

    #[must_use]
    pub fn linkable_here(&self) -> bool {
        self.linkable_here.unwrap_or(true)
    }
}

impl Reachability {
    /// `formatConnectReachable`, and for one that is not reached why and what helps.
    fn line(&self) -> String {
        match self {
            Self::Reachable {
                ready_connections,
                protocol,
            } => {
                let mut parts = vec!["Tunnel connected".to_owned()];
                if let Some(count) = ready_connections {
                    let more = if *count == 1 { "" } else { "s" };
                    parts.push(format!("{count} connection{more}"));
                }
                let protocol = protocol.as_deref().filter(|name| !name.is_empty());
                parts.extend(protocol.map(str::to_uppercase));
                parts.join(" · ")
            }
            Self::Unreachable { reason, hint, fix } => {
                let hint = hint.as_deref().unwrap_or_default();
                let fix = format!("Fix: {fix}");
                let parts = [reason.as_str(), hint, &fix];
                let said: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
                said.join(" ")
            }
        }
    }
}

/// What this app knows of a machine's link.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Known {
    /// It was not read yet.
    #[default]
    Unread,
    /// The server is of a time before these routes.
    Old,
    /// Why it cannot be read.
    Failed(String),
    Read(LinkState),
}

/// What the session at the machine may do. None until the server has said it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct May {
    pub read: Option<bool>,
    pub write: Option<bool>,
    pub configure: Option<bool>,
}

/// The row "Hold webhooks while offline".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    pub words: &'static str,
    pub on: bool,
    /// A press does something.
    pub ready: bool,
    /// Why it does not, where that is of the session.
    pub why: Option<&'static str>,
}

/// All that the row depends on.
pub struct Facts<'a> {
    pub known: &'a Known,
    /// The address of the account service of this app. None where that does not matter.
    pub service: Option<&'a str>,
    pub may: May,
    pub sign_in: &'a SignIn,
    /// The switch was pressed and waits for the sign-in.
    pub waits: bool,
    /// What is being done now.
    pub doing: Option<Step>,
    /// How the last press ended, when not well.
    pub failure: Option<&'a Failure>,
    /// There is no connection to the machine.
    pub away: bool,
}

/// What stands at the end of the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// It cannot be switched from here.
    Nothing,
    /// Whether it is on is not known.
    Unknown,
    /// Pressing leads to the sign-in and turns it on after that.
    SignIn,
    /// The sign-in is under way, and pressing gives it up.
    Waits,
    Switch {
        on: bool,
        /// A press does something.
        ready: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub words: String,
    /// The line below: how it is, or what went wrong.
    pub note: Option<String>,
    /// The line below says something bad.
    pub bad: bool,
    /// It is put right on the page of the account.
    pub in_account: bool,
    pub control: Control,
}

const HOLD: &str = "Keep webhook requests for up to 24 hours while this environment is offline, \
    then deliver them. Off: Talia Connect only forwards requests and stores nothing.";
const HOLDING: &str = "Turning on. Until the machine answers, webhook requests are not held.";
const HOLDS_NOT: &str =
    "Turning off. Until the machine answers, webhook requests may still be held.";
const HOLD_AWAY: &str = "No connection to the server: what it has now is not known.";
const NO_READ: &str = "To edit these settings, pair this connection with both View relay and \
    Manage relay permissions.";
const NO_WRITE: &str = "Your session does not have permission to manage Talia Connect access.";
pub(super) const NO_CONFIGURE: &str =
    "This connection needs the relay configuration permission to configure Talia Connect.";
const OFFER: &str = "Make this environment available to your other devices through Talia Connect.";
const SIGN_IN: &str = "Sign in to make this environment available to your other devices through \
    Talia Connect.";
const REVOKED: &str =
    "This environment was removed from Talia Connect. Turn it on to link it again.";
const REACHED: &str = "This environment is available to your other devices through Talia Connect.";
const NOT_REACHED: &str = "Talia Connect is on, but other devices cannot reach this environment.";
const UNCHECKED: &str = "Talia Connect is on. Reachability has not been checked yet.";
// Not upstream's from here on.
const ON_HOST: &str = "Run `talia connect` on that machine to make it available to your other \
    devices.";
const REVOKED_ON_HOST: &str = "This environment was removed from Talia Connect. Run `talia \
    connect` on that machine to link it again.";
const OLD: &str = "The server on this machine is too old to be switched from here. Update it, or \
    run `talia connect` on that machine.";
const AWAY: &str = "No connection to the server: what it has now is not known, the tunnel may be \
    open.";
const UNREAD: &str = "Asking the machine how it stands.";
const UNREADABLE: &str = "Whether Talia Connect is on is not known: the tunnel may be open.";
const WAITS: &str = "Finish the sign-in in the browser. The machine is linked right after it.";
const ANOTHERS: &str = "Talia Connect is on for another account than yours. Turn it off to link \
    this environment to your account.";
const SIGNED_OUT: &str = "You are not signed in to Talia Connect here. Turning it off closes the \
    tunnel, and the account goes on listing this machine.";

impl Hold {
    /// `wanted`: what a press that is not answered yet turns it to. None where there is nothing to
    /// hold for: as upstream only with a tunnel and somebody signed in, and here also only for a
    /// server that knows the setting.
    #[must_use]
    pub fn of(facts: &Facts<'_>, wanted: Option<bool>) -> Option<Self> {
        let Known::Read(state) = facts.known else {
            return None;
        };
        let holds = state.hold_webhooks_while_offline?;
        let elsewhere = { facts.service }.is_some_and(|service| state.is_elsewhere(service));
        let signed_in = matches!(facts.sign_in, SignIn::In { .. });
        if !state.is_on() || elsewhere || !signed_in || facts.may.read == Some(false) {
            return None;
        }
        let words = match wanted {
            Some(true) => HOLDING,
            Some(false) => HOLDS_NOT,
            None if facts.away => HOLD_AWAY,
            None => HOLD,
        };
        let busy = facts.doing.is_some() || wanted.is_some() || facts.away;
        Some(Self {
            words,
            on: wanted.unwrap_or(holds),
            ready: facts.may.write == Some(true) && !busy,
            why: (facts.may.write == Some(false)).then_some(NO_WRITE),
        })
    }
}

impl Row {
    fn new(words: &str, control: Control) -> Self {
        Self {
            words: words.to_owned(),
            note: None,
            bad: false,
            in_account: false,
            control,
        }
    }

    fn noted(self, note: impl Into<String>, bad: bool) -> Self {
        Self {
            note: Some(note.into()),
            bad,
            ..self
        }
    }

    #[must_use]
    pub fn of(facts: &Facts<'_>) -> Self {
        // As long as something is under way the tunnel may be open, or about to be.
        let held = Control::Switch {
            on: true,
            ready: false,
        };
        if let Some(step) = facts.doing {
            return Self::new(step.words(), held);
        }
        if facts.may.read == Some(false) {
            return Self::new(NO_READ, Control::Nothing);
        }
        let row = match facts.known {
            Known::Old => return Self::new(OLD, Control::Nothing),
            Known::Unread if facts.away => Self::new(AWAY, Control::Unknown),
            Known::Unread => Self::new(UNREAD, Control::Unknown),
            Known::Failed(why) => Self::new(UNREADABLE, Control::Unknown).noted(why, true),
            // What was heard before may have changed since.
            Known::Read(_) if facts.away => Self::new(AWAY, Control::Unknown),
            Known::Read(state) => Self::read(facts, state),
        };
        match facts.failure {
            Some(failure) => Self {
                in_account: failure.full.is_some() || failure.listed,
                ..row.noted(&failure.words, true)
            },
            None => row,
        }
    }

    fn read(facts: &Facts<'_>, state: &LinkState) -> Self {
        // Neither on nor off: turning it either way would end that link.
        if { facts.service }.is_some_and(|service| state.is_elsewhere(service)) {
            return Self::new(ELSEWHERE, Control::Nothing);
        }
        let write = facts.may.write == Some(true);
        if state.is_on() {
            return Self::on(facts, state, write);
        }
        let here = state.linkable_here() && facts.may.write != Some(false);
        if !here {
            let words = if state.link_revoked {
                REVOKED_ON_HOST
            } else {
                ON_HOST
            };
            return Self::new(words, Control::Nothing);
        }
        let switch = |ready| Control::Switch { on: false, ready };
        // Before the sign-in: nobody signs in for something that they may not do then.
        if facts.may.configure == Some(false) {
            return Self::new(OFFER, switch(false)).noted(NO_CONFIGURE, false);
        }
        let ready = write && facts.may.configure == Some(true);
        match facts.sign_in {
            SignIn::In { .. } if state.link_revoked => Self::new(REVOKED, switch(ready)),
            SignIn::In { .. } => Self::new(OFFER, switch(ready)),
            SignIn::Loading => Self::new(OFFER, switch(false)),
            SignIn::Under(_) if facts.waits => Self::new(WAITS, Control::Waits),
            SignIn::Under(_) | SignIn::Out { .. } => Self::new(SIGN_IN, Control::SignIn),
        }
    }

    fn on(facts: &Facts<'_>, state: &LinkState, write: bool) -> Self {
        let user = match facts.sign_in {
            SignIn::In { user, .. } => user.as_deref(),
            _ => None,
        };
        let words = match &state.reachability {
            _ if state.is_anothers(user) => ANOTHERS,
            Some(Reachability::Reachable { .. }) => REACHED,
            Some(Reachability::Unreachable { .. }) => NOT_REACHED,
            None => UNCHECKED,
        };
        let row = Self::new(
            words,
            Control::Switch {
                on: true,
                ready: write,
            },
        );
        if facts.may.write == Some(false) {
            return row.noted(NO_WRITE, false);
        }
        match &state.reachability {
            Some(looked @ Reachability::Unreachable { .. }) => row.noted(looked.line(), true),
            _ if matches!(facts.sign_in, SignIn::Out { .. }) => row.noted(SIGNED_OUT, false),
            Some(looked) => row.noted(looked.line(), false),
            None => row,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::{Value, json};

    use super::super::sign_in;
    use super::*;

    static OUT: SignIn = SignIn::Out { why: None };

    /// Against `expected/connect_switch.json`.
    pub(in crate::connect) fn compare(upstream: &Value) {
        let list = |name: &str| upstream[name].as_array().expect("a list").clone();
        for made in list("states") {
            let state = read(made["state"].clone());
            assert_eq!(state.is_on(), made["on"] == true, "{made}");
            assert_eq!(state.linkable_here(), made["here"] == true, "{made}");
            assert_eq!(state.needs_link(), made["links"] == true, "{made}");
        }
        for made in list("looks") {
            let look: Reachability = serde_json::from_value(made["look"].clone()).expect("a look");
            assert_eq!(look.line(), made["line"], "{made}");
        }
        let sentences: Vec<String> = { list("sentences").into_iter() }
            .filter_map(|one| Some(one.as_str()?.replace("T3 Connect", "Talia Connect")))
            .collect();
        for ours in [
            HOLD,
            NO_READ,
            NO_WRITE,
            NO_CONFIGURE,
            OFFER,
            SIGN_IN,
            REVOKED,
            REACHED,
            NOT_REACHED,
            UNCHECKED,
        ] {
            assert!(sentences.iter().any(|theirs| theirs == ours), "{ours}");
        }
    }

    fn read(state: Value) -> LinkState {
        serde_json::from_value(state).expect("a state")
    }

    #[test]
    fn a_link_gets_the_address_only_while_the_tunnel_is_open() {
        let open = json!({"linked": true, "managedTunnelActive": true, "linkRevoked": false,
            "tunnelHostname": "prod-0123456789.connect.example"});
        let address = |key: &str, value: Value| {
            let mut state = open.clone();
            state[key] = value;
            read(state).address()
        };
        let there = "https://prod-0123456789.connect.example";
        assert_eq!(address("linked", json!(true)).as_deref(), Some(there));
        assert_eq!(address("linked", json!(false)), None);
        assert_eq!(address("managedTunnelActive", json!(false)), None);
        assert_eq!(address("linkRevoked", json!(true)), None);
        for name in [
            Value::Null,
            json!(""),
            json!("0123456789abcdef.connect.invalid"),
            json!("prod.example/x"),
            json!("prod.example:8443"),
            json!("someone@prod.example"),
            json!("127.0.0.1"),
        ] {
            assert_eq!(address("tunnelHostname", name.clone()), None, "{name}");
        }
    }

    #[test]
    fn the_address_of_a_tunnel_is_known_by_its_form() {
        assert!(looks_like_a_tunnel(
            "https://prod-0123456789abcdef.connect.example"
        ));
        for other in [
            "http://prod-0123456789abcdef.connect.example",
            "https://prod-0123456789.connect.example",
            "https://prod-0123456789abcdeg.connect.example",
            "https://0123456789abcdef.connect.example",
            "https://box.tail1234.ts.net",
            "https://box.example/prod-0123456789abcdef.x",
            "",
        ] {
            assert!(!looks_like_a_tunnel(other), "{other}");
        }
    }

    const ALL: May = May {
        read: Some(true),
        write: Some(true),
        configure: Some(true),
    };

    fn signed_in() -> SignIn {
        SignIn::In {
            id: "sign-in-1".to_owned(),
            user: Some("user_1".to_owned()),
            identity: None,
        }
    }

    /// [`Facts`] that a test changes.
    struct Case {
        known: Known,
        may: May,
        sign_in: SignIn,
        waits: bool,
        doing: Option<Step>,
        away: bool,
    }

    fn row(state: &Value, change: impl FnOnce(&mut Case)) -> Row {
        let mut case = Case {
            known: Known::Read(read(state.clone())),
            may: ALL,
            sign_in: signed_in(),
            waits: false,
            doing: None,
            away: false,
        };
        change(&mut case);
        Row::of(&Facts {
            known: &case.known,
            service: Some("https://relay.example.org"),
            may: case.may,
            sign_in: &case.sign_in,
            waits: case.waits,
            doing: case.doing,
            failure: None,
            away: case.away,
        })
    }

    fn off() -> Value {
        json!({"linked": false, "managedTunnelActive": false, "linkableHere": true})
    }

    fn on() -> Value {
        json!({"linked": true, "managedTunnelActive": true, "cloudUserId": "user_1",
            "linkableHere": true})
    }

    const OFF: Control = Control::Switch {
        on: false,
        ready: true,
    };
    const ON: Control = Control::Switch {
        on: true,
        ready: true,
    };

    #[test]
    fn it_shows_how_the_machine_stands() {
        let shown = row(&off(), |_| {});
        assert_eq!((shown.words.as_str(), shown.control), (OFFER, OFF));
        let shown = row(&on(), |_| {});
        assert_eq!((shown.words.as_str(), shown.control), (UNCHECKED, ON));
        let mut revoked = on();
        revoked["linkRevoked"] = json!(true);
        let shown = row(&revoked, |_| {});
        assert_eq!((shown.words.as_str(), shown.control), (REVOKED, OFF));

        let mut away = on();
        away["reachability"] = json!({"status": "unreachable", "checkedAt": "x", "cause": "x",
            "reason": "Port 7844 is blocked.", "hint": null, "fix": "Open it."});
        let shown = row(&away, |_| {});
        assert_eq!(shown.words, NOT_REACHED);
        let note = "Port 7844 is blocked. Fix: Open it.";
        assert_eq!((shown.note.as_deref(), shown.bad), (Some(note), true));
        // A look of a later kind hides nothing of the rest.
        away["reachability"] = json!({"status": "sleeping"});
        assert_eq!(row(&away, |_| {}).words, UNCHECKED);
    }

    #[test]
    fn a_tunnel_that_may_be_open_is_never_shown_as_off() {
        let not_off = |shown: &Row, why: &str| {
            let off = matches!(
                shown.control,
                Control::Switch { on: false, .. } | Control::SignIn | Control::Waits
            );
            assert!(!off, "{why}: {shown:?}");
        };
        let out = SignIn::Out { why: None };
        for known in [
            Known::Unread,
            Known::Old,
            Known::Failed("The server did not answer in time.".to_owned()),
        ] {
            not_off(&row(&off(), |case| case.known = known), "not known");
        }
        not_off(&row(&off(), |case| case.away = true), "no connection");
        for step in [Step::Asking, Step::Opening, Step::Closing] {
            let shown = row(&off(), |case| case.doing = Some(step));
            not_off(&shown, "under way");
            assert_eq!(shown.words, step.words());
        }
        // Whoever is not signed in sees it too, and may close it.
        let shown = row(&on(), |case| case.sign_in = out);
        assert_eq!(shown.control, ON);
        assert_eq!(shown.note.as_deref(), Some(SIGNED_OUT));
        // The program still runs although the link is gone.
        let held = json!({"linked": false, "managedTunnelActive": true});
        assert_eq!(row(&held, |_| {}).control, ON);
    }

    #[test]
    fn what_may_not_be_done_says_why() {
        let may = |change: fn(&mut May)| {
            let mut may = ALL;
            change(&mut may);
            may
        };
        let shown = row(&on(), |case| case.may = may(|may| may.read = Some(false)));
        assert_eq!(
            (shown.words.as_str(), shown.control),
            (NO_READ, Control::Nothing)
        );
        let no_write = may(|may| may.write = Some(false));
        let shown = row(&on(), |case| case.may = no_write);
        let held = Control::Switch {
            on: true,
            ready: false,
        };
        assert_eq!(
            (shown.note.as_deref(), shown.control),
            (Some(NO_WRITE), held)
        );
        let shown = row(&off(), |case| case.may = no_write);
        assert_eq!(
            (shown.words.as_str(), shown.control),
            (ON_HOST, Control::Nothing)
        );
        // Turning off needs less than turning on.
        let no_configure = may(|may| may.configure = Some(false));
        assert_eq!(row(&on(), |case| case.may = no_configure).control, ON);
        let shown = row(&off(), |case| case.may = no_configure);
        assert_eq!(shown.note.as_deref(), Some(NO_CONFIGURE));
        let mut elsewhere = off();
        elsewhere["linkableHere"] = json!(false);
        assert_eq!(row(&elsewhere, |_| {}).words, ON_HOST);
        elsewhere["linkRevoked"] = json!(true);
        assert_eq!(row(&elsewhere, |_| {}).words, REVOKED_ON_HOST);
        // Until the server has said what this session may do, nothing can be pressed.
        let shown = row(&off(), |case| case.may = May::default());
        let still = Control::Switch {
            on: false,
            ready: false,
        };
        assert_eq!(shown.control, still);
    }

    #[test]
    fn webhooks_are_held_only_for_a_machine_with_a_tunnel() {
        let hold = |state: &Value, wanted: Option<bool>, change: fn(&mut Facts<'_>)| {
            let (known, sign_in) = (Known::Read(read(state.clone())), signed_in());
            let mut facts = Facts {
                known: &known,
                service: Some("https://relay.example.org"),
                may: ALL,
                sign_in: &sign_in,
                waits: false,
                doing: None,
                failure: None,
                away: false,
            };
            change(&mut facts);
            Hold::of(&facts, wanted)
        };
        let mut state = on();
        // An older server would say yes to a press and hold nothing.
        assert_eq!(hold(&state, None, |_| {}), None);
        state["holdWebhooksWhileOffline"] = json!(false);
        let shown = hold(&state, None, |_| {}).expect("a row");
        assert_eq!((shown.words, shown.on, shown.ready), (HOLD, false, true));
        let shown = hold(&state, Some(true), |_| {}).expect("a row");
        assert_eq!((shown.words, shown.on, shown.ready), (HOLDING, true, false));
        let shown = hold(&state, None, |facts| facts.away = true).expect("a row");
        assert_eq!((shown.words, shown.ready), (HOLD_AWAY, false));
        let shown = hold(&state, None, |facts| facts.doing = Some(Step::Closing));
        assert!(!shown.expect("a row").ready);
        let shown = hold(&state, None, |facts| facts.may.write = Some(false)).expect("a row");
        assert_eq!((shown.ready, shown.why), (false, Some(NO_WRITE)));
        assert_eq!(hold(&state, None, |facts| facts.sign_in = &OUT), None);
        state["relayUrl"] = json!("https://relay.example.com");
        assert_eq!(hold(&state, None, |_| {}), None, "of another service");
        let mut off = off();
        off["holdWebhooksWhileOffline"] = json!(true);
        assert_eq!(hold(&off, None, |_| {}), None);
    }

    #[test]
    fn the_account_decides_what_a_press_does() {
        let out = SignIn::Out { why: None };
        let shown = row(&off(), |case| case.sign_in = out);
        assert_eq!(
            (shown.words.as_str(), shown.control),
            (SIGN_IN, Control::SignIn)
        );
        let under = SignIn::Under(sign_in::Step::Starting);
        let shown = row(&off(), |case| {
            case.sign_in = under;
            case.waits = true;
        });
        assert_eq!(
            (shown.words.as_str(), shown.control),
            (WAITS, Control::Waits)
        );
        let mut anothers = on();
        anothers["cloudUserId"] = json!("user_2");
        let shown = row(&anothers, |_| {});
        assert_eq!((shown.words.as_str(), shown.control), (ANOTHERS, ON));
        // A link with another service is none of Talia Connect, whosever it is.
        for tunnel in [true, false] {
            anothers["managedTunnelActive"] = json!(tunnel);
            anothers["relayUrl"] = json!("https://relay.example.com");
            let shown = row(&anothers, |_| {});
            let elsewhere = (ELSEWHERE, Control::Nothing);
            assert_eq!((shown.words.as_str(), shown.control), elsewhere);
        }
        let mut ours = on();
        ours["relayUrl"] = json!("https://relay.example.org/");
        assert_eq!(row(&ours, |_| {}).control, ON);
    }
}
