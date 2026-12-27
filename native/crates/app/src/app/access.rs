//! Letting other devices in: pairing links, the list of devices, revoking: the state, and what
//! changes it.
//!
//! The list is followed while the page is shown. The code of a link lasts only as long as the page
//! and the link: closing the page forgets it, and so does its time being over, and a server that
//! refuses this app.
//!
//! A link's time counts from when this app heard of it, for as long as the server says it holds:
//! the two clocks are not compared. The web app compares them.

mod mcp_apps;

pub use mcp_apps::{Choice, Gate, Step, Wizard};

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use talia_native_client::access::{
    self, Access, Ask, Device, Link, NewLink, Preset, Reply, Secret,
};
use talia_native_client::commits::refusal_words;
use talia_native_client::connect::over_connect;
use talia_native_client::connect_devices::{Request, Trusted};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::network::{self, Endpoint, EndpointKind, Exposure};
use talia_native_client::time::{self, Millis};
use talia_native_client::{Action, Follow, News, Refusal};

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

/// How long a button says "Copied".
const COPIED_FOR: Millis = 2_000;

/// The dialog of a new link.
pub struct Dialog {
    pub label: TextEdit,
    scopes: Vec<&'static str>,
    /// The list of single permissions is shown.
    pub customize: bool,
    pub creating: bool,
    /// So that the answer of a dialog that was closed does not close its successor.
    number: u64,
}

impl Dialog {
    #[must_use]
    pub fn scopes(&self) -> &[&'static str] {
        &self.scopes
    }
}

/// The question before devices lose their access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    Device {
        session_id: String,
        name: String,
        /// What tells it apart from another of the same name.
        facts: String,
        /// It came in through Talia Connect: the server's trust in it ends too.
        through_connect: bool,
    },
    /// A device of Talia Connect that is trusted, by its key.
    Trusted {
        key: String,
        name: String,
        facts: String,
    },
    Others,
}

/// What a device of Talia Connect that is revoked can do after that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// It comes back by itself, or may, unless approval is turned on with it, which is ticked or
    /// not. `sure` when the server has said that approval is off.
    Returns { require: bool, sure: bool },
    /// It waits until somebody approves it.
    Waits,
}

/// What an answer is for.
enum Pending {
    Session,
    Create {
        dialog: u64,
        label: Option<String>,
        scopes: Vec<String>,
    },
    RevokeLink(String),
    RevokeDevice(String),
    RevokeOthers,
    /// The number of the dialog that asked.
    Code(u64),
}

#[derive(Default)]
pub struct State {
    /// The stream's number while the page is shown.
    following: Option<u64>,
    /// The scopes of this session, once the server has said them.
    allowed: Option<Vec<String>>,
    /// The server's sign-in policy, which says who may reach it.
    policy: Option<String>,
    /// The other addresses of "Reachable at" are listed.
    addresses_open: bool,
    /// Why they are not known.
    unverified: Option<String>,
    access: Option<Access>,
    /// The list was heard over the connection there is now.
    fresh: bool,
    /// Why the list cannot be had.
    lost: Option<String>,
    /// Why the last change was not made.
    problem: Option<String>,
    /// The codes of the links made here, by the link's id.
    codes: HashMap<String, Secret>,
    /// The links made here, the newest first: shown when the list cannot be had.
    made: Vec<Link>,
    /// When each link is over, by this app's clock.
    until: HashMap<String, Millis>,
    /// The time of the last look.
    now: Millis,
    /// The links whose address and QR code are shown.
    shared: HashSet<String>,
    /// The address the links name, if the person chose one.
    address: Option<String>,
    /// The links that the person gave this machine's Talia Connect address. For each anew, and
    /// apart from `address`: a link with it works from anywhere.
    from_anywhere: HashSet<String>,
    dialog: Option<Dialog>,
    wizard: Option<Wizard>,
    confirm: Option<Confirm>,
    /// In the question: a new device is not to wait for approval.
    leave_approval: bool,
    /// Approval is being turned on, before the question is acted on.
    securing: bool,
    /// Why it was not turned on.
    unsecured: Option<String>,
    revoking: HashSet<String>,
    revoking_others: bool,
    permissions_open: bool,
    /// The button that says "Copied", and until when.
    copied: Option<(String, Millis)>,
    pending: HashMap<u64, Pending>,
    /// Numbers requests and dialogs. It is kept when the page closes, so that no late answer finds
    /// a later one.
    last: u64,
}

