//! Signals: what wakes a wait from outside its run, and answers to questions.
//! Upstream: `signalWait`, `signalAll`, `answer` and `withdraw` of
//! `WorkflowEngine.ts` and the mail of `WorkflowStore.ts`.
//!
//! Each is one transaction, so a signal wakes one wait or is kept, never both.
//! PRUNING: [`expire_mail`] deletes kept signals and receipts past their time.

use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{Row, params};
use talia_store::{FromRow, Query as _, Result, WriteTx};

use crate::runs::{self, Owed};

/// How long the id of a delivered signal is remembered.
const SIGNAL_IDS_KEPT_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// How long a signal that found no wait is kept, unless it says.
const DEFAULT_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const FOREVER: &str = "9999-12-31T23:59:59.999Z";

/// Whom a signal is for.
#[derive(Clone, Debug)]
pub(crate) enum Address {
    Run {
        run_id: String,
        wait: String,
    },
    /// Whichever run of the workflow waits on the channel, the oldest first.
    Channel {
        workflow: String,
        channel: String,
    },
}

impl Address {
    pub(crate) fn of(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        match text("runId") {
            Some(run_id) => Some(Self::Run {
                run_id,
                wait: text("wait")?,
            }),
            None => Some(Self::Channel {
                workflow: text("workflow")?,
                channel: text("channel")?,
            }),
        }
    }

    /// As kept mail names it (`mailAddress`).
    fn mail(&self) -> String {
        let parts: Value = match self {
            Self::Run { run_id, wait } => vec!["run", run_id, wait].into(),
            Self::Channel { workflow, channel } => vec!["key", workflow, channel].into(),
        };
        talia_json::stringify(&parts)
    }
}

/// Who sent a signal, as the server saw it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sender {
    pub(crate) label: Option<String>,
    pub(crate) session: Option<String>,
}

impl Sender {
    /// With when it arrived, as kept with the mail (`senderText`).
    fn value(&self, at: &str) -> Value {
        let mut kept = Map::new();
        if let Some(label) = &self.label {
            kept.insert("answeredBy".into(), label.clone().into());
        }
        if let Some(session) = &self.session {
            kept.insert("answeredBySession".into(), session.clone().into());
        }
        kept.insert("answeredAt".into(), at.into());
        Value::Object(kept)
    }
}

pub(crate) struct Signal {
    pub(crate) address: Address,
    pub(crate) value: Value,
    /// The same id is the same signal.
    pub(crate) id: String,
    /// `None` keeps it for a week.
    pub(crate) ttl_ms: Option<i64>,
    pub(crate) forever: bool,
    pub(crate) sender: Sender,
    /// The one asking this answers; it is never kept for another.
    pub(crate) question: Option<String>,
    /// The pool letting a queued step in; nothing else wakes one.
    pub(crate) grant: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    Delivered,
    Buffered,
    /// A retry, or a person's `workflows.answer` to a question that has closed.
    /// A body is told `delivered`.
    AlreadyDelivered,
}

/// What a signal or a withdrawal changed: the runs to tell of, and what the
/// milestone hub is owed.
#[derive(Default)]
pub(crate) struct Touched(pub(crate) Vec<String>, pub(crate) Vec<Owed>);

struct Wait {
    run_id: String,
    name: String,
    token: String,
    key: Option<String>,
    workflow: String,
    schema_json: String,
    request_json: Option<String>,
}

impl FromRow for Wait {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get("run_id")?,
            name: row.get("name")?,
            token: row.get("token")?,
            key: row.get("key")?,
            workflow: row.get("workflow")?,
            schema_json: row.get("schema_json")?,
            request_json: row.get("request_json")?,
        })
    }
}

struct Mail {
    row_id: i64,
    signal_id: String,
    address: String,
    value_json: String,
    sender_json: Option<String>,
    expires_at: String,
}

impl FromRow for Mail {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            row_id: row.get("row_id")?,
            signal_id: row.get("signal_id")?,
            address: row.get("address")?,
            value_json: row.get("value_json")?,
            sender_json: row.get("sender_json")?,
            expires_at: row.get("expires_at")?,
        })
    }
}

