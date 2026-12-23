//! Places in pools: `within` and a workflow's `concurrency`. Upstream: `give`
//! and the place methods of `workflows/WorkflowStore.ts`, and the handing out
//! of them in `WorkflowEngine.ts`.
//!
//! A queued step is a wait that only the pool ends. A run that pauses gives its
//! places up (`away`); resumed, it takes all of them back at once, ahead of the
//! queue (`returning`, then `back` until the resume has happened).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;
use talia_store::rusqlite::params;
use talia_store::{FromRow, Query as _, Result, WriteTx};

use crate::engine::Engine;
use crate::runs;
use crate::signals::{self, Address, Sender, Signal};
use crate::store::One;

struct Place {
    seq: i64,
    pool: String,
    size: i64,
    run_id: String,
    name: String,
    state: String,
    paused: bool,
}

impl FromRow for Place {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            seq: row.get(0)?,
            pool: row.get(1)?,
            size: row.get(2)?,
            run_id: row.get(3)?,
            name: row.get(4)?,
            state: row.get(5)?,
            paused: row.get(6)?,
        })
    }
}

/// A place as it was handed out, or one whose hand-out nothing acted on yet.
pub(crate) struct Given {
    pub(crate) run_id: String,
    pub(crate) name: String,
    /// Taken back by a resumed run, not newly given to a queued step.
    pub(crate) returning: bool,
}

impl FromRow for Given {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            run_id: row.get(0)?,
            name: row.get(1)?,
            returning: row.get(2)?,
        })
    }
}

/// Per pool, how many places are taken and the smallest limit among their
/// takers.
#[derive(Default)]
struct Inside(HashMap<String, (i64, i64)>);

impl Inside {
    fn room(&self, pool: &str, more: i64, limit: i64) -> bool {
        let (taken, least) = self.0.get(pool).copied().unwrap_or((0, i64::MAX));
        taken + more <= least.min(limit)
    }

    fn enter(&mut self, pool: &str, more: i64, limit: i64) {
        let entry = self.0.entry(pool.to_owned()).or_insert((0, i64::MAX));
        *entry = (entry.0 + more, entry.1.min(limit));
    }
}

/// Gives out the places that are free, in every pool.
///
/// A request goes in while the pool holds fewer than its limit and than the
/// smallest limit of those inside; queued ones in the order they asked, the
/// first to wait holding back the rest. A resumed run goes ahead of them and
/// takes back all its places, in every pool, or none: a run that is not going
/// holds nothing. A paused run is passed over.
fn give(tx: &WriteTx<'_>) -> Result<Vec<Given>> {
    let places: Vec<Place> = tx.all(
        "SELECT p.seq, p.pool, p.size, p.run_id, p.name, p.state, r.status = 'paused' \
         FROM workflow_pool_places p JOIN workflow_runs r ON r.run_id = p.run_id \
         WHERE p.state != 'away' ORDER BY p.seq",
        [],
    )?;
    let mut inside = Inside::default();
    // The places each resumed run waits to take back, runs in the order they
    // first asked.
    let mut returning: Vec<(&str, Vec<&Place>)> = Vec::new();
    for place in &places {
        if place.state == "held" || place.state == "back" {
            inside.enter(&place.pool, 1, place.size);
        }
        if place.state != "returning" || place.paused {
            continue;
        }
        match returning.iter_mut().find(|(run, _)| *run == place.run_id) {
            Some((_, back)) => back.push(place),
            None => returning.push((&place.run_id, vec![place])),
        }
    }
    let mut given: Vec<&Place> = Vec::new();
    // Pools without room for a resumed run or a queued request, which let
    // nobody behind in.
    let mut closed: HashSet<&str> = HashSet::new();
    let mut still_waiting: HashSet<&str> = HashSet::new();
    for (run_id, back) in &returning {
        let mut wants: HashMap<&str, (i64, i64)> = HashMap::new();
        for place in back {
            let want = wants.entry(&place.pool).or_insert((0, i64::MAX));
            *want = (want.0 + 1, want.1.min(place.size));
        }
        let short: Vec<&str> = wants
            .iter()
            .filter(|(pool, (more, limit))| !inside.room(pool, *more, *limit))
            .map(|(pool, _)| *pool)
            .collect();
        if short.is_empty() && wants.keys().all(|pool| !closed.contains(pool)) {
            for (pool, (more, limit)) in &wants {
                inside.enter(pool, *more, *limit);
            }
            given.extend(back.iter().copied());
            continue;
        }
        still_waiting.insert(run_id);
        closed.extend(short);
    }
    for place in &places {
        if place.state != "queued" || place.paused {
            continue;
        }
        // Its run waits to come back, and would hold this place without going on.
        if still_waiting.contains(place.run_id.as_str()) || closed.contains(place.pool.as_str()) {
            continue;
        }
        if !inside.room(&place.pool, 1, place.size) {
            closed.insert(&place.pool);
            continue;
        }
        inside.enter(&place.pool, 1, place.size);
        given.push(place);
    }
    let mut out = Vec::with_capacity(given.len());
    for place in given {
        let returning = place.state == "returning";
        // `back` is held, until the resume it was given back for happens.
        tx.run(
            "UPDATE workflow_pool_places SET state = ?1 WHERE seq = ?2",
            params![if returning { "back" } else { "held" }, place.seq],
        )?;
        out.push(Given {
            run_id: place.run_id.clone(),
            name: place.name.clone(),
            returning,
        });
    }
    Ok(out)
}

