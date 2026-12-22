//! What waits: `wait`, `ask` and `sleep`, and the answers that end them.
//! Upstream: `workflow.ts`, `waitClaimed` and `sleep`, and `signalWait` of
//! `WorkflowEngine.ts`.
//!
//! A body that waits has its call to the server held open. The wait itself is a
//! row, so a pass that ends, with the server or otherwise, leaves it as it is,
//! and the next pass goes on waiting on it.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use talia_prims::DateTimeUtc;
use tokio::sync::{broadcast, watch};

use crate::engine::{Engine, RunError};
use crate::host::Answer;
use crate::runs::{self, Open};
use crate::store;

/// How long the id of a delivered signal is remembered.
const SIGNAL_IDS_KEPT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Who answered a question.
pub(crate) struct Sender {
    pub(crate) label: String,
    pub(crate) session: String,
}

/// The token of one asking, which upstream's engine makes of the workflow, the
/// run and the name it waits under (`DurableDeferred.token`).
fn token(engine_tag: &str, run_id: &str, waited: &str) -> String {
    let parts: Value = vec![engine_tag, run_id, waited].into();
    URL_SAFE_NO_PAD.encode(talia_json::stringify(&parts))
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn parsed(json: &str) -> Value {
    talia_json::parse(json).unwrap_or(Value::Null)
}

fn failed(error: talia_store::Error) -> String {
    error.to_string()
}

/// What the page says of a wait that ended without an answer.
fn closed_detail(woke: &Value) -> Option<String> {
    if let Some(withdrawn) = woke.get("withdrawn") {
        let by = text(&withdrawn["by"]);
        return Some(match withdrawn["reason"].as_str() {
            Some(reason) => format!("withdrawn by {by}: {reason}"),
            None => format!("withdrawn by {by}"),
        });
    }
    (woke["expired"] == true).then(|| "timed out".to_owned())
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

/// An answer as the question's wait receives it: with who sent it and when, as
/// the server saw them (`answerStamped`). What the value itself says of those
/// is dropped.
fn stamped(schema_json: &str, value: &Value, sender: &Sender, at: &str) -> Value {
    let Value::Object(given) = value else {
        return value.clone();
    };
    if !schema_json.contains("\"answeredAt\"") {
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
    answer.insert("answeredBy".into(), sender.label.clone().into());
    if schema_json.contains("\"answeredBySession\"") {
        answer.insert("answeredBySession".into(), sender.session.clone().into());
    }
    answer.insert("answeredAt".into(), at.into());
    Value::Object(answer)
}

/// Whether a wait goes on being looked at.
enum Looked {
    Woken(Value),
    Waits(Option<DateTimeUtc>),
    Expired,
}

impl Engine {
    /// Ends when the pass of the run that is under way does.
    fn pass_of(&self, run_id: &str) -> Result<watch::Receiver<()>, String> {
        self.pass_over(run_id)
            .ok_or_else(|| "The pass over this run has ended.".to_owned())
    }

    /// Waits until the run may have changed or `until` comes; `false` when the
    /// pass that asks is over.
    async fn woken(
        &self,
        run_id: &str,
        changes: &mut broadcast::Receiver<String>,
        over: &mut watch::Receiver<()>,
        until: Option<DateTimeUtc>,
    ) -> bool {
        let rest = until.map(|until| {
            let left = until.millis() - self.now().millis();
            Duration::from_millis(u64::try_from(left).unwrap_or_default().max(1))
        });
        let slept = async {
            match rest {
                Some(rest) => self.env.clock.sleep(rest).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(slept);
        loop {
            tokio::select! {
                changed = changes.recv() => match changed {
                    Ok(changed) if changed != run_id => {}
                    Err(broadcast::error::RecvError::Closed) => return false,
                    // Some were missed: one of them may have been this run.
                    _ => return true,
                },
                // Nothing is ever sent: it ends when the pass lets go of it.
                _ = over.changed() => return false,
                () = &mut slept => return true,
            }
        }
    }

    /// Holds the call of a body that waits until something ends the wait.
    pub(crate) async fn wait(&self, run_id: &str, mut fields: Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let name = text(&take("name"));
        let kind = text(&take("kind"));
        let schema = take("schema");
        let request = take("request");
        let channel = take("channel");
        let timeout = take("timeoutMs").as_f64();
        let mut over = self.pass_of(run_id)?;
        let mut changes = self.changes.subscribe();
        #[allow(clippy::cast_possible_truncation)]
        let deadline = timeout
            .and_then(|millis| self.now().checked_add_millis(millis as i64))
            .map(DateTimeUtc::format_iso);
        let tag = self.engine_tag(run_id).await?;
        let open = Open {
            name: name.clone(),
            token: token(&tag, run_id, &format!("wait/{name}")),
            key: channel.as_str().map(str::to_owned),
            schema_json: talia_json::stringify(&schema),
            request_json: (!request.is_null()).then(|| talia_json::stringify(&request)),
            deadline,
        };
        self.write(run_id, move |run| {
            if run.wait_opened(&open)? {
                run.step_started(&open.name, &kind)?;
                run.status("waiting", &open.name)
            } else {
                // A resumed run says again what it waits for.
                run.resumed()
            }
        })
        .await
        .map_err(failed)?;
        loop {
            let until = match self.looked(run_id, &name).await? {
                Looked::Woken(woke) => return Ok(woke),
                Looked::Expired => {
                    let name = name.clone();
                    self.write(run_id, move |run| {
                        run.wait_claimed(&name, &json!({ "expired": true, "value": null }))
                    })
                    .await
                    .map_err(failed)?;
                    continue;
                }
                Looked::Waits(until) => until,
            };
            if !self.woken(run_id, &mut changes, &mut over, until).await {
                return Err("The pass over this run has ended.".to_owned());
            }
        }
    }

    async fn engine_tag(&self, run_id: &str) -> Result<String, String> {
        let id = run_id.to_owned();
        let row = self
            .store
            .read(move |conn| store::run(conn, &id))
            .await
            .map_err(failed)?;
        Ok(row.map(|row| row.engine_tag).unwrap_or_default())
    }

    async fn looked(&self, run_id: &str, name: &str) -> Result<Looked, String> {
        let (id, wait_name) = (run_id.to_owned(), name.to_owned());
        let (row, wait) = self
            .store
            .read(move |conn| -> talia_store::Result<_> {
                Ok((store::run(conn, &id)?, store::wait(conn, &id, &wait_name)?))
            })
            .await
            .map_err(failed)?;
        // A run that is over or paused is not woken: its pass ends.
        let going = row.is_some_and(|row| row.ended_at.is_none() && row.status != "paused");
        let Some(wait) = wait.filter(|_| going) else {
            return Ok(Looked::Waits(None));
        };
        if let Some(woke) = wait.woke_json {
            return Ok(Looked::Woken(parsed(&woke)));
        }
        let deadline = wait.deadline.as_deref().and_then(DateTimeUtc::parse);
        if deadline.is_some_and(|deadline| deadline <= self.now()) {
            return Ok(Looked::Expired);
        }
        Ok(Looked::Waits(deadline))
    }

    /// The value that woke the wait could not be read by the body.
    pub(crate) async fn reopen(&self, run_id: &str, mut fields: Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let name = text(&take("name"));
        let problem = text(&take("problem"));
        let again = take("again").as_u64().unwrap_or_default();
        let tag = self.engine_tag(run_id).await?;
        let token = token(&tag, run_id, &format!("wait/{name}/again/{again}"));
        self.write(run_id, move |run| {
            run.wait_reopened(&name, &token)?;
            run.step_detail(&name, &problem)
        })
        .await
        .map_err(failed)?;
        Ok(Value::Null)
    }

    /// The body is past the wait: it is not asked of it again.
    pub(crate) async fn close_wait(&self, run_id: &str, mut fields: Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let name = text(&take("name"));
        let action = text(&take("action"));
        let woke = take("woke");
        self.write(run_id, move |run| {
            if !run.unfinished()? {
                return Ok(());
            }
            run.wait_closed(&name)?;
            run.step_ended(&name, "completed", closed_detail(&woke).as_deref())?;
            if woke["expired"] != true {
                run.step_result(&name, &woke["value"])?;
            } else if let Some(withdrawn) = woke.get("withdrawn") {
                // Kept as data, so the history can say who withdrew it and why.
                run.step_result(&name, &json!({ "withdrawn": withdrawn }))?;
            }
            run.resumed()?;
            run.journal(&action, &woke)
        })
        .await
        .map_err(failed)?;
        Ok(Value::Null)
    }

    /// `sleep`: the time it wakes at is kept, so a restart does not start it
    /// over.
    pub(crate) async fn sleep(&self, run_id: &str, mut fields: Map<String, Value>) -> Answer {
        let mut take = |name: &str| fields.remove(name).unwrap_or(Value::Null);
        let name = text(&take("name"));
        let action = text(&take("action"));
        let millis = take("millis").as_f64().unwrap_or_default();
        let mut over = self.pass_of(run_id)?;
        let mut changes = self.changes.subscribe();
        let opened = format!("{action}/open");
        let wakes = match runs::journaled(&self.store, run_id, &opened)
            .await
            .map_err(failed)?
        {
            Some(wakes) => {
                self.write(run_id, |run| run.resumed())
                    .await
                    .map_err(failed)?;
                DateTimeUtc::parse(&text(&wakes))
            }
            None => {
                #[allow(clippy::cast_possible_truncation)]
                let wakes = self.now().checked_add_millis(millis as i64);
                let at = wakes.map(DateTimeUtc::format_iso).unwrap_or_default();
                let name = name.clone();
                self.write(run_id, move |run| {
                    run.step_started(&name, "sleep")?;
                    run.step_detail(&name, &at)?;
                    run.status("waiting", &format!("sleep {name}"))?;
                    run.journal(&opened, &at.into())
                })
                .await
                .map_err(failed)?;
                wakes
            }
        };
        let wakes = wakes.ok_or_else(|| format!("sleep(\"{name}\") has no time to wake at."))?;
        while wakes > self.now() {
            if !self
                .woken(run_id, &mut changes, &mut over, Some(wakes))
                .await
            {
                return Err("The pass over this run has ended.".to_owned());
            }
        }
        self.write(run_id, move |run| {
            if !run.unfinished()? {
                return Ok(());
            }
            run.step_ended(&name, "completed", None)?;
            run.resumed()?;
            run.journal(&action, &Value::Null)
        })
        .await
        .map_err(failed)?;
        Ok(Value::Null)
    }

    /// Ends what waited past its time, also of a run that nothing drives.
    pub(crate) async fn expire(&self) -> talia_store::Result<()> {
        let at = self.now().format_iso();
        let due = self
            .store
            .read(move |conn| store::past_deadline(conn, &at))
            .await?;
        for (run_id, name) in due {
            self.write(&run_id, move |run| {
                run.wait_claimed(&name, &json!({ "expired": true, "value": null }))
            })
            .await?;
        }
        Ok(())
    }

    /// A person's answer to the question `name` of a run. One that is answered
    /// or was never asked is left alone.
    pub(crate) async fn answer_question(
        &self,
        run_id: &str,
        name: &str,
        value: Value,
        sender: Sender,
    ) -> Result<(), RunError> {
        let (id, wait_name) = (run_id.to_owned(), name.to_owned());
        let Some(wait) = self
            .store
            .read(move |conn| store::wait(conn, &id, &wait_name))
            .await?
        else {
            return Ok(());
        };
        let Some(request) = wait.request_json.as_deref().map(parsed) else {
            return Ok(());
        };
        if wait.woke_json.is_some() {
            return Ok(());
        }
        // Named by this asking of the question, so every answer to it is one
        // signal.
        let signal = format!("answer:{}", wait.token);
        if let Some(problem) = answer_problem(&request, &value) {
            return Err(RunError::Input(problem));
        }
        let now = self.now();
        let value = stamped(&wait.schema_json, &value, &sender, &now.format_iso());
        if let Err(rejected) =
            talia_run_output::check(&parsed(&wait.schema_json), &talia_json::stringify(&value))
        {
            return Err(RunError::Input(format!(
                "The value does not fit what {name} waits for. {}",
                rejected.text()
            )));
        }
        let kept_until = now
            .checked_add_millis(SIGNAL_IDS_KEPT_MS)
            .map_or_else(|| now.format_iso(), DateTimeUtc::format_iso);
        let (name, token) = (name.to_owned(), wait.token);
        self.write(run_id, move |run| {
            // Asked anew since: the answer was to the other asking.
            if run.token_of(&name)?.as_deref() != Some(token.as_str()) {
                return Ok(());
            }
            if run.wait_claimed(&name, &json!({ "expired": false, "value": value }))? {
                run.signal_taken(&signal, &kept_until)?;
            }
            Ok(())
        })
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_says_who_and_when_whatever_it_claims() {
        let sender = Sender {
            label: "Phone".into(),
            session: "s1".into(),
        };
        let schema = r#"{"properties":{"answeredAt":{},"answeredBySession":{}}}"#;
        let given = json!({ "choice": "Ship", "answeredBy": "someone else" });
        assert_eq!(
            stamped(schema, &given, &sender, "2026-01-01T00:00:00.000Z"),
            json!({
                "choice": "Ship",
                "answeredBy": "Phone",
                "answeredBySession": "s1",
                "answeredAt": "2026-01-01T00:00:00.000Z",
            })
        );
        assert_eq!(stamped("{}", &given, &sender, "x"), given);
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
