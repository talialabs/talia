//! The effect on every answer of `execute.mjs`: the same calls to the agent and
//! the same events. The folder and the refs are real here, so what happens to
//! them is checked too.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_checkpoints::{
    RefreshPorts, Refreshes, RollbackEffect, RollbackServices, Services, SharedCheckpoints,
};
use talia_contracts::stored;
use talia_kernel::testing::FakeSink;
use talia_kernel::{EffectError, EffectHandler, EffectRequest, EffectTable, Env, PendingEffect};
use talia_model::*;
use talia_prims::ManualClock;
use tokio_util::sync::CancellationToken;

use super::world::{Agent, Commands, Drawn, Threads, answer, names, parse, services};
use crate::support::Place;

/// A thread whose rollback was accepted, in a folder with its checkpoints: `a.txt`
/// holds the ordinal, and `late.txt` came after all of them.
pub struct Accepted {
    pub place: Place,
    pub answer: Value,
    pub threads: Threads,
    pub sink: FakeSink,
    pub agent: Arc<Agent>,
    pub commands: Arc<Commands>,
    pub rollback: RollbackServices,
    pub effect: PendingEffect,
    pub env: Env,
    pub checkpoints: Arc<SharedCheckpoints>,
    pub cancel: CancellationToken,
    /// Those of a whole server, once there is one.
    pub effects: Mutex<Option<Need<EffectTable>>>,
}

impl Accepted {
    pub fn new(name: &str) -> Self {
        Self::with(name, |_| {}, None)
    }

