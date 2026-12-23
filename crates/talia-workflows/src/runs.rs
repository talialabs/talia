//! What a run writes. Upstream: the writing half of
//! `workflows/WorkflowStore.ts`. The journal that replays a run is talia's own
//! table: upstream's is Effect's `cluster_*` tables.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_milestones::{Hub, Milestone, WorkflowNews, WorkflowRun};
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::params;
use talia_store::{FromRow, Query as _, Result, Store, WriteTx};
use tokio::sync::broadcast;

use crate::references::Reference;
use crate::signals::{self, Address, Sender, Signal, Touched};
use crate::view;

const DETAIL_KEPT: usize = 2_000;
const STEP_RESULT_KEPT: usize = 8_000;
const TITLE_KEPT: usize = 200;
const REFERENCE_TITLE_KEPT: usize = 300;
/// The journal's mark of a run that this server began. Only such a run has a
/// journal to replay; it stays when the run ends.
pub(crate) const BEGUN: &str = "run/begin";
/// The mark of a cancelled run whose agents were once asked to stop.
const CANCEL_STOP_PASS: &str = "engine/cancel-stop-pass";

/// `cutGraphemes`: at most `max` UTF-16 units, ending at a grapheme where one
/// fits.
pub(crate) fn cut(text: &str, max: usize) -> String {
    let prefix = talia_timeline::grapheme_prefix(text, max);
    if !prefix.is_empty() || max == 0 || text.is_empty() {
        return prefix;
    }
    let mut units: Vec<u16> = text.encode_utf16().take(max).collect();
    if units
        .last()
        .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
    {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

fn result_cut(text: &str) -> String {
    if text.encode_utf16().count() <= STEP_RESULT_KEPT {
        return text.to_owned();
    }
    format!("{}…", cut(text, STEP_RESULT_KEPT))
}

/// A new run's row.
pub(crate) struct Begin {
    pub(crate) workflow: String,
    pub(crate) version: f64,
    pub(crate) engine_tag: String,
    pub(crate) key: String,
    pub(crate) input: Value,
    /// The run that invoked it and the wait it sits in.
    pub(crate) parent: Option<(String, String)>,
}

/// A wait as it is opened.
pub(crate) struct Open {
    pub(crate) name: String,
    pub(crate) token: String,
    /// The channel it can also be signalled on.
    pub(crate) key: Option<String>,
    pub(crate) schema_json: String,
    /// What an inbox shows a person; only a question has one.
    pub(crate) request_json: Option<String>,
    pub(crate) deadline: Option<String>,
}

/// The pause a resume is meant for, so that it does not resume a later one.
#[derive(Clone)]
pub(crate) struct Pause {
    pub(crate) pauses: i64,
    pub(crate) updated_at: String,
}

struct Text(String);

struct Number(i64);

impl FromRow for Number {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

impl FromRow for Text {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?))
    }
}

/// Every write of one run, in one transaction, told to the lists once it is in.
pub(crate) struct Writer<'a, 'conn> {
    tx: &'a mut WriteTx<'conn>,
    run_id: &'a str,
    at: &'a str,
    changed: bool,
    /// Places in pools were given up: they go to the next in line.
    freed: bool,
    /// Other runs this one's writes woke, and what the hub is owed.
    touched: Touched,
}

/// A transition of a run that upstream tells its milestone hub (`tell` of
/// `WorkflowStore.ts`), owed once the write that made it is in.
pub(crate) struct Owed {
    run_id: String,
    /// When it happened.
    at: String,
    /// Which transition it is, for the milestone's id.
    key: String,
    news: WorkflowNews,
}

impl Owed {
    fn new(run_id: &str, at: &str, key: String, news: WorkflowNews) -> Self {
        Self {
            run_id: run_id.to_owned(),
            at: at.to_owned(),
            key,
            news,
        }
    }

    /// A question of the run, open since `opened`, closed as `resolution` says.
    fn resolved(
        run_id: &str,
        at: &str,
        name: &str,
        opened: &str,
        resolution: &'static str,
    ) -> Self {
        let key = format!("{run_id}:{name}:{opened}");
        let step = name.to_owned();
        let news = WorkflowNews::InputResolved { step, resolution };
        Self::new(run_id, at, key, news)
    }
}

