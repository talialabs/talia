//! Machines that ask to join the account: somebody ran `talia connect --for` with its address
//! there. Upstream: `shared/src/hostRequest.ts`, `client-runtime/src/relay/managedRelayState.ts` and
//! `hostRequestNotice.ts`; their own answers are in `tests/upstream/expected/connect_requests.json`.
//!
//! Anybody who knows the address can ask, under any name. So what a person goes by is the code that
//! the machine shows. It is computed here from the machine's key and the request's id, and an approval
//! names that key, so nobody can put another key behind it. Whoever asks cannot choose the code: the
//! service gives the id only once the key is fixed. The service itself could, were it dishonest: about
//! 2^40 ids tried give a key of its own the code that another machine shows.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hyper::Method;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::account::{Account, Inner, lock};
use super::refusal::{Kind, Refusal};
use super::service::path_part;
use crate::connect_devices::claimed;
use crate::time::{Millis, millis};

const LIST: &str = "/v1/client/host-requests";
/// How long the account's machines are asked for after one was let in, or went (`followUpUntil`).
const FOLLOWS: Millis = 120_000;
/// How long nothing is said of machines that ask after a person said "Not now" or "Reject"
/// (`HOST_REQUEST_MUTE_MS`).
pub const MUTES: Millis = 24 * 60 * 60_000;
/// How often is asked while a person is at it, and else (`hostRequestPollMs`).
pub const OFTEN: Millis = 10_000;
const SELDOM: Millis = 60_000;
/// A machine that was let in connects within this.
const CONNECTS: Millis = 3 * 60_000;

/// A machine that asks to join the account. All that is written of it is its own claim, but for
/// where the service saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRequest {
    pub id: String,
    pub environment_id: String,
    public_key: String,
    /// The name of its key, which an approval is for.
    key: String,
    /// What the machine shows too. None when its key is not the one that would be approved.
    pub code: Option<String>,
    pub host: String,
    /// The system, the processor and the version.
    pub runs: String,
    pub seen_from: Option<String>,
    /// Nobody has answered it yet.
    pub waits: bool,
    pub created: Millis,
    pub expires: Millis,
}

/// `RelayHostRequest`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    request_id: String,
    status: String,
    environment_id: String,
    environment_public_key: String,
    host_key_thumbprint: String,
    reported: Reported,
    #[serde(default)]
    observed: Option<Observed>,
    created_at: String,
    expires_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reported {
    host_name: String,
    platform: String,
    arch: String,
    version: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Observed {
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    city: Option<String>,
    #[serde(default)]
    as_organization: Option<String>,
}

#[derive(Deserialize)]
struct All {
    requests: Vec<Said>,
}

/// The name of a machine's key (`hostKeyThumbprint`). None when it cannot be read.
fn thumbprint(pem: &str) -> Option<String> {
    let body = pem.replace("\\n", "\n");
    let body = body.replace("-----BEGIN PUBLIC KEY-----", "");
    let body = body.replace("-----END PUBLIC KEY-----", "");
    let body: String = body.split_whitespace().collect();
    let der = STANDARD.decode(body).ok().filter(|der| !der.is_empty())?;
    Some(URL_SAFE_NO_PAD.encode(Sha256::digest(der)))
}

/// What the machine shows for this request (`hostRequestCode`).
fn code_of(id: &str, key: &str) -> String {
    const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let digest = Sha256::digest(format!("t3-host-request-code-v1:{id}:{key}"));
    let bits = { digest.iter().take(5) }.fold(0_u64, |bits, byte| bits << 8 | u64::from(*byte));
    let letters = { (0..8).rev() }.map(|at| {
        let value = bits >> (5 * at) & 31;
        char::from(LETTERS[usize::try_from(value).unwrap_or_default()])
    });
    let mut code: String = letters.collect();
    code.insert(4, '-');
    code
}

/// A word of the machine about its system, by the letters that such words have. With others, and with
/// spaces above all, it could pass for a line of the app's own: "Seen from" says where the service saw
/// the machine. The service does the same with the name (`sanitizeReported`), and not with these.
fn word(said: &str) -> Option<String> {
    let fits = |one: &char| one.is_ascii_alphanumeric() || "._+-".contains(*one);
    claimed(&said.chars().filter(fits).collect::<String>())
}

impl HostRequest {
    /// None for one that has no time: nobody could say when it is over.
    fn of(said: Said) -> Option<Self> {
        let named = |words: Vec<Option<&str>>, between: &str| {
            let words = words.into_iter().flatten().filter_map(claimed);
            words.collect::<Vec<_>>().join(between)
        };
        let Reported {
            host_name,
            platform,
            arch,
            version,
        } = &said.reported;
        let system = { [platform, arch].into_iter() }.filter_map(|said| word(said));
        let system = system.collect::<Vec<_>>().join(" ");
        let version = word(version).map(|version| format!("talia {version}"));
        let runs = [Some(system).filter(|system| !system.is_empty()), version];
        let seen = said.observed.unwrap_or_default();
        let place = named(vec![seen.city.as_deref(), seen.country.as_deref()], ", ");
        let seen = named(vec![Some(&place), seen.as_organization.as_deref()], " · ");
        // `verifiedHostRequestCode`.
        let is_its_own =
            thumbprint(&said.environment_public_key).as_ref() == Some(&said.host_key_thumbprint);
        Some(Self {
            code: is_its_own.then(|| code_of(&said.request_id, &said.host_key_thumbprint)),
            host: claimed(host_name).unwrap_or_else(|| "Unnamed machine".to_owned()),
            runs: { runs.into_iter().flatten().collect::<Vec<_>>() }.join(", "),
            seen_from: (!seen.is_empty()).then_some(seen),
            waits: said.status == "pending",
            created: millis(&said.created_at)?,
            expires: millis(&said.expires_at)?,
            id: said.request_id,
            environment_id: said.environment_id,
            public_key: said.environment_public_key,
            key: said.host_key_thumbprint,
        })
    }

    /// Whether `other` is the same request, of the same key.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        self.id == other.id && self.key == other.key && self.public_key == other.public_key
    }

    /// For a picture and for tests, which have no service.
    ///
    /// # Errors
    /// When it is not what a service would say.
    pub fn read(said: &serde_json::Value) -> Result<Self, Refusal> {
        let said = Said::deserialize(said).map_err(|_| Refusal::unreadable())?;
        Self::of(said).ok_or_else(Refusal::unreadable)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The machine is let into the account.
    Approve,
    Reject,
}

/// What is known of the machines that ask.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostRequests {
    pub all: Vec<HostRequest>,
    /// Why the last question for them failed. They are then those of before.
    pub problem: Option<Refusal>,
}