struct Kept {
    sender_json: Option<String>,
    expires_at: String,
}

impl FromRow for Kept {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            sender_json: row.get("sender_json")?,
            expires_at: row.get("expires_at")?,
        })
    }
}

struct Text(Option<String>);

impl FromRow for Text {
    fn from_row(row: &Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

/// The field of a wake's value that says which kept signal it took.
pub(crate) const TAKEN: &str = "taken";

const WAIT: &str =
    "SELECT run_id, name, token, key, workflow, schema_json, request_json FROM workflow_waits";

fn parsed(json: &str) -> Value {
    talia_json::parse(json).unwrap_or(Value::Null)
}

fn later(at: DateTimeUtc, millis: i64) -> String {
    at.checked_add_millis(millis)
        .map_or_else(|| FOREVER.to_owned(), DateTimeUtc::format_iso)
}

fn open_wait(tx: &WriteTx<'_>, address: &Address) -> Result<Option<Wait>> {
    match address {
        Address::Run { run_id, wait } => tx.first(
            &format!("{WAIT} WHERE run_id = ?1 AND name = ?2 AND signalled_at IS NULL"),
            params![run_id, wait],
        ),
        Address::Channel { workflow, channel } => tx.first(
            &format!(
                "{WAIT} WHERE workflow = ?1 AND key = ?2 AND signalled_at IS NULL \
                 ORDER BY opened_at LIMIT 1"
            ),
            params![workflow, channel],
        ),
    }
}

fn seen(tx: &WriteTx<'_>, id: &str) -> Result<bool> {
    let found: Option<Text> = tx.first(
        "SELECT signal_id FROM workflow_signals WHERE signal_id = ?1",
        [id],
    )?;
    Ok(found.is_some())
}

fn claim(
    tx: &WriteTx<'_>,
    wait: &Wait,
    woke: &Value,
    at: &str,
    owed: &mut Vec<Owed>,
) -> Result<bool> {
    let claimed = tx.run(
        "UPDATE workflow_waits SET signalled_at = ?1, woke_json = ?2 \
         WHERE run_id = ?3 AND name = ?4 AND signalled_at IS NULL",
        params![at, talia_json::stringify(woke), wait.run_id, wait.name],
    )? > 0;
    if claimed {
        runs::question_claimed(tx, &wait.run_id, &wait.name, woke, at, owed)?;
    }
    Ok(claimed)
}

fn receipt(tx: &WriteTx<'_>, id: &str, kept_until: &str) -> Result<()> {
    tx.run(
        "INSERT INTO workflow_signals (signal_id, kept_until) VALUES (?1, ?2) \
         ON CONFLICT (signal_id) DO NOTHING",
        params![id, kept_until],
    )?;
    Ok(())
}

/// Why `value` does not answer a question asked with `request`
/// (`answerProblem`).
fn answer_problem(request: &Value, value: &Value) -> Option<String> {
    let choice = value.get("choice")?.as_str()?;
    let needed = request["choiceDetails"]
        .as_array()?
        .iter()
        .any(|detail| detail["value"].as_str() == Some(choice) && detail["requireReason"] == true);
    let given = value["reason"]
        .as_str()
        .is_some_and(|reason| !reason.trim().is_empty());
    (needed && !given).then(|| format!("\"{choice}\" needs a reason. Send one with the answer."))
}

/// An answer as a question's wait receives it: with who sent it and when, as
/// the server saw them (`answerStamped`). What the value itself says of those
/// is dropped. Anything else is left as it came.
fn stamped(wait: &Wait, value: &Value, sender: &Value) -> Value {
    let (Some(_), Value::Object(given)) = (&wait.request_json, value) else {
        return value.clone();
    };
    if !wait.schema_json.contains("\"answeredAt\"") {
        return value.clone();
    }
    let mut answer: Map<String, Value> = given
        .iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                "answeredBy" | "answeredBySession" | "answeredAt"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(label) = sender.get("answeredBy") {
        answer.insert("answeredBy".into(), label.clone());
    }
    if let Some(session) = sender.get("answeredBySession")
        && wait.schema_json.contains("\"answeredBySession\"")
    {
        answer.insert("answeredBySession".into(), session.clone());
    }
    answer.insert("answeredAt".into(), sender["answeredAt"].clone());
    Value::Object(answer)
}

/// Why the wait does not take `value`.
fn unfit(wait: &Wait, value: &Value) -> Option<String> {
    talia_run_output::check(&parsed(&wait.schema_json), &talia_json::stringify(value))
        .err()
        .map(|rejected| {
            format!(
                "The value does not fit what {} waits for. {}",
                wait.name,
                rejected.text()
            )
        })
}

fn woke(value: Value) -> Value {
    json!({ "expired": false, "value": value })
}

/// Sends one signal. `Err` inside says why its value was turned down.
pub(crate) fn send(
    tx: &WriteTx<'_>,
    now: DateTimeUtc,
    signal: &Signal,
    touched: &mut Touched,
) -> Result<std::result::Result<Delivery, String>> {
    // A queue step that is done is refused too, so nothing is kept for it.
    if !signal.grant
        && let Address::Run { run_id, wait } = &signal.address
        && queues(tx, run_id, wait)?
    {
        return Ok(Err(format!(
            "{wait} waits for a place in a pool, and only the pool lets it in."
        )));
    }
    // A sender's retry of a signal that already woke a wait is not a second one.
    if seen(tx, &signal.id)? {
        return Ok(Ok(Delivery::AlreadyDelivered));
    }
    let at = now.format_iso();
    let kept: Option<Kept> = tx.first(
        "SELECT sender_json, expires_at FROM workflow_mail WHERE signal_id = ?1",
        [&signal.id],
    )?;
    // A retry of a signal still kept is that signal: its first arrival says who.
    let sender = kept
        .as_ref()
        .and_then(|held| held.sender_json.as_deref())
        .map_or_else(|| signal.sender.value(&at), parsed);
    let wait = open_wait(tx, &signal.address)?;
    // An answer belongs to one asking. If it closed, it is never kept.
    if let Some(token) = &signal.question
        && wait.as_ref().is_none_or(|wait| &wait.token != token)
    {
        return Ok(Ok(Delivery::AlreadyDelivered));
    }
    if let Some(wait) = wait {
        if let Some(request) = &wait.request_json
            && let Some(problem) = answer_problem(&parsed(request), &signal.value)
        {
            return Ok(Err(problem));
        }
        let value = stamped(&wait, &signal.value, &sender);
        if let Some(problem) = unfit(&wait, &value) {
            return Ok(Err(problem));
        }
        claim(tx, &wait, &woke(value), &at, &mut touched.1)?;
        // A copy still kept under this id must not outlive the receipt: it
        // would wake a second wait.
        let least = later(now, SIGNAL_IDS_KEPT_MS);
        let until = kept.map_or_else(|| least.clone(), |held| least.clone().max(held.expires_at));
        receipt(tx, &signal.id, &until)?;
        touched.0.push(wait.run_id);
        return Ok(Ok(Delivery::Delivered));
    }
    let expires = if signal.forever {
        FOREVER.to_owned()
    } else {
        later(now, signal.ttl_ms.unwrap_or(DEFAULT_TTL_MS))
    };
    tx.run(
        "INSERT INTO workflow_mail (signal_id, address, value_json, expires_at, sender_json) \
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (signal_id) DO NOTHING",
        params![
            signal.id,
            signal.address.mail(),
            talia_json::stringify(&signal.value),
            expires,
            talia_json::stringify(&sender)
        ],
    )?;
    Ok(Ok(Delivery::Buffered))
}

/// Whether the run's step of that name waits for a place in a pool.
fn queues(tx: &WriteTx<'_>, run_id: &str, name: &str) -> Result<bool> {
    let found: Option<crate::store::One> = tx.first(
        "SELECT name FROM workflow_steps WHERE run_id = ?1 AND name = ?2 AND kind = 'queue'",
        params![run_id, name],
    )?;
    Ok(found.is_some())
}

/// Delivers to the wait that just opened what arrived before it did, but for
/// the signals `passed`: those the body could not read.
pub(crate) fn deliver_early(
    tx: &WriteTx<'_>,
    now: DateTimeUtc,
    run_id: &str,
    name: &str,
    passed: &[String],
    owed: &mut Vec<Owed>,
) -> Result<()> {
    let here = Address::Run {
        run_id: run_id.to_owned(),
        wait: name.to_owned(),
    };
    let Some(wait) = open_wait(tx, &here)? else {
        return Ok(());
    };
    let here = here.mail();
    let channel = wait.key.as_ref().map_or_else(
        || here.clone(),
        |channel| {
            Address::Channel {
                workflow: wait.workflow.clone(),
                channel: channel.clone(),
            }
            .mail()
        },
    );
    let at = now.format_iso();
    // One query, so a newer signal to one address does not go before an older
    // one to the other.
    let held: Vec<Mail> = tx.all(
        "SELECT rowid AS row_id, signal_id, address, value_json, sender_json, expires_at \
         FROM workflow_mail \
         WHERE address IN (?1, ?2) AND expires_at > ?3 ORDER BY rowid",
        params![here, channel, at],
    )?;
    for mail in held
        .into_iter()
        .filter(|mail| !passed.contains(&mail.signal_id))
    {
        let drop = || {
            tx.run(
                "DELETE FROM workflow_mail WHERE signal_id = ?1",
                [&mail.signal_id],
            )
        };
        // An id that already woke a wait straight is spent.
        if seen(tx, &mail.signal_id)? {
            drop()?;
            continue;
        }
        let sender = mail
            .sender_json
            .as_deref()
            .map_or_else(|| json!({ "answeredAt": at }), parsed);
        let value = stamped(&wait, &parsed(&mail.value_json), &sender);
        if unfit(&wait, &value).is_some() {
            // Kept when it went to a channel: another run may read it.
            if mail.address == here {
                drop()?;
            }
            continue;
        }
        // The body reads it with more than the schema, so what was taken is
        // noted until it has: see `put_back`.
        let mut woke = woke(value);
        woke[TAKEN] = json!({
            "signalId": mail.signal_id,
            "address": mail.address,
            "channel": mail.address != here,
            "rowId": mail.row_id,
            "valueJson": mail.value_json,
            "senderJson": mail.sender_json,
            "expiresAt": mail.expires_at,
        });
        claim(tx, &wait, &woke, &at, owed)?;
        drop()?;
        let least = later(now, SIGNAL_IDS_KEPT_MS);
        receipt(tx, &mail.signal_id, &least.max(mail.expires_at))?;
        break;
    }
    Ok(())
}

/// Undoes the taking of the kept signal that woke a wait whose body could not
/// read it. Upstream reads it first; here the body reads it only once it has
/// woken. The signal is not spent: one for a channel is kept again, in its place,
/// for another run. `None` when no kept signal woke the wait.
pub(crate) fn put_back(tx: &WriteTx<'_>, run_id: &str, name: &str) -> Result<Option<String>> {
    let found: Option<Text> = tx.first(
        "SELECT woke_json FROM workflow_waits WHERE run_id = ?1 AND name = ?2",
        params![run_id, name],
    )?;
    let taken = found
        .and_then(|text| text.0)
        .map_or(Value::Null, |json| parsed(&json)[TAKEN].take());
    let Some(id) = taken["signalId"].as_str() else {
        return Ok(None);
    };
    tx.run("DELETE FROM workflow_signals WHERE signal_id = ?1", [id])?;
    if taken["channel"] == true {
        let insert = |row_id: Option<i64>| {
            tx.run(
                "INSERT OR IGNORE INTO workflow_mail \
                 (rowid, signal_id, address, value_json, expires_at, sender_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    row_id,
                    id,
                    taken["address"].as_str(),
                    taken["valueJson"].as_str(),
                    taken["expiresAt"].as_str(),
                    taken["senderJson"].as_str()
                ],
            )
        };
        // Its place may have been given to a newer one: then it goes last.
        if insert(taken["rowId"].as_i64())? == 0 {
            insert(None)?;
        }
    }
    Ok(Some(id.to_owned()))
}

/// Wakes every run that waits on `channel`; how many it woke. Nothing is kept
/// for a wait that opens later.
pub(crate) fn send_all(
    tx: &WriteTx<'_>,
    now: DateTimeUtc,
    channel: &str,
    workflow: Option<&str>,
    value: &Value,
    touched: &mut Touched,
) -> Result<usize> {
    let waits: Vec<Wait> = tx.all(
        &format!(
            "{WAIT} WHERE key = ?1 AND (?2 IS NULL OR workflow = ?2) AND signalled_at IS NULL \
             ORDER BY opened_at"
        ),
        params![channel, workflow],
    )?;
    let at = now.format_iso();
    let mut woken = 0;
    for wait in waits {
        // A wait this value does not fit was not waiting for it.
        if unfit(&wait, value).is_some()
            || !claim(tx, &wait, &woke(value.clone()), &at, &mut touched.1)?
        {
            continue;
        }
        touched.0.push(wait.run_id);
        woken += 1;
    }
    Ok(woken)
}

/// Ends a run's open question unanswered: its `ask` reads it as a timeout.
/// `false` when no question by that name is open.
pub(crate) fn withdraw(
    tx: &WriteTx<'_>,
    now: DateTimeUtc,
    run_id: &str,
    name: &str,
    by: &str,
    reason: Option<&str>,
    touched: &mut Touched,
) -> Result<bool> {
    let address = Address::Run {
        run_id: run_id.to_owned(),
        wait: name.to_owned(),
    };
    // Only a question: a plain wait is something a run sleeps on.
    let Some(wait) = open_wait(tx, &address)?.filter(|wait| wait.request_json.is_some()) else {
        return Ok(false);
    };
    let woke = json!({
        "expired": true,
        "value": null,
        "withdrawn": { "by": by, "reason": reason },
    });
    let at = now.format_iso();
    let taken = claim(tx, &wait, &woke, &at, &mut touched.1)?;
    if taken {
        touched.0.push(wait.run_id);
    }
    Ok(taken)
}

/// PRUNING: drops the kept signals and the receipts whose time is over.
pub(crate) fn expire_mail(tx: &WriteTx<'_>, now: DateTimeUtc) -> Result<()> {
    let at = now.format_iso();
    tx.run("DELETE FROM workflow_mail WHERE expires_at <= ?1", [&at])?;
    tx.run("DELETE FROM workflow_signals WHERE kept_until <= ?1", [&at])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(schema: &str) -> Wait {
        Wait {
            run_id: "r".into(),
            name: "ship".into(),
            token: "t".into(),
            key: None,
            workflow: "w".into(),
            schema_json: schema.into(),
            request_json: Some("{}".into()),
        }
    }

    #[test]
    fn an_answer_says_who_and_when_whatever_it_claims() {
        let sender = Sender {
            label: Some("Phone".into()),
            session: Some("s1".into()),
        }
        .value("2026-01-01T00:00:00.000Z");
        let wait = question(r#"{"properties":{"answeredAt":{},"answeredBySession":{}}}"#);
        let given = json!({ "choice": "Ship", "answeredBy": "someone else" });
        assert_eq!(
            stamped(&wait, &given, &sender),
            json!({
                "choice": "Ship",
                "answeredBy": "Phone",
                "answeredBySession": "s1",
                "answeredAt": "2026-01-01T00:00:00.000Z",
            })
        );
        assert_eq!(stamped(&question("{}"), &given, &sender), given);
    }

    #[test]
    fn a_choice_that_wants_a_reason_says_so() {
        let request = json!({ "choiceDetails": [{ "value": "Hold", "requireReason": true }] });
        assert_eq!(
            answer_problem(&request, &json!({ "choice": "Hold", "reason": " " })).as_deref(),
            Some("\"Hold\" needs a reason. Send one with the answer.")
        );
        assert_eq!(
            answer_problem(&request, &json!({ "choice": "Hold", "reason": "later" })),
            None
        );
        assert_eq!(answer_problem(&request, &json!({ "choice": "Ship" })), None);
    }
}