/// Owes `input_resolved` when the wait that `woke` has just claimed is a
/// question (`questionClaimed`).
pub(crate) fn question_claimed(
    tx: &WriteTx<'_>,
    run_id: &str,
    name: &str,
    woke: &Value,
    at: &str,
    owed: &mut Vec<Owed>,
) -> Result<()> {
    let opened: Option<Text> = tx.first(
        "SELECT opened_at FROM workflow_waits \
         WHERE run_id = ?1 AND name = ?2 AND request_json IS NOT NULL",
        params![run_id, name],
    )?;
    let Some(Text(opened)) = opened else {
        return Ok(());
    };
    let resolution = if woke.get("withdrawn").is_some() {
        "withdrawn"
    } else if woke["expired"] == true {
        "expired"
    } else {
        "answered"
    };
    owed.push(Owed::resolved(run_id, at, name, &opened, resolution));
    Ok(())
}

/// What a question is headed: its request's title, else the wait's name.
fn question_title(name: &str, request: &str) -> String {
    let request = talia_json::parse(request).unwrap_or_default();
    match request["title"].as_str() {
        Some(title) if !talia_prims::js::trim(title).is_empty() => title.to_owned(),
        _ => name.to_owned(),
    }
}

struct Told {
    workflow: String,
    title: String,
    parent_run_id: Option<String>,
}

impl FromRow for Told {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            workflow: row.get(0)?,
            title: row.get(1)?,
            parent_run_id: row.get(2)?,
        })
    }
}

/// Hands the hub what is owed once the transaction is in, with each run as this
/// transaction leaves it.
pub(crate) fn announce(tx: &mut WriteTx<'_>, hub: Option<Arc<Hub>>, owed: Vec<Owed>) -> Result<()> {
    let Some(hub) = hub else {
        return Ok(());
    };
    let mut told = Vec::new();
    for Owed {
        run_id,
        at,
        key,
        news,
    } in owed
    {
        let run: Option<Told> = tx.first(
            "SELECT workflow, title, parent_run_id FROM workflow_runs WHERE run_id = ?1",
            params![run_id],
        )?;
        if let Some(run) = run {
            let run = WorkflowRun {
                run_id,
                workflow: run.workflow,
                title: run.title,
                parent_run_id: run.parent_run_id,
            };
            told.push(Milestone::workflow(&key, at, run, news));
        }
    }
    if !told.is_empty() {
        tx.after_commit(move || told.into_iter().for_each(|it| hub.publish(it)));
    }
    Ok(())
}

struct Question {
    name: String,
    opened_at: String,
}

impl FromRow for Question {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            name: row.get(0)?,
            opened_at: row.get(1)?,
        })
    }
}

struct Touch {
    address_json: String,
    title: String,
    url: Option<String>,
    state: Option<String>,
    steps_json: String,
}

impl FromRow for Touch {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            address_json: row.get("address_json")?,
            title: row.get("title")?,
            url: row.get("url")?,
            state: row.get("state")?,
            steps_json: row.get("steps_json")?,
        })
    }
}

struct Known(String, Option<String>);

impl FromRow for Known {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get("title")?, row.get("url")?))
    }
}