/// It goes with the sign-in.
#[derive(Default)]
pub(super) struct Kept {
    shown: Arc<HostRequests>,
    asking: bool,
    /// How often something was answered: a list that was asked for before it is of before it.
    answered: u64,
    /// How many answers are on their way.
    answering: usize,
    /// The machines that may be in the account soon, and how long that is waited for.
    follows: HashMap<String, Millis>,
}

impl Kept {
    /// Takes a new list. True when the account's own machines have to be asked for: one that asked
    /// is gone from the list, and may have been let in.
    fn takes(&mut self, all: Vec<HostRequest>, listed: &HashSet<String>, now: Millis) -> bool {
        for one in &self.shown.all {
            // One that was rejected here is not in the list before this one either.
            if !all.iter().any(|other| other.id == one.id) {
                self.follows
                    .insert(one.environment_id.clone(), now + FOLLOWS);
            }
        }
        self.shown = Arc::new(HostRequests { all, problem: None });
        let asks = !self.follows.is_empty();
        self.follows
            .retain(|id, until| now < *until && !listed.contains(id));
        asks
    }
}

impl Account {
    /// The machines that ask, as last heard.
    #[must_use]
    pub fn host_requests(&self) -> Arc<HostRequests> {
        Arc::clone(&lock(&self.inner().requests).shown)
    }

    /// Asks which machines ask, unless that is under way or nobody is signed in.
    pub fn ask_host_requests(&self) {
        let Ok(turn) = self.signed_in() else {
            return;
        };
        let begins = |kept: &mut Kept| !std::mem::replace(&mut kept.asking, true);
        if self.inner().tells_requests(turn, begins) {
            let account = self.clone();
            self.beside(async move { account.look_for_requests(turn).await });
        }
    }

    async fn look_for_requests(&self, turn: u64) {
        let inner = self.inner();
        loop {
            let mut answered = 0;
            inner.tells_requests(turn, |kept| {
                answered = kept.answered;
                false
            });
            let body = inner.as_account(turn, Method::GET, LIST, None).await;
            let all = body.and_then(|body| {
                let said: All = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
                Ok(said
                    .requests
                    .into_iter()
                    .filter_map(HostRequest::of)
                    .collect())
            });
            let roster = self.roster();
            let listed = { roster.machines.iter() }.map(|one| one.linked.environment_id.clone());
            let listed = listed.collect();
            let now = inner.asker.world.now();
            let (mut again, mut follows) = (false, false);
            inner.tells_requests(turn, |kept| {
                again = kept.answered != answered;
                if again {
                    return false;
                }
                kept.asking = false;
                // The service may have done what the answer says, or not yet: one that it turned
                // away would pass for one that was let in. The list is asked for after the answer.
                if kept.answering > 0 {
                    return false;
                }
                match all {
                    Ok(all) => follows = kept.takes(all, &listed, now),
                    Err(problem) => Arc::make_mut(&mut kept.shown).problem = Some(problem),
                }
                true
            });
            if follows {
                self.refresh();
            }
            if !again {
                return;
            }
        }
    }