/// The places a crash may have swallowed the hand-out of.
fn unwoken(conn: &talia_store::rusqlite::Connection) -> Result<Vec<Given>> {
    conn.all(
        "SELECT p.run_id, p.name, 0 FROM workflow_pool_places p \
         JOIN workflow_waits w ON w.run_id = p.run_id AND w.name = p.name \
         WHERE p.state = 'held' AND w.signalled_at IS NULL \
         UNION ALL \
         SELECT run_id, name, 1 FROM workflow_pool_places WHERE state = 'back'",
        [],
    )
}

fn has_state(conn: &talia_store::rusqlite::Connection, run_id: &str, state: &str) -> Result<bool> {
    let found: Option<One> = conn.first(
        "SELECT run_id FROM workflow_pool_places WHERE run_id = ?1 AND state = ?2 LIMIT 1",
        params![run_id, state],
    )?;
    Ok(found.is_some())
}

impl Engine {
    fn told(&self, run_ids: impl IntoIterator<Item = String>) {
        for run_id in run_ids {
            // No watcher is no one to tell.
            let _ = self.changes.send(run_id);
        }
    }

    /// Queues the step `name` for a place in `pool`, once, and gives out the
    /// places that are free. Asking again finds a place already given.
    pub(crate) async fn place_asked(
        &self,
        run_id: &str,
        name: &str,
        pool: String,
        size: i64,
    ) -> Result<()> {
        let (id, step) = (run_id.to_owned(), name.to_owned());
        let (held, given) = self
            .store
            .write(move |tx| -> Result<_> {
                // An insert that the unique key turns away uses up a number of
                // the queue, and every pass over the run asks here.
                tx.run(
                    "INSERT INTO workflow_pool_places (pool, size, run_id, name, state) \
                     SELECT ?1, ?2, ?3, ?4, 'queued' FROM workflow_runs \
                     WHERE run_id = ?3 AND ended_at IS NULL AND NOT EXISTS (\
                       SELECT 1 FROM workflow_pool_places WHERE run_id = ?3 AND name = ?4)",
                    params![pool, size, id, step],
                )?;
                let mut given = give(tx)?;
                let state: Option<One> = tx.first(
                    "SELECT state FROM workflow_pool_places WHERE run_id = ?1 AND name = ?2",
                    params![id, step],
                )?;
                given.retain(|other| other.run_id != id || other.name != step);
                let held = state.is_some_and(|state| matches!(state.0.as_str(), "held" | "back"));
                Ok((held, given))
            })
            .await?;
        self.told([run_id.to_owned()]);
        self.places_taken(given).await?;
        if held {
            self.place_wake(run_id, name).await?;
        }
        Ok(())
    }

    /// Hands out what an end, a pause or a step that left its pool gave back.
    pub(crate) async fn places_freed(&self) -> Result<()> {
        let given = self.store.write(|tx| give(tx)).await?;
        self.told(given.iter().map(|place| place.run_id.clone()));
        self.places_taken(given).await
    }

