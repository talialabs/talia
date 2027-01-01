//! Machines that ask to join the person's Talia Connect account: somebody ran `talia connect --for`
//! with its address there. A message tells of one, its "Review" opens the question, and all of them
//! stand on the account's page. As the web app's `HostRequests.tsx` and `managedRelayState.ts`.
//!
//! Anybody who knows the address can ask, under any name. What must not happen is that a machine gets
//! in that the person did not compare. So nothing opens or answers by itself, a press carries the
//! request it was drawn for and counts only while the list has that one with that key and code, and
//! what has only just come or moved takes no press.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use rune::{Tx, WakeKey};
use serde_json::json;
use talia_native_client::connect::requests::{MUTES, OFTEN, TITLE};
use talia_native_client::connect::{
    Decision, HostNotice, HostRequest, HostRequests, Kind, Noticed, Refusal, SignIn,
};
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main, Screen};
use crate::keys::settled;

const WAKE: WakeKey = WakeKey::new(291);
/// Said when nothing is known of what became of a yes.
const MAYBE_ADDED: &str = "The machine may have been added";
const MAYBE_ADDED_MORE: &str = " The list of your account shows whether it was.";

/// Under which the web app keeps until when nothing is said, by the account.
fn mute_key(user: &str) -> String {
    format!("t3code:host-request-mute-until:{user}")
}

/// Of one server's screen: the message about a machine that asks.
#[derive(Default)]
pub struct Message {
    tells: Option<u64>,
    /// The person has pressed it, or has closed it.
    left: Option<bool>,
}

/// The message and where it stands.
struct Told {
    server: String,
    notice: u64,
    request: HostRequest,
}

struct Answered {
    /// The sign-in it was given under.
    of: Option<String>,
    request: HostRequest,
    decision: Decision,
    done: Result<(), Refusal>,
}

#[derive(Default)]
pub struct State {
    /// The sign-in that this is of.
    of: Option<String>,
    /// Where it is kept until when nothing is said.
    kept_in: Option<String>,
    pub(crate) noticed: Noticed,
    /// As of the last look.
    pub(crate) list: Arc<HostRequests>,
    asked_at: Option<Millis>,
    /// They stood on the window at the last look.
    page: bool,
    told: Option<Told>,
    /// The one that is being let in or turned away.
    answering: Option<HostRequest>,
    answers: Option<(Sender<Answered>, Receiver<Answered>)>,
    /// When the question came up, by the window's clock.
    opened: Option<f64>,
    /// What can be pressed on the page, and what is around it.
    stands: Vec<String>,
    /// When that changed last, by the window's clock.
    changed: f64,
    /// Some stood on the first screen when that was last drawn.
    drawn: Cell<bool>,
}

impl Main {
    /// The person closed or pressed a message.
    pub(super) fn join_notice_left(&mut self, id: u64, pressed: bool) {
        if self.joins.tells == Some(id) {
            self.joins.left = Some(pressed);
        }
    }
}

impl App {
    /// After the servers were heard, and before the messages are drawn.
    pub(super) fn tend_host_requests(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let mut changed = self.follow_requests_sign_in(now);
        changed |= self.hear_request_answers(now);
        changed |= self.hear_join_message(now);
        if let Some(account) = self.connect_account() {
            let list = account.host_requests();
            changed |= *list != *self.connect_requests.list;
            self.connect_requests.list = list;
        }
        let tells = self.connect_requests.of.is_some() && self.alerts().join_requests;
        // While an answer is on its way all stays as it is.
        if self.connect_requests.answering.is_none() {
            changed |= self.tell_of_requests(tells, now);
        }
        self.ask_for_requests(tells, now, tx);
        changed | self.note_which_requests(tx)
    }

    /// For a picture, which has no account: these ask, and the question about `review` is open.
    pub(crate) fn show_requests(&mut self, all: Vec<HostRequest>, review: Option<usize>) {
        let now = self.time();
        self.follow_requests_sign_in(now);
        let state = &mut self.connect_requests;
        state.noticed.review = review.and_then(|at| all.get(at).cloned());
        state.list = Arc::new(HostRequests { all, problem: None });
    }

    fn follow_requests_sign_in(&mut self, now: Millis) -> bool {
        let (of, user) = match self.connect_sign_in() {
            Some(SignIn::In { id, user, .. }) => (Some(id.clone()), user.clone()),
            _ => (None, None),
        };
        if self.connect_requests.of == of {
            return false;
        }
        self.told_of_no_request();
        let kept_in = { user.or_else(|| of.clone()) }.map(|user| mute_key(&user));
        let kept = kept_in.as_ref().map(|key| self.store.device().value(key));
        #[expect(clippy::cast_possible_truncation, reason = "a time in milliseconds")]
        let until = kept.and_then(|kept| kept.as_f64()).unwrap_or_default() as Millis;
        let state = &mut self.connect_requests;
        *state = State {
            of,
            kept_in,
            noticed: Noticed {
                // Not longer than one can be silenced: the clock was set back since.
                muted_until: until.min(now + MUTES),
                ..Noticed::default()
            },
            // A scene has said it before.
            list: Arc::clone(&state.list),
            answering: state.answering.take(),
            answers: state.answers.take(),
            drawn: state.drawn.clone(),
            ..State::default()
        };
        true
    }

