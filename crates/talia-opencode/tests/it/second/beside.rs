//! What runs beside the turns of a session: nothing is cut or closed under it,
//! and Stop ends it.

use super::left::tasks;
use super::*;

impl Second {
    /// The turn's `tool` answers that it left something running.
    pub(super) fn launched(&self, tool: &str, metadata: Value) {
        let id = format!("call_{tool}");
        let started = json!({"sessionID": SESSION, "id": id, "name": tool});
        self.push("session.tool.input.started", started);
        let answered = json!({
            "sessionID": SESSION, "id": id, "metadata": metadata,
            "content": [{"type": "text", "text": "It runs."}],
        });
        self.push("session.tool.success", answered);
    }

    /// The report of `source` waits in the inbox.
    pub(super) fn reported(&self, inbox: &str, metadata: Value) {
        let payload = json!({"text": "It is over.", "metadata": metadata});
        let item = json!({"type": "synthetic", "payload": payload});
        let data = json!({"sessionID": SESSION, "inboxID": inbox, "item": item});
        self.push("session.inbox.enqueued", data);
    }

    pub(super) async fn works_beside(&self) -> bool {
        let thread = Some(&self.thread);
        let one = self.runtime.has_background_work(thread).await;
        assert_eq!(one, self.runtime.has_background_work(None).await);
        one
    }

    pub(super) async fn until_beside(&self, wanted: bool) {
        let reached = async {
            while self.works_beside().await != wanted {
                tokio::task::yield_now().await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(20), reached);
        reached.await.expect("the work was not counted so");
    }

    pub(super) async fn until_requested(&self, ending: &str, times: usize) {
        let reached = async {
            while self.requests(ending) < times {
                tokio::task::yield_now().await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(20), reached);
        reached.await.expect("the request never came");
    }

    pub(super) async fn over(&mut self) -> ProviderTurn {
        self.execution("session.execution.succeeded");
        self.event(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => turn.completed_at.is_some().then_some(*turn),
            _ => None,
        })
        .await
    }

    pub(super) async fn stop(&self, turn: ProviderTurnId, by_a_person: bool) {
        let input = InterruptTurn {
            provider_thread: self.thread.clone(),
            provider_turn_id: turn,
            request_runtime_restart: by_a_person,
        };
        self.runtime.interrupt_turn(input).await.unwrap();
    }
}

/// A shell as the list of what runs has it.
pub(super) fn shell_job(id: &str, status: &str) -> Value {
    json!({
        "kind": "shell", "shellID": id, "sessionID": SESSION,
        "command": "watch", "status": status,
    })
}

#[tokio::test]
async fn a_thread_is_not_rewound_under_a_shell_that_outlasts_its_turn() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    let turn = second.over().await;
    assert!(second.works_beside().await);
    let refused = rewind(&second, turn.clone()).await.unwrap_err();
    assert!(
        format!("{refused:?}").contains("still working"),
        "{refused:?}"
    );
    assert_eq!(second.requests("/revert/stage"), 0);

    second.push("shell.exited", json!({"id": "sh_1", "exit": 0}));
    second.until_beside(false).await;
    rewind(&second, turn).await.unwrap();
    assert_eq!(second.requests("/revert/commit"), 1);
}

#[tokio::test]
async fn a_shell_that_is_over_when_its_tool_answers_is_not_counted() {
    let mut second = Second::open().await;
    running(&mut second).await;
    // Its end came before the answer; the other ran in the foreground.
    let info = json!({"id": "sh_1", "status": "running", "metadata": {"sessionID": SESSION}});
    second.push("shell.created", json!({ "info": info }));
    second.push("shell.exited", json!({"id": "sh_1", "exit": 0}));
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.launched("shell", json!({"shellID": "sh_2", "exit": 0}));
    second.over().await;
    assert!(!second.works_beside().await);
}

#[tokio::test]
async fn a_report_counts_until_it_is_read() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    second.over().await;
    assert!(second.works_beside().await);

    let read = json!({"sessionID": SESSION, "inboxID": "inbox_1"});
    second.push("session.inbox.delivered", read);
    second.until_beside(false).await;
}

#[tokio::test]
async fn stop_ends_what_runs_beside_the_turn_and_its_report_wakes_nobody() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.launched("execute", json!({"jobID": "job_1"}));
    second
        .event(|event| tasks(event).filter(|it| !it[1].is_null()))
        .await;
    second.stop(turn, true).await;
    assert_eq!(second.requests("DELETE /api/shell/sh_1"), 1);
    assert_eq!(second.requests("/api/experimental/job/job_1/cancel"), 1);
    assert!(!second.works_beside().await);
    second.execution("session.execution.interrupted");
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Interrupted { .. }),
        "{ended:?}"
    );

    // OpenCode starts the model for the report all the same.
    let before = second.requests("/interrupt");
    let killed = json!({"source": "shell", "shellID": "sh_1", "state": "cancelled"});
    second.reported("inbox_1", killed);
    second.execution("session.execution.started");
    second.until_requested("/interrupt", before + 1).await;
    second.until_beside(false).await;
}

#[tokio::test]
async fn an_interrupt_of_talias_own_leaves_a_shell_running() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.until_beside(true).await;
    second.stop(turn, false).await;
    assert_eq!(second.requests("DELETE /api/shell/sh_1"), 0);
    assert!(second.works_beside().await);
}

#[tokio::test]
async fn a_session_that_opens_again_asks_what_still_runs() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.launched("shell", json!({"shellID": "sh_2"}));
    let turn = second.over().await;
    second.server.world().jobs = vec![shell_job("sh_1", "completed"), shell_job("sh_2", "running")];
    let runs = json!({"status": "running", "output": ""});
    let shells = [("sh_2".to_owned(), runs)];
    second.server.world().shells = shells.into();
    second.reopen().await;
    assert!(second.works_beside().await);
    rewind(&second, turn).await.unwrap_err();

    second.push("shell.exited", json!({"id": "sh_2", "exit": 0}));
    second.until_beside(false).await;
}

/// What a loaded thread was said to be, to its session and not to a turn:
/// whether something runs beside its turns.
fn said_of_the_session(second: &mut Second) -> Vec<Option<bool>> {
    let mut said = Vec::new();
    while let Ok(event) = second.events.try_recv() {
        if let AdapterEvent::ThreadUpdated {
            pending_background_work,
            session_scoped: true,
            ..
        } = event.unwrap()
        {
            said.push(pending_background_work);
        }
    }
    said
}

/// Such an event is stored before the turn's own, so one more is seen.
#[tokio::test]
async fn a_session_that_opens_again_speaks_only_of_what_runs() {
    let mut second = Second::open().await;
    second.reopen().await;
    assert_eq!(said_of_the_session(&mut second), []);

    second.server.world().jobs = vec![shell_job("sh_1", "running")];
    second.has_shell("sh_1", "running", None, "");
    second.reopen().await;
    assert_eq!(said_of_the_session(&mut second), [Some(true)]);
}