impl App {
    /// The button `what` copied: it says so for a moment. Or the system refused the clipboard.
    pub(crate) fn note_access_copied(&mut self, what: &str, done: bool) {
        let now = (self.clock)();
        self.now = now;
        let Some(main) = self.main_mut() else {
            return;
        };
        if done {
            main.note_copied(what, now);
        } else {
            let title = match what {
                "address" | "tailscale" => "Could not copy address",
                "mcp" | "mcp-url" => "Could not copy the URL",
                "mcp-code" => "Could not copy the code",
                _ if what.starts_with("mcp-") => "Could not copy",
                _ if what.starts_with("code-") => "Could not copy pairing code",
                _ => "Could not copy pairing URL",
            };
            let notice = Notice::error(title).text("The system refused the clipboard.");
            main.notify(notice);
        }
    }
}

impl Main {
    /// Follows the list while its page is shown; what was made there goes when it closes.
    pub(super) fn sync_access(&mut self) {
        let shown = self.own_settings_page() == Some(Page::Access);
        if shown == self.access.following.is_some() {
            return;
        }
        if let Some(number) = self.access.following.take() {
            self.unfollow(number);
        }
        let (last, now) = (self.access.last, self.access.now);
        let address = self.access.address.take();
        self.access = State {
            last,
            now,
            address,
            ..State::default()
        };
        if !shown {
            return;
        }
        self.ask_session();
        let follow = Follow::always(access::SUBSCRIBE, serde_json::json!({}));
        let number = self.follow(follow, |main, news| match news {
            // What this session may do can be another after a new connection.
            News::Again => {
                main.access.lost = None;
                main.access.fresh = false;
                main.ask_session();
            }
            News::Values(events) => {
                if main.access.allowed.is_none() {
                    main.ask_session();
                }
                for event in &events {
                    main.access_event(event);
                }
            }
            News::Ended(refusal) => {
                main.access.lost = refusal.map(|refusal| refusal_words(&refusal));
            }
        });
        self.access.following = Some(number);
    }

    pub(super) fn next_access(&mut self) -> u64 {
        self.access.last += 1;
        self.access.last
    }

    fn ask_access(&mut self, ask: Ask, pending: Pending) {
        let number = self.next_access();
        self.access.pending.insert(number, pending);
        self.act(Action::Access { number, ask });
    }

    pub(crate) fn ask_session(&mut self) {
        let waits = { self.access.pending.values() }.any(|one| matches!(one, Pending::Session));
        if !waits {
            self.ask_access(Ask::Session, Pending::Session);
        }
    }

    /// The client goes by another session now, which may do this. Where nobody asked it is still not
    /// known.
    pub(super) fn session_may_now(&mut self, scopes: &[String]) {
        if self.access.allowed.is_some() {
            self.access.allowed = Some(scopes.to_vec());
        }
    }

    /// The time, before anything of this look is heard.
    pub fn note_access_time(&mut self, now: Millis) {
        self.access.now = now;
        self.connect_devices_time(now);
    }

    /// One event of the stream. Scenes and tests give their own.
    pub fn access_event(&mut self, event: &serde_json::Value) {
        // A link that was used or revoked takes its code with it.
        if event["type"] == "pairingLinkRemoved"
            && let Some(id) = event["payload"]["id"].as_str()
        {
            self.forget_link(id);
        }
        let now = self.access.now;
        let list = self.access.access.get_or_insert_default();
        list.apply(event);
        for link in &list.links {
            let lifetime = if link.created > 0 {
                link.expires - link.created
            } else {
                access::LINK_LIFETIME
            };
            let until = self.access.until.entry(link.id.clone());
            until.or_insert(now + lifetime);
        }
        for one in &list.requests {
            let until = self.access.until.entry(one.id.clone());
            until.or_insert(now + super::connect_devices::lifetime(one));
        }
        self.access.lost = None;
        self.access.fresh |= event["type"] == "snapshot";
        let trusted = list.trusted.as_deref().unwrap_or_default();
        let gone = match &self.access.confirm {
            Some(Confirm::Device { session_id, .. }) => {
                !{ list.devices.iter() }.any(|one| one.session_id == *session_id)
            }
            Some(Confirm::Trusted { key, .. }) => !trusted.iter().any(|one| one.key == *key),
            Some(Confirm::Others) | None => false,
        };
        // What was confirmed already is done, whatever the list says.
        if gone && !self.access.securing {
            self.access.confirm = None;
        }
    }

