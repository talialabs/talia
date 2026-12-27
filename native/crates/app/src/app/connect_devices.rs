//! Devices that come in through Talia Connect: every connected server that this app may manage is
//! watched, whatever the window shows. One that waits is asked about in a message with Approve and
//! Deny, one that came in without being asked about is told of once. As the web app's
//! `ConnectDeviceApprovalCoordinator.tsx`.
//!
//! What must not happen is that the wrong device is let in. A press carries the request it was drawn
//! for and the code that stood there, and counts only while the server's list, heard over a
//! connection that has held since, still has both. And after a request came, went or moved, presses
//! on Approve and Deny do nothing for a moment: one that was under way was meant for what stood
//! there before.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::access::{self, Access, Ask, Reply};
use talia_native_client::connect_devices::{
    self, REQUIRE_APPROVAL, Request, SEEN_THROUGH, Trusted,
};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::{Call, Follow, News, Refusal, STALLED, settings};

use super::access::said;
use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};
use crate::keys::settled;
use crate::notices_view;

const WAKE: WakeKey = WakeKey::new(273);
/// After what could not be asked is asked again over the same connection.
const AGAIN: Millis = 10_000;

/// What an answer is for.
enum Answer {
    Approve(String),
    Deny(String),
    Revoke(String),
    /// The key of an app that was signed out from another device: nobody pressed anything here.
    End(String),
}

impl Answer {
    /// The request or the device.
    fn of(&self) -> &str {
        match self {
            Self::Approve(id) | Self::Deny(id) | Self::Revoke(id) | Self::End(id) => id,
        }
    }

    fn failed(&self) -> &'static str {
        match self {
            Self::Approve(_) => "Could not approve the device",
            Self::Deny(_) => "Could not deny the device",
            Self::Revoke(_) | Self::End(_) => "Could not revoke the device",
        }
    }
}

/// The message about a device that waits.
struct Asks {
    notice: u64,
    code: String,
    line: String,
}

/// Of one server.
#[derive(Default)]
pub struct State {
    /// The stream's number, while this session may see and change who has access.
    following: Option<u64>,
    list: Access,
    /// The list was heard over the connection there is now.
    fresh: bool,
    /// When what could not be asked is asked again.
    again: Option<Millis>,
    now: Millis,
    /// When each request is over, by this app's clock: from when it was heard of, as with links.
    until: HashMap<String, Millis>,
    asks: HashMap<String, Asks>,
    /// The requests whose message the person closed: not asked about again, but on the page.
    closed: HashSet<String>,
    /// Those that were answered here and may still be in the list.
    answered: HashSet<String>,
    pending: HashMap<u64, Answer>,
    /// The keys of signed-out apps that this server was told to forget, and whether it has.
    ended: HashMap<String, bool>,
    /// A change of the setting that is on its way.
    saving: Option<bool>,
    /// The last change was not confirmed: how the setting stands is not known.
    unsure: bool,
    /// The message here that tells of new devices, of whichever servers.
    tells: Option<u64>,
    /// The person has read it.
    read: bool,
    /// The settings of this server are asked for.
    review: Option<String>,
    /// When what can be approved changed on the window last, by the window's clock.
    changed: f64,
}

/// The message that tells of new devices, and where it stands.
struct Told {
    server: String,
    notice: u64,
    words: (String, String),
    seen: Vec<(String, Millis)>,
}

/// Of all servers together.
#[derive(Default)]
pub struct Devices {
    told: Option<Told>,
    /// Up to when each server's devices were seen, for a computer that keeps nothing.
    seen: HashMap<String, Millis>,
    /// What can be approved on the window, and what stands around it.
    stands: Vec<String>,
    /// When that changed last, by the window's clock.
    changed: f64,
}

impl Main {
    /// Over every new connection: what this session may do can be another.
    pub(super) fn check_connect_devices(&mut self) {
        self.connect_devices.again = None;
        self.connect_devices.ended.retain(|_, done| *done);
        self.with_session(|main, session| match session {
            Some(session) => {
                main.watch_connect_devices(connect_devices::may_manage(&session));
            }
            None => main.connect_devices.again = Some(main.connect_devices.now + AGAIN),
        });
    }