    /// What there is to say, and the question while its request is still there.
    fn tell_of_requests(&mut self, tells: bool, now: Millis) -> bool {
        let state = &mut self.connect_requests;
        let notice = state.noticed.notice(&state.list.all, now);
        let (reviews, new) = match notice.filter(|_| tells) {
            Some(HostNotice::Review(_)) => (true, None),
            Some(HostNotice::Tells(request)) => (false, Some(request.clone())),
            None => (false, None),
        };
        // Its request is gone. It does not open again by itself if that comes back.
        let closed = state.noticed.review.take_if(|_| !reviews).is_some();
        let told = match new {
            Some(request) => self.told_of_request(request),
            None => self.told_of_no_request(),
        };
        closed | told
    }

    fn told_of_request(&mut self, request: HostRequest) -> bool {
        let told = self.connect_requests.told.as_ref();
        if told.is_some_and(|told| told.request.is(&request) && told.request.host == request.host) {
            return false;
        }
        let notice = Notice::info(TITLE)
            .text(format!("Reported name \u{b7} {}", request.host))
            .stays()
            .naming_servers()
            .said_again()
            // What it does is done where all servers are ([`App::hear_join_message`]).
            .action("Review", |_| {});
        if let Some(mut told) = self.connect_requests.told.take()
            && let Some(main) = self.server_mut(&told.server)
        {
            main.replace_notice(told.notice, notice);
            told.request = request;
            self.connect_requests.told = Some(told);
            return true;
        }
        let server = self.shown_server().to_owned();
        let Some(main) = self.main_mut() else {
            return false;
        };
        let notice = main.notify(notice);
        main.joins = Message {
            tells: Some(notice),
            left: None,
        };
        self.connect_requests.told = Some(Told {
            server,
            notice,
            request,
        });
        true
    }

    fn told_of_no_request(&mut self) -> bool {
        let Some(told) = self.connect_requests.told.take() else {
            return false;
        };
        if let Some(main) = self.server_mut(&told.server) {
            main.dismiss_notice(told.notice);
            main.joins = Message::default();
        }
        true
    }

    /// Whether the message still stands, and if not, what the person did with it. One that went with
    /// its server's screen is said again.
    fn hear_join_message(&mut self, now: Millis) -> bool {
        let Some(told) = self.connect_requests.told.take() else {
            return false;
        };
        let Some(main) = self.server_mut(&told.server) else {
            return false;
        };
        if main.joins.tells != Some(told.notice) {
            return false;
        }
        if main.has_notice(told.notice) {
            self.connect_requests.told = Some(told);
            return false;
        }
        match std::mem::take(&mut main.joins).left {
            Some(true) => {
                self.connect_requests.opened = None;
                self.connect_requests.noticed.review = Some(told.request);
            }
            Some(false) => self.mute_requests(now),
            None => return false,
        }
        true
    }

    /// Nothing is said of a machine that asks for a day.
    fn mute_requests(&mut self, now: Millis) {
        let until = now + MUTES;
        self.connect_requests.noticed.muted_until = until;
        if let Some(key) = &self.connect_requests.kept_in {
            // One that cannot be kept is told of again after the next start.
            let _ = self.store.change_device(key, |_| json!(until));
        }
    }

    /// Whether the machines that ask stand on the window: on the account's page, and on the first
    /// screen, where there is no message over a server's screen.
    fn requests_shown(&self) -> bool {
        match &self.screen {
            Screen::Main(main) => main.settings_page() == Some(Page::Connect),
            Screen::Pairing(_) => true,
        }
    }

    fn ask_for_requests(&mut self, tells: bool, now: Millis, tx: &mut Tx) {
        let page = self.connect_requests.of.is_some() && self.requests_shown();
        let state = &mut self.connect_requests;
        let opened = !std::mem::replace(&mut state.page, page) && page;
        if !(page || tells) || !tx.window_visible() {
            return;
        }
        let pause = if page {
            OFTEN
        } else {
            let notice = state.noticed.notice(&state.list.all, now);
            state.noticed.pause(notice.as_ref(), now)
        };
        // Not of a time to come: the clock was set back since.
        let last = state.asked_at.filter(|at| *at <= now && !opened);
        let due = match last.map(|at| at + pause).filter(|due| *due > now) {
            Some(due) => due,
            None => {
                state.asked_at = Some(now);
                self.ask_host_requests();
                now + pause
            }
        };
        tx.wake_at_unix_key(WAKE, due);
    }

    /// Those that ask, as of the last look.
    #[must_use]
    pub fn host_requests(&self) -> &HostRequests {
        &self.connect_requests.list
    }