    /// The code of a link and everything about it.
    fn forget_link(&mut self, id: &str) {
        self.access.codes.remove(id);
        self.access.shared.remove(id);
        self.access.from_anywhere.remove(id);
        self.access.made.retain(|one| one.id != id);
        self.access.until.remove(id);
    }

    pub(super) fn access_answered(&mut self, number: u64, answer: Result<Reply, Refusal>) {
        if self.connect_devices_answered(number, &answer)
            || self.own_sign_in_answered(number, &answer)
        {
            return;
        }
        let Some(pending) = self.access.pending.remove(&number) else {
            return self.peer_code_answered(number, answer);
        };
        match pending {
            Pending::Session => match answer {
                Ok(Reply::Session { scopes, policy }) => {
                    self.access.allowed = Some(scopes);
                    self.access.policy = policy;
                    self.access.unverified = None;
                }
                Ok(_) => {}
                Err(refusal) => {
                    let why = said(refusal, "Could not verify your permissions.");
                    self.access.unverified = Some(why);
                }
            },
            Pending::Create {
                dialog,
                label,
                scopes,
            } => self.link_answered(dialog, label, scopes, answer),
            Pending::Code(asked) => {
                let code = match answer {
                    Ok(Reply::Code(code)) => Some(code),
                    _ => None,
                };
                self.code_answered(asked, code);
            }
            Pending::RevokeLink(id) => {
                self.access.revoking.remove(&id);
                match answer {
                    Ok(reply) => {
                        self.forget_link(&id);
                        // Most likely somebody has just used it.
                        if reply == Reply::Revoked(false) {
                            self.access_failed(
                                "Could not revoke pairing link",
                                "This link was already used or over. Check the list of devices."
                                    .to_owned(),
                            );
                        }
                    }
                    Err(refusal) => self.access_failed(
                        "Could not revoke pairing link",
                        said(refusal, "Failed to revoke pairing link."),
                    ),
                }
            }
            Pending::RevokeDevice(id) => {
                self.access.revoking.remove(&id);
                if let Err(refusal) = answer {
                    self.access_failed(
                        "Could not revoke client access",
                        said(refusal, "Failed to revoke client access."),
                    );
                }
            }
            Pending::RevokeOthers => {
                self.access.revoking_others = false;
                match answer {
                    Ok(Reply::RevokedOthers(count)) => {
                        // The open links end with them.
                        self.access.codes.clear();
                        self.access.shared.clear();
                        self.access.made.clear();
                        let title = if count == 1 {
                            "Revoked 1 other client".to_owned()
                        } else {
                            format!("Revoked {count} clients")
                        };
                        self.notify(Notice::success(title).text(
                            "Other paired clients will need a new pairing link before reconnecting.",
                        ));
                    }
                    Ok(_) => {}
                    Err(refusal) => self.access_failed(
                        "Could not revoke other clients",
                        said(refusal, "Failed to revoke other clients."),
                    ),
                }
            }
        }
    }

    fn access_failed(&mut self, title: &str, why: String) {
        self.access.problem = Some(why.clone());
        self.notify(Notice::error(title).text(why));
    }

    fn link_answered(
        &mut self,
        dialog: u64,
        label: Option<String>,
        scopes: Vec<String>,
        answer: Result<Reply, Refusal>,
    ) {
        let same = |open: &Option<Dialog>| open.as_ref().is_some_and(|open| open.number == dialog);
        match answer {
            Ok(Reply::Link(NewLink { id, code, expires })) => {
                let now = self.access.now;
                let until = self.access.until.entry(id.clone());
                until.or_insert(now + access::LINK_LIFETIME);
                self.access.shared.insert(id.clone());
                self.access.codes.insert(id.clone(), code);
                let link = Link {
                    id,
                    label,
                    scopes,
                    created: now,
                    expires,
                };
                self.access.made.insert(0, link);
                if same(&self.access.dialog) {
                    self.access.dialog = None;
                }
            }
            Ok(_) => {}
            Err(refusal) => {
                let why = said(refusal, "Failed to create pairing URL.");
                self.notify(Notice::error("Could not create pairing URL").text(why));
                if same(&self.access.dialog)
                    && let Some(open) = &mut self.access.dialog
                {
                    open.creating = false;
                }
            }
        }
    }

    // What the page reads.

    /// Whether this session has the scope; none until the server has said.
    #[must_use]
    pub fn may(&self, scope: &str) -> Option<bool> {
        let allowed = self.access.allowed.as_ref()?;
        Some(allowed.iter().any(|one| one == scope))
    }

