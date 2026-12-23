//! What a session of talia's finds that is opened again on one of OpenCode's:
//! what the last one left behind there must not reach the next prompt.

use talia_provider::{ForkThread, ResumeThread};

use super::super::fake::open_session;
use super::*;

impl Second {
    /// The event stream breaks, which ends this session, and another one takes
    /// the thread up.
    pub(super) async fn reopen(&mut self) {
        self.push("end-stream", json!({}));
        let over = async { while self.events.recv().await.is_some() {} };
        let over = tokio::time::timeout(Duration::from_secs(20), over);
        over.await.expect("the session never ended");
        let switch = Arc::new(AtomicBool::new(false));
        let (runtime, events) = open_session(
            &self.url,
            self.home.path(),
            &switch,
            Arc::default(),
            Arc::default(),
        )
        .await;
        self.runtime = runtime;
        self.events = events;
        self.load().await;
    }

    /// Talia loads the thread.
    pub(super) async fn load(&mut self) {
        let resumed = self.runtime.resume_thread(ResumeThread {
            provider_thread: self.thread.clone(),
            thread_id: None,
            model_selection: Some(selection()),
            runtime_policy: Some(policy()),
            imported_native_session: false,
            restart_continuation_run: None,
        });
        self.thread = resumed.await.unwrap();
    }

    /// One turn from its start to its end, and its record.
    async fn turn(&mut self, text: &str) -> ProviderTurn {
        self.start(text).await;
        self.execution("session.execution.started");
        self.execution("session.execution.succeeded");
        self.event(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => turn.completed_at.is_some().then_some(*turn),
            _ => None,
        })
        .await
    }

    /// Starts a turn, for which `session`'s staged revert is cleared first.
    async fn start_cleared(&mut self, session: &str) {
        self.runs += 1;
        let next = start_turn(&self.thread, self.runs, "next");
        let clear = format!("DELETE /api/session/{session}/revert");
        let before = self.requests(&clear);
        let cleared = async {
            while self.requests(&clear) == before {
                tokio::task::yield_now().await;
            }
            for kind in ["session.execution.started", "session.execution.succeeded"] {
                self.push(kind, json!({ "sessionID": session }));
            }
        };
        let both = async { tokio::join!(self.runtime.start_turn(next), cleared) };
        let both = tokio::time::timeout(Duration::from_secs(20), both);
        both.await.expect("the revert was never cleared").0.unwrap();
    }
}

#[tokio::test]
async fn a_rewind_that_failed_is_cleared_by_the_session_after_it() {
    let mut second = Second::open().await;
    let turn = second.turn("one").await;
    second.server.reverts_fail.store(true, Ordering::Relaxed);
    rewind(&second, turn).await.unwrap_err();
    second.server.reverts_fail.store(false, Ordering::Relaxed);

    second.reopen().await;
    second.start_cleared(SESSION).await;
    assert_eq!(second.requests("/prompt"), 2);
    assert!(!second.server.world().cut_by_prompt);
}

#[tokio::test]
async fn a_fork_with_the_staged_revert_of_its_source_is_cleared_too() {
    let mut second = Second::open().await;
    let turn = second.turn("one").await;
    second.server.reverts_fail.store(true, Ordering::Relaxed);
    rewind(&second, turn).await.unwrap_err();
    second.server.reverts_fail.store(false, Ordering::Relaxed);

    let fork = second.runtime.fork_thread(ForkThread {
        source: second.thread.clone(),
        turn: None,
        message: None,
        source_turns: Vec::new(),
        target_thread: serde_json::from_value(json!("thread")).unwrap(),
        owner_node: None,
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
    });
    second.thread = fork.await.unwrap();
    second.start_cleared("ses_2").await;
    assert_eq!(second.requests("POST /api/session/ses_2/prompt"), 1);
}

/// The commit was made and only its answer lost. The rewind fails, asked for
/// again it finds nothing left to cut, and nothing is left for a prompt.
#[tokio::test]
async fn a_rewind_whose_answer_is_lost_can_be_asked_for_again() {
    let mut second = Second::open().await;
    let turn = second.turn("one").await;
    second.server.world().loses_commit = true;
    let clear = async {
        while second.requests("DELETE /api/session/ses_1/revert") == 0 {
            tokio::task::yield_now().await;
        }
        second.execution("session.execution.started");
        second.execution("session.execution.succeeded");
    };
    let (failed, ()) = tokio::join!(rewind(&second, turn.clone()), clear);
    failed.unwrap_err();

    rewind(&second, turn).await.unwrap();
    assert_eq!(second.requests("/revert/stage"), 1);
    second.turn("two").await;
    assert_eq!(second.requests("DELETE /api/session/ses_1/revert"), 1);
    assert!(!second.server.world().cut_by_prompt);
}

