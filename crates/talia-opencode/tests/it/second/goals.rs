//! The turn that works at a goal: it goes on from one execution to the next
//! (upstream's tests of the same in `OpenCode2Adapter.test.ts`).

use super::*;

fn goal(status: &str) -> Value {
    json!({"objective": "Write proof.txt", "status": status, "rounds": 1, "reason": "Looked."})
}

impl Second {
    fn goal_is(&self, goal: Value) {
        self.server.world().goal = Some(goal.clone());
        self.push(
            "rpc.opencode.goal.changed",
            json!({"sessionID": SESSION, "goal": goal}),
        );
    }

    fn goal_reads(&self) -> usize {
        self.requests("/api/rpc/opencode.goal/get")
    }

    /// Until the thread says so of its goal.
    async fn shows(&mut self, status: &str) -> Value {
        self.event(|event| match event {
            AdapterEvent::ThreadUpdated { thread, .. } => {
                let goal = serde_json::to_value(&thread.goal).unwrap();
                (goal["status"] == status).then_some(goal)
            }
            _ => None,
        })
        .await
    }

    /// The first execution ended, and OpenCode was asked about the goal again.
    async fn asked_again(&self, before: usize) {
        let asked = async {
            while self.goal_reads() == before {
                tokio::task::yield_now().await;
            }
        };
        let asked = tokio::time::timeout(Duration::from_secs(20), asked);
        asked.await.expect("nobody asked for the goal");
    }

    /// How the turn ended, and what was said until then.
    async fn until_the_end(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        self.event(|event| match event {
            AdapterEvent::MessageUpdated(message) => {
                said.push(message.text.clone());
                None
            }
            AdapterEvent::TurnTerminal { .. } => Some(()),
            _ => None,
        })
        .await;
        said
    }

    fn says_of_the_goal(&self, id: &str, words: &str) {
        let data = json!({
            "sessionID": SESSION, "assistantMessageID": id, "ordinal": 0, "text": words,
        });
        self.push("session.text.ended", data);
    }
}

#[tokio::test]
async fn a_goal_holds_its_turn_open_until_it_is_reached() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.goal_is(goal("active"));
    let shown = second.shows("active").await;
    assert_eq!(
        shown,
        json!({
            "objective": "Write proof.txt", "status": "active", "checks": 1, "lastCheck": "Looked.",
        })
    );
    let before = second.goal_reads();
    second.says_of_the_goal("msg_1", "Not yet.");
    second.execution("session.execution.succeeded");
    second.asked_again(before).await;

    second.execution("session.execution.started");
    second.says_of_the_goal("msg_2", "Done.");
    second.goal_is(goal("complete"));
    second.execution("session.execution.succeeded");
    assert_eq!(second.until_the_end().await, ["Not yet.", "Done."]);
    // It was reached, so nobody had to ask again.
    assert_eq!(second.goal_reads(), before + 1);
}

#[tokio::test]
async fn a_goal_that_was_paused_without_a_word_lets_its_turn_go() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.goal_is(goal("active"));
    second.shows("active").await;
    second.server.world().goal = Some(goal("paused"));
    second.execution("session.execution.succeeded");
    second.shows("paused").await;
    second.until_the_end().await;
}

#[tokio::test]
async fn a_goal_that_cannot_be_read_lets_its_turn_go() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.goal_is(goal("active"));
    second.shows("active").await;
    second.server.world().goal = None;
    second.execution("session.execution.succeeded");
    second.until_the_end().await;
}

#[tokio::test]
async fn a_change_that_cannot_be_read_has_the_goal_asked_for() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.server.world().goal = Some(goal("paused"));
    let data = json!({"sessionID": SESSION, "goal": {"status": "new"}});
    second.push("rpc.opencode.goal.changed", data);
    second.shows("paused").await;
    second.execution("session.execution.succeeded");
    second.until_the_end().await;
}