    /// Why it is not known what this session may do.
    #[must_use]
    pub fn session_unverified(&self) -> Option<&str> {
        let unknown = self.access.allowed.is_none();
        self.access.unverified.as_deref().filter(|_| unknown)
    }

    #[must_use]
    pub fn session_scopes(&self) -> Option<&[String]> {
        self.access.allowed.as_deref()
    }

    /// Who has access; none until heard.
    #[must_use]
    pub fn devices(&self) -> Option<&[Device]> {
        self.access
            .access
            .as_ref()
            .map(|one| one.devices.as_slice())
    }

    /// Whether a link's time is not over yet.
    fn holds(&self, id: &str) -> bool {
        let until = self.access.until.get(id);
        until.is_some_and(|until| *until > self.access.now)
    }

    /// The open links that are not over; none until heard. When the list cannot be had, those made
    /// here are among them.
    #[must_use]
    pub fn open_links(&self) -> Option<Vec<&Link>> {
        let listed = self.access.access.as_ref().map(|one| one.links.as_slice());
        let without = self.may(access::READ) == Some(false) || self.access.lost.is_some();
        let mut links: Vec<&Link> = listed.unwrap_or_default().iter().collect();
        if without {
            let listed = links.len();
            for made in &self.access.made {
                if !links[..listed].iter().any(|one| one.id == made.id) {
                    links.push(made);
                }
            }
        } else if self.access.access.is_none() {
            return None;
        }
        links.retain(|one| self.holds(&one.id));
        Some(links)
    }

    /// The connection is away: what the list says may no longer hold.
    pub(super) fn access_is_stale(&mut self) {
        self.access.fresh = false;
    }

    /// Whether the list was heard over the connection there is now. While it was not, nothing in
    /// it is approved or revoked by a press.
    #[must_use]
    pub fn access_fresh(&self) -> bool {
        self.access.fresh
    }

    /// The devices of Talia Connect that wait to be let in: not over, and not answered here.
    #[must_use]
    pub fn waiting_devices(&self) -> Vec<&Request> {
        let listed = self.access.access.as_ref().map(|one| one.requests.iter());
        { listed.into_iter().flatten() }
            .filter(|one| self.holds(&one.id) && !self.connect_answered(&one.id))
            .collect()
    }

    /// Those that are trusted; none for a server that does not know of them.
    #[must_use]
    pub fn trusted_devices(&self) -> Option<&[Trusted]> {
        self.access.access.as_ref()?.trusted.as_deref()
    }

    /// When the first of those that wait is over.
    pub(super) fn waiting_devices_over_at(&self) -> Option<Millis> {
        let waits = self.waiting_devices().into_iter();
        waits
            .filter_map(|one| self.access.until.get(&one.id).copied())
            .min()
    }

    /// What stands on the page while there is something to approve on it, for as far as it moves
    /// the rows with "Approve".
    pub(super) fn access_rows_that_stand(&self) -> Vec<String> {
        let waits = self.waiting_devices();
        if self.access.following.is_none() || waits.is_empty() {
            return Vec::new();
        }
        let waits = waits.into_iter().enumerate();
        let mut rows: Vec<String> = waits
            .map(|(at, one)| format!("waits {at} {} {}", one.id, one.code))
            .collect();
        let links = self.open_links().into_iter().flatten();
        rows.extend(links.map(|one| format!("link {}", one.id)));
        let devices = self.devices().into_iter().flatten();
        rows.extend(devices.map(|one| format!("client {}", one.session_id)));
        let says = [self.access_problem(), self.access_lost()];
        rows.extend(says.into_iter().flatten().map(str::to_owned));
        rows
    }

    /// What the device of the open question can do once it is revoked. None when none of Talia
    /// Connect is revoked, or the server does not know the setting.
    #[must_use]
    pub fn after_revoking(&self) -> Option<After> {
        let through_connect = match self.access.confirm.as_ref()? {
            Confirm::Device {
                through_connect, ..
            } => *through_connect,
            Confirm::Trusted { .. } => true,
            Confirm::Others => {
                let mut others = { self.devices().into_iter().flatten() }
                    .filter(|one| !one.current && one.through_connect);
                let trusted = self.trusted_devices().unwrap_or_default();
                // This app's own key stays trusted.
                let own = { self.devices().into_iter().flatten() }
                    .any(|one| one.current && one.through_connect);
                others.next().is_some() || trusted.len() > usize::from(own)
            }
        };
        if !through_connect {
            return None;
        }
        let said = self.approval_required()?;
        let known = !self.approval_unsure() && !self.tunnel_stale();
        // On only where the server has said so and it is not being turned off, as the switch.
        if said && known && self.approval_saving() != Some(false) {
            return Some(After::Waits);
        }
        Some(After::Returns {
            require: !self.access.leave_approval,
            sure: known && !said,
        })
    }