    /// The time, before anything of this look is heard: a request holds from then.
    pub(super) fn connect_devices_time(&mut self, now: Millis) {
        self.connect_devices.now = now;
    }

    fn watch_connect_devices(&mut self, may: bool) {
        if may == self.connect_devices.following.is_some() {
            return;
        }
        if let Some(number) = self.connect_devices.following.take() {
            self.unfollow(number);
            self.connect_devices.fresh = false;
            self.connect_devices.list = Access::default();
            return;
        }
        let follow = Follow::retrying(access::SUBSCRIBE, json!({}));
        let number = self.follow(follow, |main, news| match news {
            News::Again => main.connect_devices.fresh = false,
            News::Values(events) => {
                for event in &events {
                    main.connect_event(event);
                }
            }
            News::Ended(why) => {
                let devices = &mut main.connect_devices;
                devices.fresh = false;
                if why.is_none_or(|why| why.tag != STALLED) {
                    devices.following = None;
                    devices.again = Some(devices.now + AGAIN);
                }
            }
        });
        self.connect_devices.following = Some(number);
    }

    /// One event of the stream.
    fn connect_event(&mut self, event: &Value) {
        let devices = &mut self.connect_devices;
        let trusts = |list: &Access, key: &str| {
            let mut trusted = list.trusted.iter().flatten();
            trusted.any(|one| one.key == key)
        };
        let ended = devices.ended.keys();
        let away: Vec<_> = { ended.filter(|key| !trusts(&devices.list, key)) }
            .cloned()
            .collect();
        devices.list.apply(event);
        // One that came in once more, with what it had begun before it was signed out.
        for key in away.iter().filter(|key| trusts(&devices.list, key)) {
            devices.ended.remove(key);
        }
        devices.fresh |= event["type"] == "snapshot";
        for one in &devices.list.requests {
            let until = devices.until.entry(one.id.clone());
            until.or_insert(devices.now + lifetime(one));
        }
        let waits = |id: &String| devices.list.requests.iter().any(|one| one.id == *id);
        devices.until.retain(|id, _| waits(id));
        devices.closed.retain(waits);
        devices.answered.retain(waits);
    }

    /// The number of the stream with which this server is watched, for scenes and tests.
    #[must_use]
    pub fn watches_devices(&self) -> Option<u64> {
        self.connect_devices.following
    }

    /// The connection is away: what the lists say may no longer hold.
    pub(super) fn connect_devices_lost(&mut self) {
        self.connect_devices.fresh = false;
        self.access_is_stale();
    }

    /// Whether a new device waits to be let in, as the server last said. None for a server that
    /// does not know the setting.
    #[must_use]
    pub fn approval_required(&self) -> Option<bool> {
        self.server_config().settings()[REQUIRE_APPROVAL].as_bool()
    }

    pub(crate) fn approval_saving(&self) -> Option<bool> {
        self.connect_devices.saving
    }

    pub(crate) fn approval_unsure(&self) -> bool {
        self.connect_devices.unsure
    }

    /// The server has said its settings.
    pub(super) fn approval_heard(&mut self) {
        self.connect_devices.unsure = false;
    }

    /// The switch "Require approval for new devices".
    pub(crate) fn set_approval(&mut self, on: bool) {
        if self.connect_devices.saving.is_none() {
            self.clear_settings_problem();
            self.save_approval(on, |main, failed| {
                if let Some(why) = failed {
                    main.settings_failed(why);
                }
            });
        }
    }