    pub fn with(name: &str, change: impl FnOnce(&mut Agent), forbidden: Option<String>) -> Self {
        let place = Place::with_commit();
        let folder = place.repo().to_str().unwrap().to_owned();
        let answer = answer("execute", name, &folder);
        let threads = Threads::of(&answer);
        let main = threads.main();
        for checkpoint in &main.checkpoints {
            let (at, name) = (checkpoint.ordinal_within_scope, checkpoint.r#ref.as_str());
            place.sh(
                "repo",
                &format!(
                    "echo {at} > a.txt; git add -A
                     git update-ref {name} $(git commit-tree -m {at} $(git write-tree))"
                ),
            );
        }
        place.sh(
            "repo",
            "git reset -q --mixed; echo hand > a.txt; echo late > late.txt",
        );

        let active = main.thread.active_provider_thread_id.as_ref();
        let agent_thread = { main.provider_threads.iter() }
            .find(|it| Some(&it.id) == active)
            .unwrap();
        let session = { main.provider_sessions.iter() }
            .find(|it| Some(&it.id) == agent_thread.provider_session_id.as_ref())
            .unwrap();
        let mut agent = Agent::new(session.clone(), agent_thread.clone());
        change(&mut agent);
        let agent = Arc::new(agent);

        // The request as the outbox had it.
        let requested = { main.thread.rollback_request_id.clone() }
            .flatten()
            .unwrap();
        let input = answer["reads"].as_array().unwrap().iter();
        let input = input
            .filter(|read| read["method"] == "getCheckpointRollbackContext")
            .map(|read| read["args"][1].clone())
            .next()
            .unwrap();
        let now: Timestamp = parse(&answer["now"]);
        let env = Env {
            clock: Arc::new(ManualClock::at(now.epoch_millis())),
            uuids: Arc::new(Drawn::by(&answer["writes"][0]["events"])),
        };
        let checkpoints = place.checkpoints(&env, None);
        Self {
            rollback: services(&answer, &folder, Some(agent.clone()), forbidden),
            commands: Arc::new(Commands::new(threads.clone())),
            sink: FakeSink::default(),
            effect: PendingEffect {
                id: "effect:rollback".to_owned(),
                command_id: requested,
                thread_id: main.thread.id.clone(),
                request: EffectRequest::ThreadRollback {
                    restore_files: input.get("restoreFiles").map(parse),
                    provider_thread_id: parse(&input["providerThreadId"]),
                    checkpoint_id: parse(&input["checkpointId"]),
                    scope_id: parse(&input["scopeId"]),
                },
                available_at: None,
            },
            checkpoints: Arc::new(SharedCheckpoints::from(checkpoints)),
            cancel: CancellationToken::new(),
            effects: Mutex::default(),
            place,
            answer,
            threads,
            agent,
            env,
        }
    }

    pub async fn run(&self, will_retry: bool) -> Result<(), EffectError> {
        let services = Services {
            env: Need::ready(Arc::new(self.env.clone())),
            reads: Need::ready(Arc::new(self.threads.clone()) as _),
            sink: Need::ready(Arc::new(self.sink.clone()) as _),
            dispatcher: Need::ready(self.commands.clone() as _),
            delegation: Want::absent(),
            refreshes: Refreshes::new(RefreshPorts::default()),
        };
        RollbackEffect::new(services, self.rollback.clone(), self.checkpoints.clone())
            .execute(&self.effect, will_retry, self.cancel.clone())
            .await
    }

    pub fn a_txt(&self) -> String {
        std::fs::read_to_string(self.place.repo().join("a.txt")).unwrap()
    }

    pub fn has_late_txt(&self) -> bool {
        self.place.repo().join("late.txt").exists()
    }

    /// The ordinals whose refs exist.
    pub fn refs(&self) -> Vec<u64> {
        let main = self.threads.main();
        let exists = |name: &str| {
            let script = format!("git rev-parse -q --verify {name} > ../found || true");
            self.place.sh("repo", &script);
            let found = std::fs::read_to_string(self.place.root.join("found")).unwrap();
            !found.trim().is_empty()
        };
        let checkpoints = main.checkpoints.iter();
        let mut refs: Vec<_> = checkpoints
            .filter(|checkpoint| exists(checkpoint.r#ref.as_str()))
            .map(|checkpoint| checkpoint.ordinal_within_scope)
            .collect();
        refs.sort();
        refs
    }

    pub fn written(&self) -> Vec<Event> {
        let events = self.sink.events();
        events.iter().map(|event| event.event.clone()).collect()
    }
}

async fn compare(name: &str) -> Vec<String> {
    let case = Accepted::new(name);
    let before = case.refs();
    case.run(true)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error:?}"));
    let mut wrong = Vec::new();
    let mut same = |what: &str, ours: Value, theirs: &Value| {
        if ours != *theirs {
            wrong.push(format!(
                "{name}, {what}\n  ours:   {ours}\n  theirs: {theirs}"
            ));
        }
    };
    let written = case.written();
    same(
        "calls",
        json!(case.agent.calls()),
        &case.answer["agentCalls"],
    );
    let theirs = case.answer["writes"][0]["events"].as_array().unwrap();
    for (at, event) in theirs.iter().enumerate() {
        let ours = written
            .get(at)
            .map(|event| stored::to_value(event).unwrap());
        same(&format!("event {at}"), ours.unwrap_or_default(), event);
    }
    same(
        "number of events",
        json!(written.len()),
        &json!(theirs.len()),
    );

    // The folder is the checkpoint's or as it was, and the refs of what is gone
    // are gone.
    let EffectRequest::ThreadRollback {
        restore_files,
        checkpoint_id,
        ..
    } = &case.effect.request
    else {
        unreachable!()
    };
    let checkpoints = case.threads.main().checkpoints;
    let target = checkpoints.iter().find(|it| it.id == *checkpoint_id);
    let target = target.unwrap().ordinal_within_scope;
    if *restore_files == Some(false) {
        same("a.txt", json!(case.a_txt()), &json!("hand\n"));
    } else {
        same("a.txt", json!(case.a_txt()), &json!(format!("{target}\n")));
    }
    let kept = *restore_files == Some(false);
    same("late.txt", json!(case.has_late_txt()), &json!(kept));
    let stale = theirs
        .iter()
        .filter(|event| event["type"] == "checkpoint.captured");
    let stale: Vec<_> = stale
        .map(|event| event["payload"]["ordinalWithinScope"].as_u64().unwrap())
        .collect();
    let left: Vec<_> = before
        .into_iter()
        // Upstream leaves those that an earlier undo should have deleted.
        .filter(|at| !stale.contains(at) && *at <= target)
        .collect();
    same("refs", json!(case.refs()), &json!(left));
    wrong
}

#[tokio::test]
async fn as_upstream_does() {
    let names = names("execute");
    assert!(names.len() >= 12, "{names:?}");
    let mut wrong = Vec::new();
    for name in names {
        println!("{name}");
        wrong.extend(compare(&name).await);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
