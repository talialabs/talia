//! What upstream's store told its milestone hub over one sequence of calls
//! (`tests/upstream/TaliaWorkflowMilestones.test.ts`), told by this one.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::Need;
use talia_milestones::{Filter, From, Hub};
use talia_prims::{DateTimeUtc, ManualClock};
use talia_store::{Options, StateDir, Store};
use tokio::sync::broadcast;

use super::env;
use crate::runs::{self, Begin, Open, Writer};
use crate::signals::{self, Address, Sender, Signal, Touched};

const RECORDED: &str = include_str!("../../tests/fixtures/milestones.json");

struct Stage {
    store: Store,
    hub: Arc<Hub>,
    second: i64,
}

impl Stage {
    /// The next second of 2026.
    fn later(&mut self) -> DateTimeUtc {
        self.second += 1;
        DateTimeUtc::from_millis(1_767_225_600_000 + self.second * 1_000).unwrap()
    }

    async fn run(
        &mut self,
        run_id: &str,
        work: impl FnOnce(&mut Writer<'_, '_>) -> talia_store::Result<()> + Send + 'static,
    ) {
        let at = self.later().format_iso();
        let changes = broadcast::Sender::new(1);
        let hub = Some(Arc::clone(&self.hub));
        let written = runs::write(&self.store, &changes, hub, run_id, at, work);
        written.await.unwrap();
    }

    async fn signalled(
        &mut self,
        work: impl FnOnce(
            &talia_store::WriteTx<'_>,
            DateTimeUtc,
            &mut Touched,
        ) -> talia_store::Result<()>
        + Send
        + 'static,
    ) {
        let now = self.later();
        let hub = Some(Arc::clone(&self.hub));
        self.store
            .write(move |tx| -> talia_store::Result<()> {
                let mut touched = Touched::default();
                work(tx, now, &mut touched)?;
                runs::announce(tx, hub, touched.1)
            })
            .await
            .unwrap();
    }

    async fn begin(&mut self, run_id: &str, key: &str, parent: Option<(&str, &str)>) {
        let run = Begin {
            workflow: "review".into(),
            version: 1.0,
            engine_tag: "review@1".into(),
            key: key.into(),
            input: json!({}),
            parent: parent.map(|(run, wait)| (run.into(), wait.into())),
        };
        self.run(run_id, move |it| it.begin(&run).map(drop)).await;
    }

    async fn open(&mut self, name: &str, request: Option<Value>) {
        let wait = Open {
            name: name.into(),
            token: format!("token-{name}"),
            key: None,
            schema_json: "{}".into(),
            request_json: request.map(|it| talia_json::stringify(&it)),
            deadline: None,
        };
        self.run("r1", move |it| it.wait_opened(&wait).map(drop))
            .await;
    }

    async fn wake(&mut self, name: &'static str, woke: Value) {
        self.run("r1", move |it| it.wait_claimed(name, &woke).map(drop))
            .await;
    }

    async fn end(&mut self, run_id: &str, status: &'static str, detail: Option<&'static str>) {
        self.run(run_id, move |it| {
            it.ended(status, detail, &Value::Null).map(drop)
        })
        .await;
    }
}

#[tokio::test]
async fn tells_of_a_run_what_upstream_tells() {
    let home = tempfile::tempdir().unwrap();
    let state = StateDir::new(home.path().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    runs::prepare(&store).await.unwrap();
    let env = env(&ManualClock::at(0));
    let mut stage = Stage {
        store,
        hub: Arc::new(Hub::new(Need::ready(env))),
        second: 0,
    };
    // The cursor to read all of them from, before there is any.
    let start = stage.hub.read(&From::default(), 1).cursor;
    let expired = json!({ "expired": true, "value": null });

    stage.begin("r1", "7", None).await;
    stage.run("r1", |it| it.title("review #7")).await;
    stage
        .open("approve", Some(json!({ "title": "Ship it?" })))
        .await;
    let answer = Signal {
        address: Address::Run {
            run_id: "r1".into(),
            wait: "approve".into(),
        },
        value: json!({ "choice": "yes" }),
        id: "s1".into(),
        ttl_ms: None,
        forever: false,
        sender: Sender::default(),
        question: None,
        grant: false,
    };
    stage
        .signalled(move |tx, now, touched| {
            signals::send(tx, now, &answer, touched)?.unwrap();
            Ok(())
        })
        .await;
    stage.open("check", Some(json!({ "title": "  " }))).await;
    stage.wake("check", expired.clone()).await;
    stage.open("checks", None).await;
    stage
        .wake("checks", json!({ "expired": false, "value": null }))
        .await;
    stage.open("drop", Some(json!({}))).await;
    stage
        .signalled(|tx, now, touched| {
            assert!(signals::withdraw(
                tx, now, "r1", "drop", "a", None, touched
            )?);
            Ok(())
        })
        .await;
    stage.begin("r2", "child", Some(("r1", "child"))).await;
    let long = "a".repeat(2001);
    stage
        .run("r1", move |it| it.paused(&long, None).map(drop))
        .await;
    stage
        .run("r1", |it| it.paused("again", None).map(drop))
        .await;
    stage.run("r1", |it| it.unpaused(None).map(drop)).await;
    stage.run("r1", |it| it.unpaused(None).map(drop)).await;
    stage.open("b", Some(json!({ "title": "B?" }))).await;
    stage.open("a", Some(json!({ "title": "A?" }))).await;
    stage.end("r2", "stopped", Some("enough")).await;
    stage.end("r1", "completed", None).await;
    stage.end("r1", "cancelled", Some("late")).await;
    stage
        .open("late", Some(json!({ "title": "Still there?" })))
        .await;

    let from = From {
        cursor: Some(start),
        filter: Filter {
            include_subagent_children: true,
            ..Filter::default()
        },
        ..From::default()
    };
    let told = stage.hub.read(&from, 100).events;
    let told: Vec<String> = told
        .iter()
        .map(|it| talia_json::to_string(it.event.as_ref()).unwrap())
        .collect();
    let recorded = talia_json::parse(RECORDED).unwrap();
    let recorded: Vec<String> = recorded
        .as_array()
        .unwrap()
        .iter()
        .map(talia_json::stringify)
        .collect();
    assert_eq!(told, recorded);
}