impl Writer<'_, '_> {
    /// Keeps that the run touched `reference`, from `step` or, with none, from
    /// what started it (`referenceNoted`). What says nothing new changes nothing.
    pub(crate) fn note(&mut self, step: Option<&str>, reference: &Reference) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        let address = talia_json::stringify(&reference.address);
        let title = cut(&reference.title, REFERENCE_TITLE_KEPT);
        let held: Option<Touch> = self.tx.first(
            "SELECT address_json, title, url, state, steps_json FROM workflow_run_references \
             WHERE run_id = ?1 AND kind = ?2 AND key = ?3",
            params![run_id, reference.kind, reference.key],
        )?;
        let Some(held) = held else {
            let steps: Vec<&str> = step.into_iter().collect();
            self.run(
                "INSERT INTO workflow_run_references (run_id, kind, key, address_json, title, \
                 url, state, steps_json, origin, noted_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    run_id,
                    reference.kind,
                    reference.key,
                    address,
                    title,
                    reference.url,
                    reference.state,
                    talia_json::stringify(&serde_json::json!(steps)),
                    if step.is_some() { "step" } else { "trigger" },
                    at
                ],
            )?;
            return self.subject_learned(reference, &title, reference.url.as_deref());
        };
        let mut steps: Vec<String> = serde_json::from_str(&held.steps_json).unwrap_or_default();
        let steps_json = match step {
            Some(step) if !steps.iter().any(|held| held == step) => {
                steps.push(step.to_owned());
                talia_json::stringify(&serde_json::json!(steps))
            }
            _ => held.steps_json.clone(),
        };
        let title = if title.is_empty() {
            held.title.clone()
        } else {
            title
        };
        let url = reference.url.clone().or_else(|| held.url.clone());
        let state = reference.state.clone().or_else(|| held.state.clone());
        // A look every minute must cost no list.
        if address == held.address_json
            && title == held.title
            && url == held.url
            && state == held.state
            && steps_json == held.steps_json
        {
            return Ok(());
        }
        self.run(
            "UPDATE workflow_run_references SET address_json = ?1, title = ?2, url = ?3, \
             state = ?4, steps_json = ?5 WHERE run_id = ?6 AND kind = ?7 AND key = ?8",
            params![
                address,
                title,
                url,
                state,
                steps_json,
                run_id,
                reference.kind,
                reference.key
            ],
        )?;
        self.subject_learned(reference, &title, url.as_deref())
    }

    /// The subject is also among what the run touched: a touch that learns its
    /// title or web address teaches them to the subject the lists show.
    fn subject_learned(
        &mut self,
        reference: &Reference,
        title: &str,
        url: Option<&str>,
    ) -> Result<()> {
        let run_id = self.run_id;
        let found: Option<Text> = self.tx.first(
            "SELECT subject_json FROM workflow_runs \
             WHERE run_id = ?1 AND subject_kind = ?2 AND subject_key = ?3",
            params![run_id, reference.kind, reference.key],
        )?;
        let Some(Ok(mut subject)) = found.map(|found| talia_json::parse(&found.0)) else {
            return Ok(());
        };
        let held = subject.clone();
        if !title.is_empty() {
            subject["title"] = cut(title, TITLE_KEPT).into();
        }
        if subject["url"].is_null() {
            subject["url"] = url.into();
        }
        if subject == held {
            return Ok(());
        }
        self.run(
            "UPDATE workflow_runs SET subject_url = ?1, subject_json = ?2 WHERE run_id = ?3",
            params![
                subject["url"].as_str(),
                talia_json::stringify(&subject),
                run_id
            ],
        )?;
        Ok(())
    }

    /// Says the run is about `subject` (`runSubject`).
    pub(crate) fn about(&mut self, subject: &Reference) -> Result<()> {
        let run_id = self.run_id;
        // What a step already learned of it stands in for what was not said.
        let known: Option<Known> = self.tx.first(
            "SELECT title, url FROM workflow_run_references \
             WHERE run_id = ?1 AND kind = ?2 AND key = ?3",
            params![run_id, subject.kind, subject.key],
        )?;
        let title = match &known {
            Some(known) if subject.title.is_empty() => &known.0,
            _ => &subject.title,
        };
        let url = subject.url.clone().or_else(|| known.as_ref()?.1.clone());
        let kept = serde_json::json!({
            "kind": subject.kind,
            "key": subject.key,
            "address": subject.address,
            "title": cut(title, TITLE_KEPT),
            "url": url,
        });
        self.run(
            "UPDATE workflow_runs SET subject_kind = ?1, subject_key = ?2, subject_url = ?3, \
             subject_json = ?4 WHERE run_id = ?5",
            params![
                subject.kind,
                subject.key,
                url,
                talia_json::stringify(&kept),
                run_id
            ],
        )?;
        self.note(None, subject)
    }

    fn run(&mut self, sql: &str, params: impl talia_store::rusqlite::Params) -> Result<usize> {
        let changed = self.tx.run(sql, params)?;
        self.changed |= changed > 0;
        Ok(changed)
    }

    /// Owes the hub `news` of this run under `key`.
    fn owe(&mut self, key: String, news: WorkflowNews) {
        let owed = Owed::new(self.run_id, self.at, key, news);
        self.touched.1.push(owed);
    }

    /// Writes the run's row; a start under a key that has its run changes
    /// nothing.
    pub(crate) fn begin(&mut self, run: &Begin) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let inserted = self.run(
            "INSERT INTO workflow_runs (run_id, workflow, version, engine_tag, idempotency_key, \
             title, status, input_json, started_at, updated_at, parent_run_id, parent_wait) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', ?7, ?8, ?8, ?9, ?10) \
             ON CONFLICT DO NOTHING",
            params![
                run_id,
                run.workflow,
                run.version,
                run.engine_tag,
                run.key,
                format!("{} {}", run.workflow, run.key),
                talia_json::stringify(&run.input),
                at,
                run.parent.as_ref().map(|parent| &parent.0),
                run.parent.as_ref().map(|parent| &parent.1),
            ],
        )? > 0;
        if inserted {
            self.journal(BEGUN, &Value::Null)?;
            self.owe(run_id.to_owned(), WorkflowNews::Started);
        }
        Ok(inserted)
    }

    pub(crate) fn journal(&mut self, action: &str, value: &Value) -> Result<()> {
        let run_id = self.run_id;
        self.tx.run(
            "INSERT INTO talia_workflow_journal (run_id, action, value_json) VALUES (?1, ?2, ?3) \
             ON CONFLICT (run_id, action) DO UPDATE SET value_json = excluded.value_json",
            params![run_id, action, talia_json::stringify(value)],
        )?;
        Ok(())
    }

    /// Stops the run at what `detail` says; `false` when it is paused or over.
    pub(crate) fn paused(&mut self, detail: &str, held: Option<bool>) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let reason = cut(detail, DETAIL_KEPT);
        let paused = self.run(
            "UPDATE workflow_runs SET status = 'paused', detail = ?1, pauses = pauses + 1, \
             held = COALESCE(?2, held), updated_at = ?3 \
             WHERE run_id = ?4 AND ended_at IS NULL AND status != 'paused'",
            params![reason, held.map(i64::from), at, run_id],
        )? > 0;
        if paused {
            let reason = reason.to_string();
            self.owe(format!("{run_id}:{at}"), WorkflowNews::Paused { reason });
            // Nothing of a paused run goes on, so the places it holds go to the
            // next in line.
            self.freed |= self.run(
                "UPDATE workflow_pool_places SET state = 'away' \
                 WHERE run_id = ?1 AND state IN ('held', 'back')",
                params![run_id],
            )? > 0;
        }
        Ok(paused)
    }

    /// Takes the pause off; with `pause`, only if it is still that one.
    pub(crate) fn unpaused(&mut self, pause: Option<&Pause>) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let resumed = self.run(
            "UPDATE workflow_runs SET status = 'running', detail = NULL, updated_at = ?1 \
             WHERE run_id = ?2 AND ended_at IS NULL AND status = 'paused' \
             AND (?3 IS NULL OR (pauses = ?3 AND updated_at = ?4))",
            params![
                at,
                run_id,
                pause.map(|pause| pause.pauses),
                pause.map(|pause| pause.updated_at.clone()),
            ],
        )? > 0;
        if resumed {
            self.owe(format!("{run_id}:{at}"), WorkflowNews::Resumed);
        }
        Ok(resumed)
    }

    /// A person resumed it: it waits for no one any more.
    pub(crate) fn unheld(&mut self) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        self.run(
            "UPDATE workflow_runs SET held = 0, updated_at = ?1 \
             WHERE run_id = ?2 AND ended_at IS NULL AND status != 'paused'",
            params![at, run_id],
        )?;
        // Places given back to it are its own again.
        self.run(
            "UPDATE workflow_pool_places SET state = 'held' \
             WHERE run_id = ?1 AND state = 'back'",
            params![run_id],
        )?;
        Ok(())
    }

    /// Delivers to the open wait `name` what was sent before it opened.
    pub(crate) fn deliver_early(&mut self, name: &str, passed: &[String]) -> Result<()> {
        let at = DateTimeUtc::parse(self.at).unwrap_or_default();
        let owed = &mut self.touched.1;
        signals::deliver_early(self.tx, at, self.run_id, name, passed, owed)
    }

    /// Keeps again the signal that woke `name`, if a kept one did: its id.
    pub(crate) fn put_back(&mut self, name: &str) -> Result<Option<String>> {
        signals::put_back(self.tx, self.run_id, name)
    }

    /// Tells the run that invoked this one, if one did, how it ended.
    fn tell_parent(&mut self, status: &str, detail: Option<&str>, result: &Value) -> Result<()> {
        let run_id = self.run_id;
        let parent: Option<Parent> = self.tx.first(
            "SELECT parent_run_id, parent_wait FROM workflow_runs \
             WHERE run_id = ?1 AND parent_run_id IS NOT NULL AND parent_wait IS NOT NULL",
            params![run_id],
        )?;
        let Some(Parent(parent, wait)) = parent else {
            return Ok(());
        };
        let mut value = json!({ "outcome": status, "value": result });
        if let Some(detail) = detail {
            value["reason"] = detail.into();
        }
        let signal = Signal {
            address: Address::Run {
                run_id: parent,
                wait,
            },
            value,
            id: format!("{run_id}/ended"),
            ttl_ms: None,
            forever: false,
            sender: Sender::default(),
            question: None,
            grant: false,
        };
        let at = DateTimeUtc::parse(self.at).unwrap_or_default();
        // A parent whose wait does not take it goes on waiting, as upstream's.
        let _ = signals::send(self.tx, at, &signal, &mut self.touched)?;
        Ok(())
    }

    /// Records how the run ended; `false` when it had ended some other way.
    pub(crate) fn ended(
        &mut self,
        status: &str,
        detail: Option<&str>,
        result: &Value,
    ) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let value = result;
        let result = talia_json::stringify(result);
        let ended = self.run(
            "UPDATE workflow_runs SET status = ?1, detail = ?2, result_json = ?3, pauses = 0, \
             updated_at = ?4, ended_at = ?4, \
             input_json = CASE WHEN ?1 = 'skipped' AND parent_run_id IS NULL THEN NULL \
             ELSE input_json END \
             WHERE run_id = ?5 AND ended_at IS NULL",
            params![status, detail, result, at, run_id],
        )? > 0;
        // The questions nobody has answered go with the run.
        let unanswered: Vec<Question> = self.tx.all(
            "SELECT name, opened_at FROM workflow_waits \
             WHERE run_id = ?1 AND request_json IS NOT NULL AND signalled_at IS NULL \
             ORDER BY rowid",
            params![run_id],
        )?;
        self.run(
            "DELETE FROM workflow_waits WHERE run_id = ?1",
            params![run_id],
        )?;
        if !ended {
            return Ok(false);
        }
        for Question { name, opened_at } in unanswered {
            let owed = Owed::resolved(run_id, at, &name, &opened_at, "cancelled");
            self.touched.1.push(owed);
        }
        let news = WorkflowNews::Ended {
            outcome: status.to_owned(),
            detail: detail.map(str::to_owned),
        };
        self.owe(run_id.to_owned(), news);
        self.tell_parent(status, detail, value)?;
        if let Some(preview) = view::preview(&result) {
            self.run(
                "INSERT INTO workflow_run_result_previews (run_id, preview_json) VALUES (?1, ?2)",
                params![run_id, preview],
            )?;
        }
        self.freed |= self.run(
            "DELETE FROM workflow_pool_places WHERE run_id = ?1",
            params![run_id],
        )? > 0;
        // No replay comes after the end.
        self.tx.run(
            "DELETE FROM talia_workflow_journal WHERE run_id = ?1 AND action != ?2",
            params![run_id, BEGUN],
        )?;
        Ok(true)
    }

    pub(crate) fn title(&mut self, title: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_runs SET title = ?1 WHERE run_id = ?2",
            params![cut(title, TITLE_KEPT), run_id],
        )?;
        Ok(())
    }

    pub(crate) fn tags(&mut self, tags: &Value) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_runs SET tags_json = ?1 WHERE run_id = ?2",
            params![talia_json::stringify(tags), run_id],
        )?;
        Ok(())
    }

    /// A try of the step `name` begins.
    pub(crate) fn step_started(&mut self, name: &str, kind: &str) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        self.run(
            "INSERT INTO workflow_steps (run_id, name, kind, status, attempts, started_at) \
             VALUES (?1, ?2, ?3, 'running', 1, ?4) \
             ON CONFLICT (run_id, name) DO UPDATE SET status = 'running', attempts = attempts + 1, \
             detail = NULL, ended_at = NULL, started_at = excluded.started_at",
            params![run_id, name, kind, at],
        )?;
        Ok(())
    }

    /// The try under way was cut off, not tried and failed.
    pub(crate) fn step_cut_off(&mut self, name: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_steps SET attempts = attempts - 1 \
             WHERE run_id = ?1 AND name = ?2 AND status = 'running' AND attempts > 0",
            params![run_id, name],
        )?;
        Ok(())
    }

    pub(crate) fn step_ended(
        &mut self,
        name: &str,
        status: &str,
        detail: Option<&str>,
    ) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        self.run(
            "UPDATE workflow_steps SET status = ?1, detail = ?2, ended_at = ?3 \
             WHERE run_id = ?4 AND name = ?5",
            params![
                status,
                detail.map(|detail| cut(detail, DETAIL_KEPT)),
                at,
                run_id,
                name
            ],
        )?;
        // A step that finished is progress: the next pause is the first in a
        // row again. A step beside the one that failed is no progress past it.
        if status == "completed" {
            self.run(
                "UPDATE workflow_runs SET pauses = 0 \
                 WHERE run_id = ?1 AND ended_at IS NULL AND status != 'paused'",
                params![run_id],
            )?;
        }
        Ok(())
    }

    /// What the step returned, for a person reading the run.
    pub(crate) fn step_result(&mut self, name: &str, value: &Value) -> Result<()> {
        let run_id = self.run_id;
        let full = talia_json::stringify(value);
        let kept = if full.encode_utf16().count() <= STEP_RESULT_KEPT {
            full
        } else {
            talia_json::stringify(&Value::String(result_cut(&full)))
        };
        self.run(
            "UPDATE workflow_steps SET result_json = ?1, said = NULL \
             WHERE run_id = ?2 AND name = ?3",
            params![kept, run_id, name],
        )?;
        Ok(())
    }

    /// Whether the run has not ended.
    pub(crate) fn unfinished(&mut self) -> Result<bool> {
        let run_id = self.run_id;
        let open: Option<Text> = self.tx.first(
            "SELECT run_id FROM workflow_runs WHERE run_id = ?1 AND ended_at IS NULL",
            params![run_id],
        )?;
        Ok(open.is_some())
    }

    /// Says what the run waits for, unless it is paused or over.
    pub(crate) fn status(&mut self, status: &str, detail: &str) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        self.run(
            "UPDATE workflow_runs SET status = ?1, detail = ?2, updated_at = ?3 \
             WHERE run_id = ?4 AND ended_at IS NULL AND status != 'paused'",
            params![status, detail, at, run_id],
        )?;
        Ok(())
    }

    /// The run is `waiting` on the first of its waits that is still open, or
    /// `running` when it has none.
    pub(crate) fn resumed(&mut self) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        self.run(
            "WITH out AS (
               SELECT CASE
                   WHEN kind IN ('agent', 'sleep') THEN kind || ' ' || name
                   WHEN kind = 'queue' THEN 'queue ' || COALESCE(detail, name)
                   ELSE name
                 END AS detail
               FROM workflow_steps
               WHERE run_id = ?1 AND status = 'running'
                 AND kind IN ('wait', 'ask', 'agent', 'sleep', 'queue')
               ORDER BY started_at, rowid LIMIT 1
             )
             UPDATE workflow_runs
             SET status = CASE WHEN EXISTS (SELECT 1 FROM out) THEN 'waiting' ELSE 'running' END,
                 detail = (SELECT detail FROM out), updated_at = ?2
             WHERE run_id = ?1 AND ended_at IS NULL AND status != 'paused'",
            params![run_id, at],
        )?;
        Ok(())
    }

    pub(crate) fn step_detail(&mut self, name: &str, detail: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_steps SET detail = ?1 WHERE run_id = ?2 AND name = ?3",
            params![cut(detail, DETAIL_KEPT), run_id, name],
        )?;
        Ok(())
    }

    /// Opens a wait; `false` when it is open already or the run is over.
    pub(crate) fn wait_opened(&mut self, wait: &Open) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let opened = self.run(
            "INSERT INTO workflow_waits (run_id, name, workflow, token, key, schema_json, \
             request_json, deadline, opened_at) \
             SELECT run_id, ?2, workflow, ?3, ?4, ?5, ?6, ?7, ?8 FROM workflow_runs \
             WHERE run_id = ?1 AND ended_at IS NULL \
             ON CONFLICT (run_id, name) DO NOTHING",
            params![
                run_id,
                wait.name,
                wait.token,
                wait.key,
                wait.schema_json,
                wait.request_json,
                wait.deadline,
                at
            ],
        )? > 0;
        if opened && let Some(request) = &wait.request_json {
            let news = WorkflowNews::NeedsInput {
                step: wait.name.to_string(),
                question: question_title(&wait.name, request),
            };
            self.owe(format!("{run_id}:{}:{at}", wait.name), news);
        }
        Ok(opened)
    }

    /// Ends the wait with `woke`; `false` when something else did already.
    pub(crate) fn wait_claimed(&mut self, name: &str, woke: &Value) -> Result<bool> {
        let (run_id, at) = (self.run_id, self.at);
        let claimed = self.run(
            "UPDATE workflow_waits SET signalled_at = ?1, woke_json = ?2 \
             WHERE run_id = ?3 AND name = ?4 AND signalled_at IS NULL",
            params![at, talia_json::stringify(woke), run_id, name],
        )? > 0;
        if claimed {
            question_claimed(self.tx, run_id, name, woke, at, &mut self.touched.1)?;
        }
        Ok(claimed)
    }

    /// What woke it could not be read: the wait is open again under `token`.
    pub(crate) fn wait_reopened(&mut self, name: &str, token: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_waits SET token = ?1, signalled_at = NULL, woke_json = NULL \
             WHERE run_id = ?2 AND name = ?3",
            params![token, run_id, name],
        )?;
        Ok(())
    }

    pub(crate) fn wait_closed(&mut self, name: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "DELETE FROM workflow_waits WHERE run_id = ?1 AND name = ?2",
            params![run_id, name],
        )?;
        Ok(())
    }

    /// Steps still running when the run is cancelled, but for `except`: those
    /// with no turn to stop, and those whose turn is `stopped` (the step, its
    /// thread and its turn). Only with `agents` an agent step is closed: a
    /// start under way can still give it a turn.
    pub(crate) fn steps_cancelled(
        &mut self,
        except: &str,
        stopped: &[(String, String, Option<String>)],
        agents: bool,
    ) -> Result<()> {
        let (run_id, at) = (self.run_id, self.at);
        let stopped = talia_json::stringify(&json!(stopped));
        self.run(
            "UPDATE workflow_steps SET status = 'failed', detail = 'cancelled', ended_at = ?1 \
             WHERE run_id = ?2 AND status = 'running' AND name != ?3 AND ( \
               (thread_id IS NULL AND (kind != 'agent' OR ?4)) \
               OR (?4 AND EXISTS ( \
                 SELECT 1 FROM json_each(?5) AS stopped \
                 WHERE workflow_steps.name = json_extract(stopped.value, '$[0]') \
                   AND thread_id = json_extract(stopped.value, '$[1]') \
                   AND turn_id IS json_extract(stopped.value, '$[2]'))))",
            params![at, run_id, except, agents, stopped],
        )?;
        // The cleanup of a cancelled run waits for one pass over its agents.
        if agents {
            self.run(
                "INSERT INTO workflow_marks (run_id, name, count) \
                 SELECT ?1, ?2, 1 WHERE EXISTS ( \
                   SELECT 1 FROM workflow_steps \
                   WHERE run_id = ?1 AND kind = 'agent' AND status = 'running') \
                 ON CONFLICT (run_id, name) DO NOTHING",
                params![run_id, CANCEL_STOP_PASS],
            )?;
        }
        Ok(())
    }

    /// Records the thread and the turn an agent step works in.
    pub(crate) fn step_thread(
        &mut self,
        name: &str,
        thread: &str,
        environment: Option<&str>,
        turn: &str,
    ) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_steps SET thread_id = ?1, environment_id = ?2, turn_id = ?3 \
             WHERE run_id = ?4 AND name = ?5",
            params![thread, environment, turn, run_id, name],
        )?;
        Ok(())
    }

    /// What an agent said beside what it returned.
    pub(crate) fn step_said(&mut self, name: &str, said: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_steps SET said = ?1 WHERE run_id = ?2 AND name = ?3",
            params![cut(said, STEP_RESULT_KEPT), run_id, name],
        )?;
        Ok(())
    }

    /// What the engine itself looks at to end the wait `name`.
    pub(crate) fn wait_watches(&mut self, name: &str, watch: &str) -> Result<()> {
        let run_id = self.run_id;
        self.run(
            "UPDATE workflow_waits SET watch_json = ?1 WHERE run_id = ?2 AND name = ?3",
            params![watch, run_id, name],
        )?;
        Ok(())
    }

    /// Counts an arrival at the mark `name`, from 1.
    pub(crate) fn mark(&mut self, name: &str) -> Result<i64> {
        let run_id = self.run_id;
        self.run(
            "INSERT INTO workflow_marks (run_id, name, count) VALUES (?1, ?2, 1) \
             ON CONFLICT (run_id, name) DO UPDATE SET count = count + 1",
            params![run_id, name],
        )?;
        let count: Option<Number> = self.tx.first(
            "SELECT count FROM workflow_marks WHERE run_id = ?1 AND name = ?2",
            params![run_id, name],
        )?;
        Ok(count.map_or(1, |count| count.0))
    }
}