    /// Saves the setting. `then` hears why it was not, if so.
    pub(super) fn save_approval(
        &mut self,
        on: bool,
        then: impl FnOnce(&mut Self, Option<String>) + 'static,
    ) {
        self.connect_devices.saving = Some(on);
        let payload = settings::patch(REQUIRE_APPROVAL, json!(on));
        self.call(Call::change(settings::UPDATE, payload), |main, answer| {
            main.connect_devices.saving = None;
            let failed = match answer {
                Ok(settings) => {
                    main.connect_devices.unsure = false;
                    main.settings_saved(settings);
                    None
                }
                Err(refusal) => {
                    main.connect_devices.unsure = true;
                    Some(said(refusal, "The setting was not saved."))
                }
            };
            then(main, failed);
        });
    }

    /// Whether an answer about this request or device is under way.
    #[must_use]
    pub fn connect_busy(&self, id: &str) -> bool {
        let mut pending = self.connect_devices.pending.values();
        pending.any(|one| one.of() == id)
    }

    /// Whether a request was answered here and is only still in the list.
    pub(super) fn connect_answered(&self, id: &str) -> bool {
        self.connect_devices.answered.contains(id)
    }

    /// Whether a press on what lets a device in counts: what can be approved, and what stands
    /// around it, has been there for longer than a press takes.
    pub(crate) fn approves(&self, tx: &Tx) -> bool {
        let (clock, double) = (tx.clock(), tx.double_click_interval());
        settled(self.connect_devices.changed, clock, double)
    }

    /// Lets a device in, or turns it away. `list` is where the button stood, which must have this
    /// request with the code that was read there.
    pub(super) fn answer_request(&mut self, id: &str, there: bool, yes: bool) {
        if self.connect_busy(id) || self.connect_answered(id) {
            return;
        }
        if !there {
            self.waits_no_longer();
            return;
        }
        let id = id.to_owned();
        if yes {
            let ask = Ask::ApproveDevice { link: id.clone() };
            self.ask_connect(ask, Answer::Approve(id));
        } else {
            let ask = Ask::RevokeLink { id: id.clone() };
            self.ask_connect(ask, Answer::Deny(id));
        }
    }

    pub(super) fn revoke_trusted(&mut self, key: String) {
        if !self.connect_busy(&key) {
            let ask = Ask::RevokeTrusted { key: key.clone() };
            self.ask_connect(ask, Answer::Revoke(key));
        }
    }

    /// Has this server forget the apps that were signed out from another device: their sessions here
    /// would go on, since the server asks nobody. Only with the right to change who has access that
    /// this session has already. A device that was paired by a link is not in the list, so each key
    /// is told, once.
    fn end_signed_out(&mut self, keys: &[String]) {
        let devices = &self.connect_devices;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let may = connected && devices.fresh && devices.following.is_some();
        if !may || devices.list.trusted.is_none() {
            return;
        }
        for key in keys {
            if !self.connect_busy(key) && !self.connect_devices.ended.contains_key(key) {
                self.connect_devices.ended.insert(key.clone(), false);
                let ask = Ask::RevokeTrusted { key: key.clone() };
                self.ask_connect(ask, Answer::End(key.clone()));
            }
        }
    }

    fn ask_connect(&mut self, ask: Ask, answer: Answer) {
        let number = self.next_access();
        self.connect_devices.pending.insert(number, answer);
        self.act(talia_native_client::Action::Access { number, ask });
    }

    /// The words of the web app on a phone; the web app in a browser says nothing.
    fn waits_no_longer(&mut self) {
        let notice = Notice::info("Request no longer waiting");
        self.notify(notice.text("It expired or was answered elsewhere."));
    }

    /// False when the answer is not one of these.
    pub(super) fn connect_devices_answered(
        &mut self,
        number: u64,
        answer: &Result<Reply, Refusal>,
    ) -> bool {
        let Some(of) = self.connect_devices.pending.remove(&number) else {
            return false;
        };
        match (&of, answer) {
            // One that was not told is told over the next connection.
            (Answer::End(key), answer) => {
                if let Some(done) = self.connect_devices.ended.get_mut(key) {
                    *done = answer.is_ok();
                }
            }
            // It is offered again, by the message and on the page.
            (_, Err(refusal)) => {
                let why = said(refusal.clone(), "An error occurred.");
                self.notify(Notice::error(of.failed()).text(why));
            }
            (Answer::Approve(id) | Answer::Deny(id), Ok(reply)) => {
                self.connect_devices.answered.insert(id.clone());
                if matches!(reply, Reply::Approved(false) | Reply::Revoked(false)) {
                    self.waits_no_longer();
                }
            }
            (Answer::Revoke(_), Ok(_)) => {}
        }
        true
    }