#[tokio::test]
async fn a_steer_left_in_the_inbox_is_taken_back_by_the_session_after_it() {
    let mut second = Second::open().await;
    let (_, inbox) = steered(&mut second).await;
    // Somebody else's message is not talia's to take back.
    let other = json!({"id": "msg_other", "type": "user", "delivery": "steer"});
    second.server.world().inbox.push(other);
    second.reopen().await;
    assert_eq!(second.server.world().inbox.len(), 2);

    second.turn("and be quick").await;
    let world = second.server.world();
    let left: Vec<&Value> = world.inbox.iter().map(|it| &it["id"]).collect();
    assert_eq!(left, ["msg_other"]);
    drop(world);
    let calls = second.calls();
    let at = |ending: &str| calls.iter().rposition(|(call, _)| call.ends_with(ending));
    let taken = calls
        .iter()
        .position(|(call, _)| call.starts_with("DELETE") && call.contains("/inbox/"));
    assert!(taken.is_some(), "{inbox} was not taken back");
    assert!(taken < at("/prompt"));
}

/// Runs `test` where only one file is read at a time, which lets it hold a
/// steer's.
fn with_one_reader(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(test);
}

/// Holds what reads files until the sender is dropped.
fn hold_files() -> std::sync::mpsc::Sender<()> {
    let (held, holds) = std::sync::mpsc::channel();
    tokio::task::spawn_blocking(move || holds.recv());
    held
}

/// Stop is asked for while the files of a steer are read, after the execution
/// ended: the turn was stopped, whoever ends it.
#[test]
fn a_stop_while_a_steer_is_prepared_is_not_a_completed_turn() {
    with_one_reader(async {
        let mut second = Second::open().await;
        let turn = running(&mut second).await;
        let files = hold_files();
        let steers = Arc::clone(&second.runtime);
        let mut steer = steers.steer_turn(quick(&second, &turn));
        assert!(futures_util::poll!(&mut steer).is_pending());
        second.execution("session.execution.succeeded");
        second.said("after").await;

        second.server.idle.store(true, Ordering::Relaxed);
        second.stall("/interrupt");
        let stop = InterruptTurn {
            provider_thread: second.thread.clone(),
            provider_turn_id: turn,
            request_runtime_restart: false,
        };
        let stops = Arc::clone(&second.runtime);
        let stop = tokio::spawn(async move { stops.interrupt_turn(stop).await });
        second.reached_stall().await;
        drop(files);
        steer.await.unwrap_err();
        let ended = second.ended().await;
        assert!(
            matches!(ended, TerminalStatus::Interrupted { .. }),
            "{ended:?}"
        );
        second.server.release.notify_one();
        stop.await.unwrap().unwrap();
        // It was never sent.
        assert_eq!(second.requests("/prompt"), 1);
    });
}

/// Whoever sends a steer can stop waiting for it. One that was not sent yet is
/// forgotten, and the turn ends with its execution.
#[test]
fn a_steer_given_up_while_it_is_prepared_does_not_hold_the_turn() {
    with_one_reader(async {
        let mut second = Second::open().await;
        let turn = running(&mut second).await;
        let files = hold_files();
        let steers = Arc::clone(&second.runtime);
        let mut steer = steers.steer_turn(quick(&second, &turn));
        assert!(futures_util::poll!(&mut steer).is_pending());
        drop(steer);
        drop(files);
        second.execution("session.execution.succeeded");
        let ended = second.ended().await;
        assert!(
            matches!(ended, TerminalStatus::Completed { .. }),
            "{ended:?}"
        );
        second.turn("two").await;
        let calls = second.calls();
        assert!(!calls.iter().any(|(call, _)| call.contains("/inbox/")));
    });
}

/// One that was already sent may have arrived: it holds the turn no longer,
/// and is taken back before the next prompt.
#[tokio::test]
async fn a_steer_given_up_while_it_is_sent_is_taken_back() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.stall("/prompt");
    let steers = Arc::clone(&second.runtime);
    let input = quick(&second, &turn);
    let steer = tokio::spawn(async move { steers.steer_turn(input).await });
    second.reached_stall().await;
    steer.abort();
    assert!(steer.await.unwrap_err().is_cancelled());
    second.execution("session.execution.succeeded");
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Completed { .. }),
        "{ended:?}"
    );
    second.turn("two").await;
    let calls = second.calls();
    assert!(calls.iter().any(|(call, _)| call.contains("/inbox/")));
}
