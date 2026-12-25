//! Messages to a thread whose worktree is being made, or could not be made.

use std::sync::Arc;

use async_trait::async_trait;
use futures_util::poll;
use serde_json::{Value, json};
use talia_app::Want;
use talia_cmd_message::{MessageDispatch, Services};
use talia_kernel::{CommandHandler, DispatchError, KeyedLocks, Place, WorkspaceHolds};
use talia_model::{ClientCommand, Command, ThreadId};
use tokio::sync::Semaphore;

use crate::run::{answer, error_json, services};
use crate::stored::{Stored, parse};

/// Holds the workspace until it has a permit, then has failed or not.
struct Worktree {
    released: Semaphore,
    failure: Option<&'static str>,
}

#[async_trait]
impl WorkspaceHolds for Worktree {
    fn is_held(&self, _thread_id: &ThreadId) -> bool {
        self.released.available_permits() == 0
    }
    async fn released(&self, _thread_id: &ThreadId) {
        drop(self.released.acquire().await);
    }
    fn failure(&self, _thread_id: &ThreadId) -> Option<String> {
        self.failure.map(str::to_owned)
    }
}

/// The step before the locks, with a worktree that is `held` for now. A Stop gets
/// past the message while it waits, and only then.
async fn before(
    answer: &Value,
    held: bool,
    failure: Option<&'static str>,
) -> (bool, Result<(), DispatchError>) {
    let worktree = Arc::new(Worktree {
        released: Semaphore::new(usize::from(!held)),
        failure,
    });
    let handler = MessageDispatch::new(Services {
        holds: Want::ready(worktree.clone()),
        ..services(answer)
    });
    let stored = Stored::new(answer);
    let command = Command::from(parse::<ClientCommand>(&answer["command"]));
    let line = KeyedLocks::<u8>::default();
    let mut place = Place(Some(line.lock(1).await));
    let mut step = std::pin::pin!(handler.before_locks(&stored, &command, &mut place));
    let waited = match poll!(&mut step) {
        std::task::Poll::Ready(done) => {
            assert!(poll!(std::pin::pin!(line.lock(1))).is_pending());
            return (false, done);
        }
        std::task::Poll::Pending => true,
    };
    assert!(poll!(std::pin::pin!(line.lock(1))).is_ready());
    worktree.released.add_permits(1);
    (waited, step.await)
}

const FAILED: Option<&str> = Some("fatal: no space left.");

#[tokio::test]
async fn a_message_after_a_failed_worktree_is_refused() {
    for held in [true, false] {
        let (waited, done) = before(&answer("second"), held, FAILED).await;
        assert_eq!(waited, held);
        let error = error_json(&done.expect_err("refused"));
        assert_eq!(error["tag"], "OrchestratorCommandRejectedError");
        assert_eq!(
            error["cause"],
            "This thread's worktree could not be created, so it will not run in the project's own checkout. Launch a new thread to try again. fatal: no space left."
        );
    }
}

#[tokio::test]
async fn a_message_goes_on_once_the_worktree_is_there() {
    let (waited, done) = before(&answer("second"), true, None).await;
    assert!(waited);
    done.expect("goes on");
}

#[tokio::test]
async fn a_thread_with_a_worktree_does_not_wait() {
    let mut answer = answer("second");
    let text = answer["before"].to_string();
    let text = text.replace(r#""worktreePath":null"#, r#""worktreePath":"/worktree""#);
    answer["before"] = serde_json::from_str(&text).unwrap();
    // What upstream read says the same as `before`.
    answer["reads"] = json!([]);
    let (waited, done) = before(&answer, true, FAILED).await;
    assert!(!waited);
    done.expect("goes on");
}

/// It queues behind the run, whose own end says what happens to it.
#[tokio::test]
async fn a_message_behind_an_active_run_does_not_wait() {
    let mut active = answer("restart");
    active["command"]["dispatchMode"] = json!({ "type": "start_immediately" });
    let (waited, done) = before(&active, true, None).await;
    assert!(!waited);
    done.expect("goes on");
}

#[tokio::test]
async fn a_message_that_joins_a_turn_is_not_looked_at() {
    let (waited, done) = before(&answer("restart"), true, FAILED).await;
    assert!(!waited);
    done.expect("goes on");
}