    /// The person closed or pressed a message.
    pub(super) fn connect_notice_left(&mut self, id: u64, pressed: bool) {
        let devices = &mut self.connect_devices;
        devices.read |= devices.tells == Some(id);
        if !pressed {
            let of = devices.asks.iter().find(|(_, one)| one.notice == id);
            devices
                .closed
                .extend(of.map(|(request, _)| request.clone()));
        }
    }

    /// Whether this message lets a device in and what is around it has only just changed.
    pub(super) fn connect_notice_moved(&self, id: u64, tx: &Tx) -> bool {
        let mut asks = self.connect_devices.asks.values();
        asks.any(|one| one.notice == id) && !self.approves(tx)
    }

    /// The requests there is a message for: not over, not answered, not closed.
    fn asked_about(&self) -> Vec<Request> {
        let devices = &self.connect_devices;
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if !connected || !devices.fresh || self.approval_required() != Some(true) {
            return Vec::new();
        }
        let waits = { devices.list.requests.iter() }.filter(|one| {
            let holds = devices.until.get(&one.id);
            holds.is_some_and(|until| *until > devices.now)
                && !devices.closed.contains(&one.id)
                && !self.connect_answered(&one.id)
                && !self.connect_busy(&one.id)
        });
        waits.cloned().collect()
    }

    /// Whether the list the messages are made from has this request with this code.
    fn asks_for(&self, id: &str, code: &str) -> bool {
        let mut asked = self.asked_about().into_iter();
        asked.any(|one| one.id == id && one.code == code)
    }

    /// The answer of a message, for the request it was drawn for with the code that stood there.
    pub fn answer_asked_device(&mut self, id: &str, code: &str, yes: bool) {
        let there = self.asks_for(id, code);
        self.answer_request(id, there, yes);
    }

    /// Keeps the messages as the list is. `own` is this server.
    fn tend_requests(&mut self, own: &str) -> bool {
        let wanted = self.asked_about();
        let mut asks = std::mem::take(&mut self.connect_devices.asks);
        let mut changed = false;
        asks.retain(|id, one| {
            let still = wanted.iter().any(|request| request.id == *id);
            if !still {
                changed |= self.has_notice(one.notice);
                self.dismiss_notice(one.notice);
            }
            still
        });
        for request in wanted {
            let line = request.client.line();
            let before = asks.get(&request.id);
            let stands = |number| {
                self.notices
                    .stack
                    .entries()
                    .iter()
                    .any(|one| one.id == number)
            };
            let before = before.filter(|one| stands(one.notice));
            if before.is_some_and(|one| one.code == request.code && one.line == line) {
                continue;
            }
            changed = true;
            let notice = self.request_notice(own, &request, &line);
            let notice = match before.map(|one| one.notice) {
                Some(number) => {
                    self.replace_notice(number, notice);
                    number
                }
                None => self.notify(notice),
            };
            let one = Asks {
                notice,
                code: request.code,
                line,
            };
            asks.insert(request.id, one);
        }
        self.connect_devices.asks = asks;
        changed
    }

    fn request_notice(&self, own: &str, request: &Request, line: &str) -> Notice {
        let answer = |yes: bool| {
            let (id, code) = (request.id.clone(), request.code.clone());
            move |main: &mut Self| main.answer_asked_device(&id, &code, yes)
        };
        let own = own.to_owned();
        let title = format!("A device wants to connect to {}", self.environment);
        let code = &request.code;
        Notice::info(title)
            .text(format!("{line}. Approve only if it shows code {code}."))
            .stays()
            .naming_servers()
            .keeping("Review", move |main, _| {
                main.connect_devices.review = Some(own.clone());
            })
            .other("Deny", answer(false))
            .action("Approve", answer(true))
    }

