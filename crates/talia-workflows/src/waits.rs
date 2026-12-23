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

use crate::engine::Engine;
use crate::host::Answer;
use crate::runs::{self, Open};
use crate::signals::TAKEN;
use crate::{signals, store};

/// The token of one asking, which upstream's engine makes of the workflow, the
/// run and the name it waits under (`DurableDeferred.token`).
pub(crate) fn token(engine_tag: &str, run_id: &str, waited: &str) -> String {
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

/// Whether a wait goes on being looked at.
enum Looked {
    Woken(Value),
    Waits(Option<DateTimeUtc>),
    Expired,
}

/// The longest one rest towards a time. The timer stands still while a laptop
/// is suspended and the time does not, so the clock is read again.
const LONGEST_REST: Duration = Duration::from_secs(60);

impl Engine {
    /// Ends when the pass of the run that is under way does.
    fn pass_of(&self, run_id: &str) -> Result<watch::Receiver<()>, String> {
        self.pass_over(run_id)
            .ok_or_else(|| "The pass over this run has ended.".to_owned())
    }

    /// Waits until the run may have changed or `until` may have come; `false`
    /// when the pass that asks is over.
    async fn woken(
        &self,
        run_id: &str,
        changes: &mut broadcast::Receiver<String>,
        over: &mut watch::Receiver<()>,
        until: Option<DateTimeUtc>,
    ) -> bool {
        let rest = until.map(|until| {
            let left = until.millis() - self.now().millis();
            Duration::from_millis(u64::try_from(left).unwrap_or_default().max(1)).min(LONGEST_REST)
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
        // A queue for a place in a pool; only the pool ends it.
        let pool = take("pool");
        // What the engine itself looks at to end this wait.
        let watch = take("watch");
        let watch = (!watch.is_null()).then(|| talia_json::stringify(&watch));
        let pool = pool["name"].as_str().zip(pool["size"].as_i64());
        let pool = pool.map(|(name, size)| (name.to_owned(), size));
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
        let queued = pool.as_ref().map(|(name, _)| name.clone());
        self.write(run_id, move |run| {
            let opened = run.wait_opened(&open)?;
            if let Some(watch) = &watch {
                run.wait_watches(&open.name, watch)?;
            }
            if opened {
                run.step_started(&open.name, &kind)?;
                let Some(pool) = queued else {
                    run.status("waiting", &open.name)?;
                    return run.deliver_early(&open.name, &[]);
                };
                run.step_detail(&open.name, &pool)?;
                run.status("waiting", &format!("queue {pool}"))
            } else {
                // A resumed run says again what it waits for.
                run.resumed()
            }
        })
        .await
        .map_err(failed)?;
        // Asked again on every pass: a crash may have come before the pool was.
        if let Some((pool, size)) = pool {
            self.place_asked(run_id, &name, pool, size)
                .await
                .map_err(failed)?;
        }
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
        let mut passed: Vec<String> = serde_json::from_value(take("passed")).unwrap_or_default();
        let tag = self.engine_tag(run_id).await?;
        let token = token(&tag, run_id, &format!("wait/{name}/again/{again}"));
        self.write(run_id, move |run| {
            passed.extend(run.put_back(&name)?);
            run.wait_reopened(&name, &token)?;
            run.step_detail(&name, &problem)?;
            run.deliver_early(&name, &passed)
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
        let mut woke = take("woke");
        if let Some(woke) = woke.as_object_mut() {
            woke.remove(TAKEN);
        }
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

    /// Ends what waited past its time, also of a run that nothing drives, and
    /// drops the signals nothing took.
    pub(crate) async fn expire(&self) -> talia_store::Result<()> {
        let now = self.now();
        self.store
            .write(move |tx| signals::expire_mail(tx, now))
            .await?;
        let at = now.format_iso();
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
}