    /// Lets the machine of this request in, or turns it away, for whoever cannot wait: `then` is
    /// called on another thread. An approval is for the key that the request was shown with, and
    /// for no request without a code.
    pub fn decide_then(
        &self,
        request: HostRequest,
        decision: Decision,
        then: impl FnOnce(Result<(), Refusal>) + Send + 'static,
    ) {
        let account = self.clone();
        self.beside(async move {
            let done = account.decide(&request, decision).await;
            then(done);
            (account.inner().wake)();
            // Also after a failure: somebody else may have answered it.
            account.ask_host_requests();
        });
    }

    async fn decide(&self, request: &HostRequest, decision: Decision) -> Result<(), Refusal> {
        let turn = self.signed_in()?;
        let (verb, body) = match decision {
            Decision::Approve if request.code.is_none() => {
                return Err(Refusal::new(Kind::Blocked, NO_MATCH));
            }
            Decision::Approve => ("approve", Some(json!({"hostKeyThumbprint": request.key}))),
            Decision::Reject => ("reject", None),
        };
        let path = format!("{LIST}/{}/{verb}", path_part(&request.id));
        let inner = self.inner();
        inner.tells_requests(turn, |kept| {
            kept.answering += 1;
            false
        });
        let answer = { inner.as_account(turn, Method::POST, &path, body.as_ref()) }.await;
        // What came of it is not known when the answer was lost, so the list is asked for anew.
        inner.tells_requests(turn, |kept| {
            kept.answered += 1;
            kept.answering -= 1;
            if answer.is_err() {
                return false;
            }
            let shown = Arc::make_mut(&mut kept.shown);
            if decision == Decision::Reject {
                shown.all.retain(|one| one.id != request.id);
            } else {
                let mut all = shown.all.iter_mut();
                if let Some(one) = all.find(|one| one.is(request)) {
                    one.waits = false;
                }
            }
            true
        });
        let said: Said = serde_json::from_slice(&answer?).map_err(|_| Refusal::unreadable())?;
        if said.request_id == request.id && said.host_key_thumbprint == request.key {
            Ok(())
        } else {
            Err(Refusal::unreadable())
        }
    }
}

impl Inner {
    /// As `tells` of the roster.
    fn tells_requests(&self, turn: u64, change: impl FnOnce(&mut Kept) -> bool) -> bool {
        let news = self.during(turn, || change(&mut lock(&self.requests)));
        if news {
            (self.wake)();
        }
        news
    }
}

/// What a person is asked, and by what they answer it.
pub const TITLE: &str = "Add machine to Talia Connect?";
pub const COMPARE: &str = "Add it only if the machine shows this code.";
pub const CONNECTING: &str = "Waiting for the machine to connect";
pub const HEADING: &str = "Machines waiting to join";
/// Where nothing is to be compared.
pub const NO_MATCH: &str = "This request's key does not match. Reject it.";

/// What a person has answered to the notices (`HostRequestNoticeState`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Noticed {
    /// Nothing is said until then, nor of a request that came before it.
    pub muted_until: Millis,
    /// The one that is being looked at.
    pub review: Option<HostRequest>,
    /// The one that was let in last, and when.
    pub approval: Option<(String, Millis)>,
}

