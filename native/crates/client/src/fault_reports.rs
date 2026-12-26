//! The reports of faults in talia that this server keeps, and the sending of one to talia's public
//! issues. The web app has nothing of it. The server makes the public text and says what keeps a
//! report from being public; here it is only shown. A report leaves by a press of a person, with
//! exactly the text that stood on the screen.

use serde_json::{Value, json};

use crate::Refusal;
use crate::client::Call;
use crate::commits::refusal_words;

pub const LIST: &str = "/api/talia/reports";
pub const SEND: &str = "/api/talia/reports/send";

/// The exact text an issue would have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Public {
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// It may be sent, with this text.
    Ready(Public),
    /// It stays here, and why.
    Held(String),
    /// The address of its issue; none when GitHub did not say whether it took it.
    Sent(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: String,
    pub created_at: String,
    /// How often the same fault was met.
    pub seen: u64,
    /// What happened, as it is kept on this machine.
    pub actual: String,
    pub state: State,
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reports {
    pub repository: String,
    pub per_day: u64,
    /// How many may still be sent today.
    pub left: u64,
    /// Older ones that are not in the list.
    pub more: u64,
    pub reports: Vec<Report>,
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

fn report(value: &Value) -> Option<Report> {
    let state = if value["issue"].is_string() || value["sentAt"].is_string() {
        State::Sent(text(value, "issue").filter(|it| it.starts_with("https://")))
    } else if let (Some(title), Some(body)) = (text(value, "title"), text(value, "body")) {
        State::Ready(Public { title, body })
    } else {
        State::Held(text(value, "why").unwrap_or_default())
    };
    Some(Report {
        id: text(value, "id")?,
        created_at: text(value, "createdAt").unwrap_or_default(),
        seen: value["seen"].as_u64().unwrap_or(1),
        actual: text(value, "actual").unwrap_or_default(),
        state,
    })
}

/// None when the answer is not one of this route: another server answers it with a page.
#[must_use]
pub fn read(answer: &Value) -> Option<Reports> {
    let number = |key: &str| answer[key].as_u64().unwrap_or_default();
    Some(Reports {
        repository: text(answer, "repository")?,
        per_day: number("perDay"),
        left: number("left"),
        more: number("more"),
        reports: answer["reports"]
            .as_array()?
            .iter()
            .filter_map(report)
            .collect(),
    })
}

#[must_use]
pub fn list() -> Call {
    Call::read(LIST, json!({}))
}

/// Sends the report `id` with the text that was shown. The server compares it with its own and
/// sends nothing else.
#[must_use]
pub fn send(id: &str, shown: &Public) -> Call {
    Call::change(
        SEND,
        json!({"id": id, "title": shown.title, "body": shown.body}),
    )
}

/// What became of it: the address of the issue, or why it is not there, and with it the page of
/// GitHub that has the text written already.
pub fn sent(answer: &Value) -> Result<Option<String>, (String, Option<String>)> {
    if answer["sent"] == true {
        return Ok(text(answer, "issue"));
    }
    let why = text(answer, "why").unwrap_or_else(|| "It was not sent.".to_owned());
    let page = text(answer, "page").filter(|it| it.starts_with("https://github.com/"));
    Err((why, page))
}

const PAIR_THERE: &str = "Run “talia pair” there.";

/// Whether [`refused`] said to pair again: with another sign-in that is over.
#[must_use]
pub fn asks_to_pair(why: &str) -> bool {
    why.contains(PAIR_THERE)
}

/// Why a request about reports was refused, and what helps. The server's own words for a sign-in
/// that is not the desktop app's, such as one made with `talia auth session issue`, say only whom
/// it takes reports from. Such a machine is connected, so its row has no "Pair again"; and the link
/// that `talia pair` prints may be good on that machine only, or name another way to it.
#[must_use]
pub fn refused(refusal: &Refusal, machine: &str) -> String {
    if refusal.tag != "ReportsForbiddenError" {
        return refusal_words(refusal);
    }
    let machine = match machine {
        "" => "this machine",
        name => name,
    };
    format!(
        "The sign-in that this app has on {machine} is not one of the desktop app, and reports are \
         taken only from that. {PAIR_THERE} Then press “Add environment” in the \
         settings, under Environments, and enter the address that this app uses for {machine} and \
         the token that was printed."
    )
}
