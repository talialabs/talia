//! The whole service over the threads of `tests/upstream/worlds.mjs`, step by
//! step as upstream ran them.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
use talia_kernel::testing::{CountingUuids, FakeSink};
use talia_kernel::{Env, PullRequestMerge, Reactor};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, Run, StoredEvent, ThreadId, Timestamp,
};
use talia_prims::ManualClock;
use talia_settlement::{Candidate, QuietRun, Services, Settlement, candidates};
use talia_store::Json;
use tokio::sync::mpsc;

use crate::support::{
    Database, Folders, Lookup, Pulls, Recorded, Settings, Terminals, WithEffects,
};

fn fixture() -> Result<Value> {
    Ok(serde_json::from_str(include_str!(
        "../fixtures/worlds.json"
    ))?)
}

fn millis(time: Option<Option<Timestamp>>) -> Option<i64> {
    time.flatten().map(Timestamp::epoch_millis)
}

/// A candidate with the keys and forms of upstream's record.
fn record(candidate: &Candidate) -> Result<Value> {
    let thread = &candidate.thread;
    let facts = &candidate.facts;
    let delegated = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        || matches!(thread.delegated_from, Some(Some(_)));
    Ok(json!({
        "id": thread.id,
        "createdAt": facts.created_at,
        "updatedAt": thread.updated_at.epoch_millis(),
        "projectId": thread.project_id,
        "branch": thread.branch,
        "worktreePath": thread.worktree_path,
        "archivedAt": thread.archived_at.map(Timestamp::epoch_millis),
        "settledOverride": thread.settled_override,
        "pinnedAt": millis(thread.pinned_at),
        "autoSettleDisabledAt": millis(thread.auto_settle_disabled_at),
        "snoozedUntil": facts.snoozed_until,
        "snoozedAt": facts.snoozed_at,
        "lastSnoozeWakeAt": facts.last_snooze_wake_at,
        "delegated": delegated,
        "latestRunId": facts.latest_run_id,
        "status": facts.latest_status.map_or("idle", |status| status.as_str()),
        "latestRunRequestedAt": facts.latest_run_requested_at,
        "latestRunStartedAt": facts.latest_run_started_at,
        "latestRunCompletedAt": facts.latest_run_completed_at,
        "latestUserMessageAt": facts.latest_user_message_at,
        "latestResumingMessageAt": facts.latest_resuming_message_at,
        "latestRunQuiet": candidate.quiet == QuietRun::Yes,
        "pendingGuestMessageCount": facts.pending_guest_messages,
        "pendingBackgroundTasks": serde_json::to_value(&facts.pending_background_tasks)?,
    }))
}

/// A dispatched command as the upstream script wrote it down.
fn dispatched(command: &Command) -> Result<Lookup> {
    let Command::Client(client) = command else {
        anyhow::bail!("an internal command");
    };
    let ClientCommand::ThreadAutoSettle(auto) = client.as_ref() else {
        anyhow::bail!("another command: {client:?}");
    };
    let id = auto.command_id.to_string();
    let (id, _uuid) = id.rsplit_once(':').context("a uuid at the end")?;
    let mut record = Lookup::from([
        ("type".to_owned(), json!("thread.auto-settle")),
        ("commandId".to_owned(), json!(id)),
        ("threadId".to_owned(), json!(auto.thread_id)),
        (
            "snapshotAt".to_owned(),
            json!(auto.snapshot_at.epoch_millis()),
        ),
    ]);
    if let Some(settled_at) = auto.settled_at {
        record.insert(
            "settledAt".to_owned(),
            json!(settled_at.map(Timestamp::epoch_millis)),
        );
    }
    Ok(record)
}

/// Upstream dispatched and looked up concurrently; only what counts.
fn sorted(mut records: Vec<Lookup>) -> Vec<Lookup> {
    records.sort_by_cached_key(|record| format!("{record:?}"));
    records
}

fn expected(step: &Value, key: &str) -> Result<Vec<Lookup>> {
    let list = step.get(key).cloned().unwrap_or_else(|| json!([]));
    Ok(sorted(serde_json::from_value(list)?))
}

struct World {
    database: Database,
    service: Settlement,
    clock: ManualClock,
    dispatcher: Arc<Recorded>,
    settings: Arc<Settings>,
    pulls: Arc<Pulls>,
    merges: mpsc::UnboundedSender<PullRequestMerge>,
    refreshes: mpsc::UnboundedSender<()>,
}