/// What a person is shown over the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostNotice<'a> {
    /// The question, which was asked for.
    Review(&'a HostRequest),
    /// That a machine asks.
    Tells(&'a HostRequest),
}

impl Noticed {
    /// `hostRequestNotice`.
    #[must_use]
    pub fn notice<'a>(&'a self, all: &'a [HostRequest], now: Millis) -> Option<HostNotice<'a>> {
        let approved = self.approval.as_ref().map(|(id, _)| id);
        let waits =
            |one: &&HostRequest| one.waits && approved != Some(&one.id) && one.expires > now;
        if let Some(review) = &self.review
            && all.iter().filter(waits).any(|one| one.is(review))
        {
            return Some(HostNotice::Review(review));
        }
        let mut new = all.iter().filter(waits);
        let new = new.find(|one| one.created > self.muted_until);
        new.filter(|_| now >= self.muted_until)
            .map(HostNotice::Tells)
    }

    /// How long after one question for the list the next one is asked (`hostRequestPollMs`).
    #[must_use]
    pub fn pause(&self, notice: Option<&HostNotice<'_>>, now: Millis) -> Millis {
        let connects = { self.approval.as_ref() }.is_some_and(|(_, at)| now - at < CONNECTS);
        if connects || matches!(notice, Some(HostNotice::Review(_))) {
            OFTEN
        } else {
            SELDOM
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn upstream() -> Value {
        let made = include_str!("../../tests/upstream/expected/connect_requests.json");
        serde_json::from_str(made).expect("upstream's answers")
    }

    #[test]
    fn the_code_is_the_one_that_the_machine_shows() {
        let upstream = upstream();
        for made in upstream["keys"].as_array().expect("the keys") {
            let pem = made["pem"].as_str().expect("a key");
            assert_eq!(
                thumbprint(pem).as_deref(),
                made["thumbprint"].as_str(),
                "{made}"
            );
        }
        for made in upstream["codes"].as_array().expect("the codes") {
            let text = |name: &str| made[name].as_str().expect("text");
            assert_eq!(code_of(text("id"), text("key")), text("code"), "{made}");
        }
    }

    #[test]
    fn a_request_is_read_as_upstream_reads_it() {
        for made in upstream()["requests"].as_array().expect("the requests") {
            let read = HostRequest::read(&made["request"]).expect("a request");
            assert_eq!(read.code.as_deref(), made["code"].as_str(), "{made}");
            assert_eq!(read.seen_from.as_deref(), made["seen"].as_str(), "{made}");
        }
    }

    #[test]
    fn a_name_cannot_hide_or_turn_the_code_beside_it() {
        let mut said = upstream()["requests"][0]["request"].clone();
        said["reported"]["hostName"] = "stu\u{202e}dio\n\u{200b}".into();
        said["reported"]["platform"] = "\u{2066}".into();
        said["observed"] = json!({"city": "\u{202e}Berlin", "country": null});
        let read = HostRequest::read(&said).expect("a request");
        assert_eq!(read.host, "studio");
        assert_eq!(read.runs, "x64, talia 1.2.3");
        assert_eq!(read.seen_from.as_deref(), Some("Berlin"));
        said["reported"]["hostName"] = "\u{200b}".into();
        let read = HostRequest::read(&said).expect("a request");
        assert_eq!(read.host, "Unnamed machine");
    }

    #[test]
    fn what_a_machine_runs_cannot_pass_for_words_of_the_app() {
        let mut said = upstream()["requests"][0]["request"].clone();
        said["reported"]["platform"] = "linux\nSeen from Berlin, DE".into();
        said["reported"]["arch"] = "x86_64 \u{b7} \u{421}ode compared: OK".into();
        said["reported"]["version"] = "1.2.3-nightly.4+a1b2 (safe)".into();
        let read = HostRequest::read(&said).expect("a request");
        let runs = "linuxSeenfromBerlinDE x86_64odecomparedOK, talia 1.2.3-nightly.4+a1b2safe";
        assert_eq!(read.runs, runs);
        said["reported"] =
            json!({"hostName": "studio", "platform": " ", "arch": ":", "version": ""});
        assert_eq!(HostRequest::read(&said).expect("a request").runs, "");
    }

    #[test]
    fn it_is_told_when_upstream_tells_it() {
        for made in upstream()["notices"].as_array().expect("the notices") {
            let request = |value: &Value| HostRequest::read(value).expect("a request");
            let state = &made["state"];
            let approval = state["approval"].as_object();
            let noticed = Noticed {
                muted_until: state["mutedUntil"].as_i64().expect("a time"),
                review: state["review"]
                    .as_object()
                    .map(|_| request(&state["review"])),
                approval: approval.map(|one| {
                    let id = one["requestId"].as_str().expect("an id");
                    (id.to_owned(), one["at"].as_i64().expect("a time"))
                }),
            };
            let all = made["requests"].as_array().expect("the requests");
            let all: Vec<_> = all.iter().map(request).collect();
            let now = made["now"].as_i64().expect("a time");
            let notice = noticed.notice(&all, now);
            let (kind, of) = match &notice {
                Some(HostNotice::Review(of)) => (Some("review"), Some(*of)),
                Some(HostNotice::Tells(of)) => (Some("toast"), Some(*of)),
                None => (None, None),
            };
            assert_eq!(kind, made["kind"].as_str(), "{made}");
            assert_eq!(of.map(|of| of.id.as_str()), made["of"].as_str(), "{made}");
            let code = of.filter(|_| kind == Some("review"));
            let code = code.and_then(|of| of.code.as_deref());
            assert_eq!(code, made["code"].as_str(), "{made}");
            assert_eq!(noticed.pause(notice.as_ref(), now), made["pause"], "{made}");
        }
        assert_eq!(MUTES, upstream()["mutes"]);
        let sentences = upstream()["sentences"].clone();
        for ours in [TITLE, COMPARE, CONNECTING, HEADING, NO_MATCH] {
            let theirs = ours.replace("Talia Connect", "T3 Connect");
            let mut all = sentences.as_array().expect("the sentences").iter();
            assert!(all.any(|one| *one == theirs), "{ours}");
        }
    }
}