/// Writes `work` for the run `run_id` at `at`, and tells `changes` of it.
pub(crate) async fn write<T: Send + 'static>(
    store: &Store,
    changes: &broadcast::Sender<String>,
    hub: Option<Arc<Hub>>,
    run_id: &str,
    at: String,
    work: impl FnOnce(&mut Writer<'_, '_>) -> Result<T> + Send + 'static,
) -> Result<(T, bool)> {
    let changes = changes.clone();
    let run_id = run_id.to_owned();
    store
        .write(move |tx| -> Result<(T, bool)> {
            let mut writer = Writer {
                tx,
                run_id: &run_id,
                at: &at,
                changed: false,
                freed: false,
                touched: Touched::default(),
            };
            let result = work(&mut writer)?;
            let Touched(mut told, owed) = std::mem::take(&mut writer.touched);
            if writer.changed {
                told.push(run_id.clone());
            }
            let freed = writer.freed;
            tell(writer.tx, changes, told);
            announce(writer.tx, hub, owed)?;
            Ok((result, freed))
        })
        .await
}

/// Tells `changes` of `runs` once the transaction is in.
pub(crate) fn tell(tx: &mut WriteTx<'_>, changes: broadcast::Sender<String>, runs: Vec<String>) {
    if !runs.is_empty() {
        tx.after_commit(move || {
            for run_id in runs {
                // No watcher is no one to tell.
                let _ = changes.send(run_id);
            }
        });
    }
}