impl World {
    async fn new(world: &Value, database: &Value, now: i64) -> Result<Self> {
        let database = Database::new(&database["tables"]).await?;
        let clock = ManualClock::at(now);
        let dispatcher = Arc::new(Recorded::default());
        let settings = Arc::new(Settings::new(&world["settings"])?);
        let (merges, merged) = mpsc::unbounded_channel();
        let (refreshes, refreshed) = mpsc::unbounded_channel();
        let pulls = Arc::new(Pulls::new(world, merged, refreshed));
        let folders = world["projects"]
            .as_array()
            .context("projects")?
            .iter()
            .filter_map(|project| {
                Some((
                    project["id"].as_str()?.to_owned(),
                    project["workspaceRoot"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let busy = serde_json::from_value(world["busyTerminals"].clone())?;
        let service = Settlement::new(Services {
            store: Need::ready(Arc::new(database.store.clone())),
            env: Need::ready(Arc::new(Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(CountingUuids::default()),
            })),
            reads: Need::ready(Arc::new(WithEffects::default())),
            sink: Need::ready(Arc::new(FakeSink::default())),
            dispatcher: Need::ready(dispatcher.clone()),
            settings: Need::ready(settings.clone()),
            projects: Want::ready(Arc::new(Folders(folders))),
            terminals: Want::ready(Arc::new(Terminals(busy))),
            shells: Want::absent(),
            pull_requests: Want::ready(pulls.clone()),
            scripts: Want::absent(),
            imported: Want::absent(),
        });
        Ok(Self {
            database,
            service,
            clock,
            dispatcher,
            settings,
            pulls,
            merges,
            refreshes,
        })
    }

    /// Lets every task take what it was sent, waits for the sweeps, and for
    /// the minute's timer to be set again.
    async fn quiet(&self) -> Result<()> {
        for _ in 0..3 {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            self.service.drain().await;
        }
        for _ in 0..10_000 {
            if self.clock.sleepers() > 0 {
                return Ok(());
            }
            tokio::task::yield_now().await;
            self.service.drain().await;
        }
        anyhow::bail!("the minute's timer was not set again")
    }

    fn taken(&self) -> Result<(Vec<Lookup>, Vec<Lookup>)> {
        let commands: Result<Vec<_>> = self.dispatcher.take().iter().map(dispatched).collect();
        Ok((sorted(commands?), sorted(self.pulls.take())))
    }

    fn check(&self, step: &Value, at: &str) -> Result<()> {
        let (commands, lookups) = self.taken()?;
        let wanted = expected(step, "dispatched")?;
        ensure!(
            commands == wanted,
            "{at}: dispatched {commands:#?}\nupstream {wanted:#?}"
        );
        let wanted = expected(step, "lookups")?;
        ensure!(
            lookups == wanted,
            "{at}: asked {lookups:#?}\nupstream {wanted:#?}"
        );
        Ok(())
    }

    /// The run of a recorded event, as the loaded tables hold it.
    async fn run_updated(&self, event: &Value) -> Result<StoredEvent> {
        let id = event["runId"].as_str().context("a run id")?.to_owned();
        let run = self
            .database
            .store
            .read(move |conn| {
                Ok::<_, talia_store::Error>(conn.query_row(
                    "SELECT payload_json FROM orchestration_v2_projection_runs WHERE run_id = ?",
                    [id],
                    |row| row.get::<_, Json<Run>>(0),
                )?)
            })
            .await?
            .0;
        let thread =
            ThreadId::try_from(event["threadId"].as_str().context("a thread")?.to_owned())?;
        let draft = EventDraft::new(
            thread,
            Timestamp::UNIX_EPOCH,
            EventBody::RunUpdated(Box::new(run)),
        );
        Ok(StoredEvent {
            sequence: 1,
            command_id: None,
            event: draft.with_id("event:1".to_owned().try_into()?),
        })
    }
}

async fn play(world: &Value, database: &Value, now: i64) -> Result<()> {
    let name = world["name"].as_str().context("a name")?;
    let running = World::new(world, database, now).await?;
    let read = running
        .database
        .store
        .read(|conn| candidates(conn, None))
        .await?;
    let records: Result<Vec<Value>> = read.iter().map(record).collect();
    let wanted = database["candidates"].as_array().context("candidates")?;
    for (ours, theirs) in records?.iter().zip(wanted) {
        ensure!(ours == theirs, "{name}: read {ours:#}\nupstream {theirs:#}");
    }
    ensure!(
        read.len() == wanted.len(),
        "{name}: {} candidates",
        read.len()
    );
    // One thread alone reads as it does among all.
    if let Some(first) = read.first() {
        let id = first.thread.id.clone();
        let alone = running
            .database
            .store
            .read(move |conn| candidates(conn, Some(&id)))
            .await?;
        ensure!(alone.len() == 1, "{name}: one thread");
        ensure!(
            record(&alone[0])? == record(first)?,
            "{name}: the thread alone"
        );
    }

    running.service.start();
    for (number, step) in world["steps"]
        .as_array()
        .context("steps")?
        .iter()
        .enumerate()
    {
        let at = format!("{name}, step {number} ({})", step["step"]);
        match step["step"].as_str() {
            Some("start") => {}
            Some("write") => {
                running.database.load(&step["tables"]).await?;
                for event in step["events"].as_array().context("events")? {
                    let stored = running.run_updated(event).await?;
                    running
                        .service
                        .handle(&stored)
                        .await
                        .map_err(|error| anyhow::anyhow!("{error}"))?;
                }
            }
            Some("merge") => {
                let merge = &step["merge"];
                running.merges.send(PullRequestMerge {
                    project_id: merge["projectId"]
                        .as_str()
                        .context("a project")?
                        .to_owned()
                        .try_into()?,
                    repository: merge["repository"]
                        .as_str()
                        .context("a repository")?
                        .to_owned(),
                    number: merge["number"].as_u64().context("a number")?,
                    merged_at: merge["mergedAt"].as_str().context("a time")?.to_owned(),
                })?;
            }
            Some("refresh") => running.refreshes.send(())?,
            Some("settings") => running.settings.update(&step["settings"])?,
            Some("advance") => {
                let mut sweeps = Vec::new();
                for minute in 0..step["minutes"].as_u64().context("minutes")? {
                    running.clock.advance(Duration::from_secs(60)).await;
                    running.quiet().await?;
                    let (commands, lookups) = running.taken()?;
                    if !commands.is_empty() || !lookups.is_empty() {
                        sweeps.push((minute, commands, lookups));
                    }
                }
                let mut wanted = Vec::new();
                for sweep in step["sweeps"].as_array().context("sweeps")? {
                    wanted.push((
                        sweep["minute"].as_u64().context("a minute")?,
                        expected(sweep, "dispatched")?,
                        expected(sweep, "lookups")?,
                    ));
                }
                for (ours, theirs) in sweeps.iter().zip(&wanted) {
                    ensure!(ours == theirs, "{at}: {ours:#?}\nupstream {theirs:#?}");
                }
                ensure!(
                    sweeps.len() == wanted.len(),
                    "{at}: {} sweeps",
                    sweeps.len()
                );
                continue;
            }
            _ => anyhow::bail!("{at}: a step this test does not know"),
        }
        running.quiet().await?;
        running.check(step, &at)?;
    }
    running.service.stop().await;
    Ok(())
}

async fn play_named(names: &[&str]) -> Result<()> {
    let fixture = fixture()?;
    let now = fixture["now"].as_i64().context("now")?;
    for name in names {
        let world = fixture["worlds"]
            .as_array()
            .context("worlds")?
            .iter()
            .find(|world| world["name"] == *name)
            .with_context(|| format!("a world named {name}"))?;
        let at = usize::try_from(world["database"].as_u64().context("a database")?)?;
        play(world, &fixture["databases"][at], now).await?;
    }
    Ok(())
}

#[tokio::test]
async fn threads_in_every_state_settle_as_upstream_settles_them() -> Result<()> {
    play_named(&[
        "default",
        "without-merge",
        "never-idle",
        "keep-pull-requests",
        "off",
    ])
    .await
}

#[tokio::test]
async fn branches_without_a_pull_request_are_asked_about_less_often() -> Result<()> {
    play_named(&["rechecks"]).await
}

#[tokio::test]
async fn a_quiet_open_pull_request_is_read_every_five_minutes() -> Result<()> {
    play_named(&["quiet-open"]).await
}

#[tokio::test]
async fn events_merges_and_settings_sweep_at_once() -> Result<()> {
    play_named(&["events"]).await
}

#[tokio::test]
async fn every_world_is_played() -> Result<()> {
    let fixture = fixture()?;
    let worlds = fixture["worlds"].as_array().context("worlds")?;
    let names: Vec<&str> = worlds.iter().filter_map(|w| w["name"].as_str()).collect();
    ensure!(
        names
            == [
                "default",
                "without-merge",
                "never-idle",
                "keep-pull-requests",
                "off",
                "rechecks",
                "quiet-open",
                "events"
            ],
        "add a test for {names:?}"
    );
    Ok(())
}