    /// Whether "Revoke" waits for the answer about the switch: two changes of it at once could end
    /// either way, and the device is to be revoked only once approval is on.
    #[must_use]
    pub fn revoke_waits(&self) -> bool {
        let secures =
            matches!(self.after_revoking(), Some(After::Returns { require, .. }) if require);
        secures && self.approval_saving().is_some()
    }

    /// The tick "Require approval for new devices" of the question.
    pub fn toggle_require_approval(&mut self) {
        if !self.access.securing {
            self.access.leave_approval = !self.access.leave_approval;
        }
    }

    /// Whether approval is being turned on, before anything is revoked.
    #[must_use]
    pub fn securing(&self) -> bool {
        self.access.securing
    }

    /// Why it was not turned on, so that nothing was revoked.
    #[must_use]
    pub fn unsecured(&self) -> Option<&str> {
        self.access.unsecured.as_deref()
    }

    /// The time a link has left, in words.
    #[must_use]
    pub fn link_expires_in(&self, id: &str) -> String {
        let until = self.access.until.get(id).copied();
        access::expires_in(until.unwrap_or_default(), self.access.now)
    }

    #[must_use]
    pub fn access_lost(&self) -> Option<&str> {
        self.access.lost.as_deref()
    }

    #[must_use]
    pub fn access_problem(&self) -> Option<&str> {
        self.access.problem.as_deref()
    }

    /// The code of a link made here, while it holds.
    #[must_use]
    pub fn link_code(&self, id: &str) -> Option<&Secret> {
        self.access.codes.get(id).filter(|_| self.holds(id))
    }

    #[must_use]
    pub fn link_is_shared(&self, id: &str) -> bool {
        self.access.shared.contains(id)
    }

    /// The addresses a link can name, but for the one of Talia Connect, which only
    /// [`Self::connect_address`] offers: a link never gets it without the choice and the warning.
    #[must_use]
    pub fn link_addresses(&self) -> Vec<String> {
        // Over the account the app reaches the machine at that one.
        let way = self.view.way.as_ref();
        let by_account = way.map_or(self.over_connect(), |way| over_connect(&way.saved));
        let origin = if by_account { "" } else { &self.origin };
        let mut all = access::addresses(origin, self.server_config().value());
        all.retain(|one| !self.is_tunnel(one));
        all
    }

    /// The machine's Talia Connect address where the link with this id can name it. Not one that may
    /// set up Talia Connect, as `talia pair --connect`.
    #[must_use]
    pub fn link_connect_address(&self, id: &str) -> Option<String> {
        let links = self.open_links()?;
        let link = links.into_iter().find(|one| one.id == id)?;
        let sets_up = link.scopes.iter().any(|one| one == access::RELAY_CONFIGURE);
        self.connect_address().filter(|_| !sets_up)
    }

    /// Whether the person gave this link the Talia Connect address, and it still leads here.
    #[must_use]
    pub fn link_from_anywhere(&self, id: &str) -> bool {
        self.access.from_anywhere.contains(id) && self.link_connect_address(id).is_some()
    }

    /// The one this link names: what was chosen for it, else the first. None when there is only the
    /// Talia Connect address and nobody chose it.
    #[must_use]
    pub fn link_address(&self, id: &str) -> Option<String> {
        if self.access.from_anywhere.contains(id)
            && let Some(address) = self.link_connect_address(id)
        {
            return Some(address);
        }
        let all = self.link_addresses();
        let chosen = self.access.address.as_ref();
        { all.iter() }
            .find(|one| Some(*one) == chosen)
            .or_else(|| all.first())
            .cloned()
    }