    /// Whether some stand on the first screen, which is being drawn, or have just gone from it.
    pub(crate) fn requests_stood(&self) -> bool {
        let state = &self.connect_requests;
        let stand = !state.list.all.is_empty() || state.list.problem.is_some();
        state.drawn.replace(stand) || stand
    }

    pub fn ask_host_requests(&self) {
        if let Some(account) = self.connect_account() {
            account.ask_host_requests();
        }
    }

    /// Notes when what can be pressed on the page changed, or something that moves it.
    fn note_which_requests(&mut self, tx: &Tx) -> bool {
        let asks_out = self.connect.signing_out.is_some();
        let state = &mut self.connect_requests;
        let mut stands: Vec<String> = Vec::new();
        if state.page {
            let rows = { state.list.all.iter() }
                .map(|one| format!("{} {:?} {}", one.id, one.code, one.waits));
            stands.extend(rows);
            stands.push(format!("{} {asks_out}", state.list.problem.is_some()));
        }
        let moved = state.stands != stands;
        if moved {
            state.stands = stands;
            state.changed = tx.clock();
        }
        moved
    }

    /// Whether a press on a row of the page counts.
    pub(crate) fn takes_request_presses(&self, tx: &Tx) -> bool {
        let (clock, double) = (tx.clock(), tx.double_click_interval());
        settled(self.connect_requests.changed, clock, double)
    }

    /// The question is on the window.
    pub(crate) fn request_question_opened(&mut self, clock: f64) {
        self.connect_requests.opened = Some(clock);
    }

    /// Whether the question has stood for longer than a press takes.
    pub(crate) fn takes_request_answer(&self, tx: &Tx) -> bool {
        let (clock, double) = (tx.clock(), tx.double_click_interval());
        let opened = self.connect_requests.opened;
        opened.is_some_and(|opened| settled(opened, clock, double))
    }

    pub(crate) fn answers_a_request(&self) -> bool {
        self.connect_requests.answering.is_some()
    }

    /// For a picture: the answer to the shown question is on its way.
    pub(crate) fn show_answering(&mut self) {
        let shown = self.connect_requests.noticed.review.clone();
        self.connect_requests.answering = shown;
    }

    /// "Not now", and Escape.
    pub(crate) fn leave_request_question(&mut self) {
        if !self.answers_a_request() {
            let now = self.time();
            self.connect_requests.noticed.review = None;
            self.mute_requests(now);
        }
    }

    /// Lets a machine in, or turns it away: `request` as it was drawn where it was pressed.
    pub fn answer_host_request(&mut self, request: &HostRequest, decision: Decision) {
        let state = &mut self.connect_requests;
        let there = { state.list.all.iter() }.any(|one| {
            let same = one.is(request) && one.code == request.code;
            same && (decision == Decision::Reject || one.waits && one.code.is_some())
        });
        if state.answering.is_some() || !there {
            return;
        }
        let what = match decision {
            Decision::Approve => "let in",
            Decision::Reject => "turn away",
        };
        let Some(account) = self.ask_account(what).cloned() else {
            return;
        };
        let state = &mut self.connect_requests;
        state.answering = Some(request.clone());
        let (tell, _) = state.answers.get_or_insert_with(channel);
        let (tell, of, request) = (tell.clone(), state.of.clone(), request.clone());
        account.decide_then(request.clone(), decision, move |done| {
            let _ = tell.send(Answered {
                of,
                request,
                decision,
                done,
            });
        });
    }

    fn hear_request_answers(&mut self, now: Millis) -> bool {
        let answers = self.connect_requests.answers.as_ref();
        let Some(answered) = answers.and_then(|(_, hears)| hears.try_recv().ok()) else {
            return false;
        };
        let state = &mut self.connect_requests;
        state.answering = None;
        // It is of somebody who is not signed in here any more.
        if state.of != answered.of {
            return true;
        }
        state.asked_at = Some(now);
        let request = &answered.request;
        match (answered.done, answered.decision) {
            (Ok(()), decision) => {
                state.noticed.review.take_if(|one| one.is(request));
                if decision == Decision::Approve {
                    state.noticed.approval = Some((request.id.clone(), now));
                } else {
                    self.mute_requests(now);
                }
            }
            (Err(refusal), decision) => {
                // Unlike upstream, which says that it could not: only the answer may have been lost.
                let unknown = refusal.kind() == Kind::Later;
                let (title, more) = match decision {
                    Decision::Approve if unknown => (MAYBE_ADDED, MAYBE_ADDED_MORE),
                    Decision::Approve => ("Could not add machine", ""),
                    Decision::Reject => ("Could not reject machine", ""),
                };
                let why = format!("{}{more}", refusal.short());
                match self.main_mut() {
                    Some(main) => {
                        main.notify(Notice::error(title).text(why));
                    }
                    None => self.say(format!("{title}: {why}")),
                }
            }
        }
        true
    }
}