    /// When something of this changes by itself.
    fn connect_changes_at(&self) -> Option<Millis> {
        let devices = &self.connect_devices;
        let over = devices.until.values().copied();
        let over = over.filter(|until| *until > devices.now);
        { over.chain(devices.again) }
            .chain(self.waiting_devices_over_at())
            .min()
    }

    /// The devices that this app has not told of, with up to when they are seen after that. None
    /// for a server that is not watched, or does not know them.
    fn new_devices(&self, seen: Option<Millis>) -> Option<(Vec<Trusted>, Millis)> {
        self.connect_devices.following?;
        if self.access_refused() {
            return None;
        }
        let trusted = self.connect_devices.list.trusted.as_deref()?;
        Some(connect_devices::unseen(trusted, seen))
    }
}

/// How long the server holds a request.
pub(super) fn lifetime(request: &Request) -> Millis {
    /// What it holds when it does not say from when (`CONNECT_APPROVAL_TTL`).
    const USUAL: Millis = 10 * 60_000;
    if request.created > 0 {
        request.expires - request.created
    } else {
        USUAL
    }
}

impl App {
    /// After the servers were heard, shown or not, and before the messages are drawn. True when
    /// there is something new to draw.
    pub(super) fn tend_connect_devices(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let (mut changed, mut due, mut review) = (false, None, None);
        let roster = Arc::clone(&self.connect.roster);
        let ended = roster
            .apps
            .as_ref()
            .map_or(&[][..], |apps| apps.ended.as_slice());
        for server in self.all_servers() {
            let on_window = self.on_window(&server);
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            main.connect_devices.now = now;
            // The page of access can be about a server that is not on the window.
            if !on_window {
                changed |= main.access_tick(now);
            }
            if { main.connect_devices.again }.is_some_and(|at| at <= now) {
                main.check_connect_devices();
            }
            main.end_signed_out(ended);
            changed |= main.tend_requests(&server);
            review = main.connect_devices.review.take().or(review);
            due = due.into_iter().chain(main.connect_changes_at()).min();
        }
        changed |= self.tell_new_devices();
        if let Some(server) = review {
            self.open_settings_of(&server, Page::Access);
            changed = true;
        }
        changed |= self.note_what_stands(tx);
        if let Some(due) = due {
            tx.wake_at_unix_key(WAKE, due);
        }
        changed
    }

    /// One message for every new device, on however many servers it came in. What the person let in
    /// is known, so a server that asks first only moves on.
    fn tell_new_devices(&mut self) -> bool {
        self.hear_told();
        let Some(front) = self.main() else {
            return false;
        };
        let mut seen = connect_devices::seen_through(&front.device().value(SEEN_THROUGH));
        for (server, at) in &self.connect_devices.seen {
            let kept = seen.entry(server.clone()).or_insert(*at);
            *kept = (*kept).max(*at);
        }
        let (mut quiet, mut reached, mut unseen) = (Vec::new(), Vec::new(), Vec::new());
        for server in self.all_servers() {
            let Some(main) = self.server_screen(&server) else {
                continue;
            };
            let before = seen.get(&server).copied();
            let Some((new, newest)) = main.new_devices(before) else {
                continue;
            };
            if new.is_empty() || main.approval_required() == Some(true) {
                if before != Some(newest) {
                    quiet.push((server, newest));
                }
            } else {
                reached.push((server, main.environment.clone(), newest));
                unseen.extend(new);
            }
        }
        if !quiet.is_empty() {
            self.devices_seen(&quiet);
        }
        let Some((first, ..)) = reached.first() else {
            return self.told_no_more();
        };
        let first = first.clone();
        let names: Vec<&str> = reached.iter().map(|(_, name, _)| name.as_str()).collect();
        let title = connect_devices::signed_in_title(&names);
        let devices = connect_devices::merged(&unseen);
        let words = (title, connect_devices::signed_in_words(&devices));
        let seen: Vec<_> = { reached.into_iter() }
            .map(|(server, _, newest)| (server, newest))
            .collect();
        if let Some(told) = &self.connect_devices.told
            && told.words == words
            && told.seen == seen
        {
            return false;
        }
        let notice = Notice::warning(words.0.clone())
            .text(words.1.clone())
            .stays()
            .naming_servers()
            .said_again()
            .action("Review", move |main| {
                main.connect_devices.review = Some(first);
            });
        if let Some(mut told) = self.connect_devices.told.take() {
            if let Some(main) = self.server_mut(&told.server) {
                main.replace_notice(told.notice, notice);
                (told.words, told.seen) = (words, seen);
                self.connect_devices.told = Some(told);
            }
            return true;
        }
        let server = self.shown_server().to_owned();
        if let Some(main) = self.main_mut() {
            let notice = main.notify(notice);
            main.connect_devices.tells = Some(notice);
            main.connect_devices.read = false;
            self.connect_devices.told = Some(Told {
                server,
                notice,
                words,
                seen,
            });
        }
        true
    }