struct Parent(String, String);

impl FromRow for Parent {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self(row.get(0)?, row.get(1)?))
    }
}

/// Makes the journal's table, which only talia has.
pub(crate) async fn prepare(store: &Store) -> Result<()> {
    store
        .write(|tx| -> Result<()> {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS talia_workflow_journal (\
                 run_id TEXT NOT NULL, action TEXT NOT NULL, value_json TEXT NOT NULL, \
                 PRIMARY KEY (run_id, action))",
            )?;
            Ok(())
        })
        .await
}

/// What `action` of the run returned, when it has happened.
pub(crate) async fn journaled(store: &Store, run_id: &str, action: &str) -> Result<Option<Value>> {
    let (run_id, action) = (run_id.to_owned(), action.to_owned());
    store
        .read(move |conn| -> Result<_> {
            let held: Option<Text> = conn.first(
                "SELECT value_json FROM talia_workflow_journal WHERE run_id = ?1 AND action = ?2",
                params![run_id, action],
            )?;
            Ok(held.and_then(|held| talia_json::parse(&held.0).ok()))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::cut;

    #[test]
    fn a_cut_splits_no_character() {
        assert_eq!(cut("abc", 2), "ab");
        // A character of two UTF-16 units is kept whole or not at all.
        assert_eq!(cut("a😀", 2), "a");
        assert_eq!(cut("😀", 1), "");
        assert_eq!(cut("", 5), "");
    }
}