    /// The body is past its `within`.
    pub(crate) async fn place_left(&self, run_id: &str, name: &str) -> Result<()> {
        let (id, step) = (run_id.to_owned(), name.to_owned());
        self.store
            .write(move |tx| -> Result<_> {
                tx.run(
                    "DELETE FROM workflow_pool_places WHERE run_id = ?1 AND name = ?2",
                    params![id, step],
                )?;
                Ok(())
            })
            .await?;
        self.told([run_id.to_owned()]);
        self.places_freed().await
    }

    /// What the sweep does for places: hands out free ones and acts on those a
    /// crash left given and not used.
    pub(crate) async fn places_swept(&self) -> Result<()> {
        self.places_freed().await?;
        let left = self.store.read(unwoken).await?;
        self.places_taken(left).await
    }

    /// Whether a resumed run has to wait for the places it gave up. Asks for
    /// them if so; the run is resumed once it has them.
    pub(crate) async fn places_first(&self, run_id: &str) -> Result<bool> {
        let id = run_id.to_owned();
        let at = self.now().format_iso();
        let asked = self
            .store
            .write(move |tx| -> Result<_> {
                let pool: Option<One> = tx.first(
                    "SELECT pool FROM workflow_pool_places \
                     WHERE run_id = ?1 AND state = 'away' ORDER BY seq LIMIT 1",
                    [&id],
                )?;
                let Some(One(pool)) = pool else {
                    return Ok(false);
                };
                tx.run(
                    "UPDATE workflow_pool_places SET state = 'returning' \
                     WHERE run_id = ?1 AND state = 'away'",
                    [&id],
                )?;
                tx.run(
                    "UPDATE workflow_runs SET status = 'waiting', detail = ?1, updated_at = ?2 \
                     WHERE run_id = ?3 AND ended_at IS NULL AND status != 'paused'",
                    params![format!("queue {pool}"), at, id],
                )?;
                Ok(true)
            })
            .await?;
        if asked {
            self.told([run_id.to_owned()]);
        } else if !self.places_returning(run_id).await? {
            return Ok(false);
        }
        self.places_freed().await?;
        Ok(true)
    }

    pub(crate) async fn places_returning(&self, run_id: &str) -> Result<bool> {
        let id = run_id.to_owned();
        self.store
            .read(move |conn| has_state(conn, &id, "returning"))
            .await
    }

    /// A place given to a queued step wakes its wait. Places given back to a
    /// resumed run, once it has all it gave up, resume it.
    async fn places_taken(&self, given: Vec<Given>) -> Result<()> {
        // Several of one run's places can come back at once.
        let mut resumed = HashSet::new();
        for place in given {
            if !place.returning {
                self.place_wake(&place.run_id, &place.name).await?;
                continue;
            }
            if self.places_returning(&place.run_id).await? || !resumed.insert(place.run_id.clone())
            {
                continue;
            }
            let at = self.now().format_iso();
            runs::write(
                &self.store,
                &self.changes,
                self.hub.clone(),
                &place.run_id,
                at,
                |run| run.resumed(),
            )
            .await?;
            self.resume_later(place.run_id);
        }
        Ok(())
    }

    /// Resumes apart from whatever handed the places out.
    fn resume_later(&self, run_id: String) {
        let Some(engine) = self.me.upgrade() else {
            return;
        };
        tokio::spawn(resumed(engine, run_id));
    }

    async fn place_wake(&self, run_id: &str, name: &str) -> Result<()> {
        let signal = Signal {
            address: Address::Run {
                run_id: run_id.to_owned(),
                wait: name.to_owned(),
            },
            value: Value::Null,
            id: format!("place:{run_id}/{name}"),
            ttl_ms: None,
            forever: false,
            sender: Sender {
                label: None,
                session: None,
            },
            question: None,
            grant: true,
        };
        let sent = self
            .signalled(move |tx, now, touched| signals::send(tx, now, &signal, touched))
            .await?;
        if let Err(problem) = sent {
            tracing::warn!(run = run_id, step = name, %problem, "a place woke no step");
        }
        Ok(())
    }
}

/// Boxed: resuming a run can hand out places, which can resume a run.
fn resumed(
    engine: Arc<Engine>,
    run_id: String,
) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
    Box::pin(async move {
        if let Err(error) = engine.resume(&run_id).await {
            tracing::warn!(run = run_id, %error, "a run given its places back was not resumed");
        }
    })
}