    /// Whether the message still stands, and if not, whether the person read it. One that went with
    /// its server's screen is said again.
    fn hear_told(&mut self) {
        let Some(told) = self.connect_devices.told.take() else {
            return;
        };
        let Some(main) = self.server_mut(&told.server) else {
            return;
        };
        if main.connect_devices.tells != Some(told.notice) {
            return;
        }
        if main.has_notice(told.notice) {
            self.connect_devices.told = Some(told);
            return;
        }
        main.connect_devices.tells = None;
        if std::mem::take(&mut main.connect_devices.read) {
            self.devices_seen(&told.seen);
        }
    }

    /// Nothing is new any more: the device was revoked, or the server asks first now.
    fn told_no_more(&mut self) -> bool {
        let Some(told) = self.connect_devices.told.take() else {
            return false;
        };
        if let Some(main) = self.server_mut(&told.server) {
            main.dismiss_notice(told.notice);
            main.connect_devices.tells = None;
        }
        true
    }

    /// Up to when the devices of these servers were seen.
    pub(crate) fn devices_seen(&mut self, seen: &[(String, Millis)]) {
        for (server, at) in seen {
            let kept = self.connect_devices.seen.entry(server.clone());
            let kept = kept.or_insert(*at);
            *kept = (*kept).max(*at);
        }
        // One that cannot be kept is told of again after the next start.
        let _ = self
            .store
            .change_device(SEEN_THROUGH, |kept| connect_devices::with_seen(kept, seen));
    }

    /// Notes when what can be approved changed on the window, or something above it that moves it.
    fn note_what_stands(&mut self, tx: &Tx) -> bool {
        let mut stands = Vec::new();
        let servers = self.all_servers();
        let mains =
            { servers.iter() }.filter_map(|server| Some((server, self.server_screen(server)?)));
        let mut asks = false;
        for (server, main) in mains {
            asks |= !main.connect_devices.asks.is_empty();
            stands.extend(
                { main.connect_devices.asks.iter() }
                    .map(|(id, one)| format!("asks {server} {} {id} {}", one.notice, one.code)),
            );
            let rows = main.access_rows_that_stand();
            stands.extend(rows.into_iter().map(|row| format!("row {server} {row}")));
        }
        stands.sort_unstable();
        if asks {
            let all = notices_view::standing(self).into_iter();
            stands.extend(all.map(|(server, id)| format!("message {server} {id}")));
        }
        let devices = &mut self.connect_devices;
        let moved = devices.stands != stands;
        if moved {
            devices.stands = stands;
            devices.changed = tx.clock();
        }
        let changed = devices.changed;
        for server in servers {
            if let Some(main) = self.server_mut(&server) {
                main.connect_devices.changed = changed;
            }
        }
        moved
    }
}