    /// Who can reach the address the links name, where the server says.
    #[must_use]
    pub fn link_audience(&self, id: &str) -> Option<&'static str> {
        access::audience(&self.link_address(id)?, self.server_config().value())
    }

    /// The server takes nothing of this app any more: it has to pair again.
    #[must_use]
    pub fn access_refused(&self) -> bool {
        matches!(
            self.view.connection,
            Connection::Blocked {
                way_out: WayOut::Pair,
                ..
            }
        )
    }

    #[must_use]
    pub fn pairing_dialog(&self) -> Option<&Dialog> {
        self.access.dialog.as_ref()
    }

    pub fn pairing_label_mut(&mut self) -> Option<&mut TextEdit> {
        self.access.dialog.as_mut().map(|one| &mut one.label)
    }

    #[must_use]
    pub fn access_question(&self) -> Option<&Confirm> {
        self.access.confirm.as_ref()
    }

    /// Whether the revoking of this link or device is under way.
    #[must_use]
    pub fn revoking(&self, id: &str) -> bool {
        self.access.revoking.contains(id)
    }

    #[must_use]
    pub fn revoking_others(&self) -> bool {
        self.access.revoking_others
    }

    #[must_use]
    pub fn permissions_open(&self) -> bool {
        self.access.permissions_open
    }

    #[must_use]
    pub fn copied_access(&self, what: &str) -> bool {
        let now = self.access.now;
        matches!(&self.access.copied, Some((one, until)) if one == what && *until > now)
    }

    /// Where the server listens, for a session that may look after the server.
    #[must_use]
    pub fn exposure(&self) -> Option<Exposure> {
        if self.may(network::MAINTAIN) != Some(true) {
            return None;
        }
        let policy = self.access.policy.as_deref();
        Some(Exposure::of(policy, self.server_config().value()))
    }

    /// The addresses the server lists.
    #[must_use]
    pub fn server_endpoints(&self) -> Vec<Endpoint> {
        network::endpoints(self.server_config().value())
    }

    /// The addresses of "Reachable at", Tailscale HTTPS apart: it has a row of its own. None
    /// unless others can reach the server.
    #[must_use]
    pub fn network_endpoints(&self) -> Vec<Endpoint> {
        if self.exposure() != Some(Exposure::Open) {
            return Vec::new();
        }
        let mut all = self.server_endpoints();
        all.retain(|one| one.kind != EndpointKind::TailscaleHttps);
        all
    }

    /// Whether "Reachable at" says that the addresses are shown over another way.
    #[must_use]
    pub fn withholds_addresses(&self) -> bool {
        self.exposure() == Some(Exposure::Open) && network::withheld(self.server_config().value())
    }

    /// The one "Reachable at" shows: the chosen one, else the first.
    #[must_use]
    pub fn reachable(&self) -> Option<Endpoint> {
        let all = self.network_endpoints();
        let chosen = self.access.address.as_ref();
        { all.iter() }
            .find(|one| Some(&one.url) == chosen)
            .or_else(|| all.first())
            .cloned()
    }

    #[must_use]
    pub fn addresses_open(&self) -> bool {
        self.access.addresses_open
    }

    /// The address a person or a program gives an agent, with what the page says of it: that of the
    /// machine's Talia Connect tunnel while it is open, else the one this app uses.
    #[must_use]
    pub fn mcp_url(&self) -> Option<(String, String)> {
        if let Some((url, reached)) = self.connect_mcp_url() {
            let said = network::mcp_said_over_connect(&url, reached);
            return Some((url, said));
        }
        let url = network::mcp_url(&self.origin)?;
        let said = network::mcp_said(&url);
        Some((url, said))
    }

    /// The one that works from anywhere, and whether the machine was reached there when it last
    /// looked.
    fn connect_mcp_url(&self) -> Option<(String, Option<bool>)> {
        let url = network::mcp_url(&self.connect_address()?)?;
        Some((url, self.connect_reached()))
    }

    // What a person does.

    pub fn toggle_addresses(&mut self) {
        self.access.addresses_open = !self.access.addresses_open;
    }

    pub fn toggle_permissions(&mut self) {
        self.access.permissions_open = !self.access.permissions_open;
    }

    pub fn toggle_share(&mut self, id: &str) {
        if !self.access.shared.remove(id) {
            self.access.shared.insert(id.to_owned());
        }
    }

    pub fn choose_address(&mut self, address: &str) {
        self.access.address = Some(address.to_owned());
    }

    /// The address of one link. Talia Connect's is chosen for this link only.
    pub fn choose_link_address(&mut self, id: &str, address: &str) {
        if self.link_connect_address(id).as_deref() == Some(address) {
            self.access.from_anywhere.insert(id.to_owned());
        } else {
            self.access.from_anywhere.remove(id);
            self.choose_address(address);
        }
    }

    fn note_copied(&mut self, what: &str, now: Millis) {
        self.access.copied = Some((what.to_owned(), now + COPIED_FOR));
    }

    pub fn new_pairing_link(&mut self) {
        let Some(allowed) = &self.access.allowed else {
            return;
        };
        let scopes = Preset::Standard.scopes(allowed);
        let number = self.next_access();
        self.access.dialog = Some(Dialog {
            label: TextEdit::new(""),
            scopes,
            customize: false,
            creating: false,
            number,
        });
    }

    pub fn close_pairing_dialog(&mut self) {
        self.access.dialog = None;
    }

    pub fn choose_preset(&mut self, preset: Preset) {
        let Some(allowed) = &self.access.allowed else {
            return;
        };
        if let Some(dialog) = &mut self.access.dialog
            && !dialog.creating
        {
            dialog.scopes = preset.scopes(allowed);
        }
    }

    pub fn toggle_customize(&mut self) {
        if let Some(dialog) = &mut self.access.dialog {
            dialog.customize = !dialog.customize;
        }
    }

    pub fn toggle_pairing_scope(&mut self, scope: &'static str) {
        if let Some(dialog) = &mut self.access.dialog
            && !dialog.creating
        {
            let on = !dialog.scopes.contains(&scope);
            access::toggle(&mut dialog.scopes, scope, on);
        }
    }

    pub fn create_pairing_link(&mut self) {
        let Some(allowed) = &self.access.allowed else {
            return;
        };
        let can = access::delegatable(allowed);
        let Some(dialog) = &mut self.access.dialog else {
            return;
        };
        let scopes: Vec<_> = { dialog.scopes.iter() }
            .copied()
            .filter(|scope| can.contains(scope))
            .collect();
        if dialog.creating || scopes.is_empty() || !can.contains(&access::WRITE) {
            return;
        }
        dialog.creating = true;
        let label = dialog.label.text.trim();
        let label = (!label.is_empty()).then(|| label.to_owned());
        let pending = Pending::Create {
            dialog: dialog.number,
            label: label.clone(),
            scopes: scopes.iter().map(|one| (*one).to_owned()).collect(),
        };
        self.access.problem = None;
        self.ask_access(Ask::Link { label, scopes }, pending);
    }

    pub fn revoke_link(&mut self, id: &str) {
        if self.access.revoking.insert(id.to_owned()) {
            self.access.problem = None;
            let ask = Ask::RevokeLink { id: id.to_owned() };
            self.ask_access(ask, Pending::RevokeLink(id.to_owned()));
        }
    }

    /// Asks before a device loses its access. `now` is that of the row that was pressed, so that
    /// both say the same.
    pub fn ask_revoke(&mut self, session_id: &str, now: Millis) {
        let device = { self.devices().into_iter().flatten() }
            .find(|one| one.session_id == session_id && !one.current);
        let Some(device) = device else { return };
        let facts = [device.last_seen(now), paired(device, now)];
        let facts = device.details.iter().cloned().chain(facts);
        let confirm = Confirm::Device {
            session_id: session_id.to_owned(),
            name: device.name.clone(),
            facts: facts.collect::<Vec<_>>().join(" \u{b7} "),
            through_connect: device.through_connect,
        };
        self.ask_before(confirm);
    }

    pub fn ask_revoke_others(&mut self) {
        self.ask_before(Confirm::Others);
    }

    /// Asks before a device of Talia Connect is no longer trusted.
    pub fn ask_revoke_trusted(&mut self, key: &str, now: Millis) {
        let mut trusted = self.trusted_devices().unwrap_or_default().iter();
        let Some(device) = trusted.find(|one| one.key == key) else {
            return;
        };
        let confirm = Confirm::Trusted {
            key: device.key.clone(),
            name: device.client.name().to_owned(),
            facts: trusted_facts(device, now),
        };
        self.ask_before(confirm);
    }

    fn ask_before(&mut self, confirm: Confirm) {
        // One that is being acted on is not replaced.
        if self.access.securing {
            return;
        }
        self.access.leave_approval = false;
        self.access.unsecured = None;
        self.access.confirm = Some(confirm);
    }

    /// Lets a device in that waits, or turns it away: the one the pressed row was drawn for, while
    /// the list still has it with the code that stood there.
    pub fn answer_waiting_device(&mut self, id: &str, code: &str, yes: bool) {
        let mut waits = self.waiting_devices().into_iter();
        let there = self.access.fresh && waits.any(|one| one.id == id && one.code == code);
        self.answer_request(id, there, yes);
    }

    pub fn answer_access_question(&mut self, yes: bool) {
        if self.access.securing || yes && self.revoke_waits() {
            return;
        }
        if yes && matches!(self.after_revoking(), Some(After::Returns { require, .. }) if require) {
            return self.secure_and_revoke();
        }
        if let Some(confirm) = self.access.confirm.take()
            && yes
        {
            self.revoke_confirmed(confirm);
        }
    }

    /// Turns approval on, and only then revokes: otherwise the device would be back at once.
    fn secure_and_revoke(&mut self) {
        let Some(confirm) = self.access.confirm.clone() else {
            return;
        };
        self.access.securing = true;
        self.access.unsecured = None;
        self.save_approval(true, move |main, failed| {
            // The page may have been closed since, and the question with it.
            let asked = std::mem::take(&mut main.access.securing);
            match failed {
                None => {
                    if asked {
                        main.access.confirm = None;
                    }
                    main.revoke_confirmed(confirm);
                }
                Some(why) if asked => main.access.unsecured = Some(why),
                Some(why) => {
                    let notice = Notice::error("Nothing was revoked").text(why);
                    main.notify(notice);
                }
            }
        });
    }

    fn revoke_confirmed(&mut self, confirm: Confirm) {
        self.access.problem = None;
        match confirm {
            Confirm::Device { session_id, .. } => {
                if self.access.revoking.insert(session_id.clone()) {
                    let ask = Ask::RevokeClient {
                        session_id: session_id.clone(),
                    };
                    self.ask_access(ask, Pending::RevokeDevice(session_id));
                }
            }
            Confirm::Trusted { key, .. } => self.revoke_trusted(key),
            Confirm::Others => {
                if !self.access.revoking_others {
                    self.access.revoking_others = true;
                    self.ask_access(Ask::RevokeOthers, Pending::RevokeOthers);
                }
            }
        }
    }

    // Time.

    /// Forgets the codes whose time is over, and all of them when the server refuses this app.
    /// True when there is something new to draw.
    pub(super) fn access_tick(&mut self, now: Millis) -> bool {
        self.access.now = now;
        let refused = self.access_refused();
        let access = &mut self.access;
        let had = access.codes.len();
        let mut changed = false;
        if refused {
            changed = access.dialog.take().is_some() | access.confirm.take().is_some();
            access.securing = false;
            changed |= access.wizard.take().is_some();
            access.codes.clear();
            access.shared.clear();
            access.made.clear();
        }
        access.codes.retain(|id, _| {
            let holds = access.until.get(id).is_some_and(|until| *until > now);
            if !holds {
                access.shared.remove(id);
                access.made.retain(|one| one.id != *id);
            }
            holds
        });
        let done = matches!(access.copied, Some((_, until)) if until <= now);
        if done {
            access.copied = None;
        }
        let had = had != access.codes.len();
        self.code_tick(now) || changed || done || had
    }

    /// When the page changes by itself: a link's time runs down, a device was seen longer ago.
    pub(super) fn access_changes_at(&self, now: Millis) -> Option<Millis> {
        self.access.following?;
        let second = now - now.rem_euclid(1_000) + 1_000;
        let links = self.open_links().filter(|links| !links.is_empty());
        let seen = { self.devices().into_iter().flatten() }
            .filter(|device| !device.live())
            .filter_map(|device| device.last_connected)
            .map(|then| {
                let past = (now - then).max(0);
                let unit = if past < 60_000 { 1_000 } else { 60_000 };
                now + unit - past % unit
            })
            .min();
        let copied = self.access.copied.as_ref().map(|(_, until)| *until);
        let code = self.code_runs().then_some(second);
        { links.map(|_| second).into_iter() }
            .chain(code)
            .chain(seen)
            .chain(copied)
            .min()
    }

    /// The address the app reaches its server at, for pictures.
    pub(crate) fn show_origin(&mut self, origin: &str) {
        origin.clone_into(&mut self.origin);
    }
}

/// "Paired yesterday at 3:04 PM".
pub(crate) fn paired(device: &Device, now: Millis) -> String {
    format!("Paired {}", time::clock(device.issued, now))
}

/// The code of a device of Talia Connect, and since when it is trusted.
pub(crate) fn trusted_since(device: &Trusted, now: Millis) -> String {
    let since = format!("Trusted since {}", time::clock(device.approved, now));
    if device.code.is_empty() {
        since
    } else {
        format!("{} \u{b7} {since}", device.code)
    }
}

fn trusted_facts(device: &Trusted, now: Millis) -> String {
    format!(
        "{} \u{b7} {}",
        device.client.line(),
        trusted_since(device, now)
    )
}

/// The words of a failure: those of an answer that did not come, else the web app's.
pub(super) fn said(refusal: Refusal, fallback: &str) -> String {
    let words = refusal_words(&refusal);
    if words.is_empty() {
        fallback.to_owned()
    } else {
        words
    }
}
