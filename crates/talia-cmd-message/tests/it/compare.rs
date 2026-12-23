//! Every case of `tests/upstream/*.mjs`, decided here.

use serde_json::{Value, json};

use crate::run::{answer, decide, error_json, plan_json, services};

/// Where two JSON values differ, one line each.
fn differences(path: &str, ours: &Value, theirs: &Value, out: &mut Vec<String>) {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let at = format!("{path}.{key}");
                match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => differences(&at, a, b, out),
                    (a, b) => out.push(format!("{at}: {a:?} and not {b:?}")),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{path}[{index}]"), a, b, out);
            }
        }
        _ if ours != theirs => out.push(format!("{path}: {ours} and not {theirs}")),
        _ => {}
    }
}

/// The plan is upstream's decoded value, where a command's notice has the source
/// `command`; on the wire and in the store it is `background_command`.
fn as_encoded(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if key == "source" && *value == json!({ "kind": "command" }) {
                    *value = json!({ "kind": "background_command" });
                }
                as_encoded(value);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(as_encoded),
        _ => {}
    }
}

async fn check(name: &str) {
    let answer = answer(name);
    let decided = decide(&answer, services(&answer)).await;
    let mut wrong = Vec::new();
    match (&decided.outcome, answer["result"].get("error")) {
        // Upstream stored only the receipt of a command that changes nothing.
        (Ok(plan), None) if answer["plan"].is_null() => {
            assert!(plan.events.is_empty() && plan.effects.is_empty(), "{name}");
        }
        (Ok(plan), None) => {
            let mut theirs = answer["plan"].clone();
            as_encoded(&mut theirs);
            differences("plan", &plan_json(plan), &theirs, &mut wrong);
        }
        (Err(error), Some(theirs)) => {
            let cause = &theirs["cause"];
            // The user is shown the first cause that has words.
            let words = cause.get("message").filter(|words| **words != "");
            let cause = words.or(cause.get("cause")).unwrap_or(cause);
            let theirs =
                json!({ "tag": theirs["tag"], "message": theirs["message"], "cause": cause });
            let mut ours = error_json(error);
            // The engine says so of a refused edit or command with files, once its receipt
            // is stored.
            let files = answer["command"]["attachments"].as_array();
            let edits = answer["command"]["type"] == "queued-run.edit";
            if (edits || files.is_some_and(|files| !files.is_empty()))
                && ours["tag"] == "OrchestratorDispatchError"
            {
                assert_eq!(theirs["tag"], "OrchestratorCommandRejectedError");
                ours["tag"] = theirs["tag"].clone();
                ours["message"] = theirs["message"].clone();
            }
            differences("error", &ours, &theirs, &mut wrong);
        }
        (Ok(plan), Some(error)) => panic!("{name}: planned {plan:?} and not {error}"),
        (Err(error), None) => panic!("{name}: refused with {}", error_json(error)),
    }
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
    // The large read must be upstream's own, because what it leaves out matters.
    let large = decided
        .own_reads
        .iter()
        .find(|read| read[1].get("recentCommandRuns").is_some());
    assert_eq!(large, None, "{name}: a read upstream does not make");
}

/// An answer to a question the agent asked in a message is one of these too. It
/// joins the turn that runs, or starts the next one.
#[tokio::test]
async fn answers_to_questions() {
    for name in [
        "respond-message-running",
        "respond-message",
        "respond-message-model",
        "respond-message-attachment",
    ] {
        let theirs = "../../../../talia-cmd-control/tests/upstream/expected";
        check(&format!("{theirs}/{name}")).await;
    }
}

/// All of `forked.mjs`: a new recording needs no line here.
#[tokio::test]
async fn forks_side_chats_and_merges() {
    assert!(check_all(&["fork-", "side-", "merge-"]).await > 30);
}

/// All of `guests.mjs`: what a guest wrote goes out as the guest's words.
#[tokio::test]
async fn messages_of_guests() {
    assert!(check_all(&["guest-"]).await > 10);
}

async fn check_all(starts: &[&str]) -> usize {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/upstream/expected");
    let mut count = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let name = file.unwrap().file_name().into_string().unwrap();
        let name = name.trim_end_matches(".json");
        if starts.iter().any(|of| name.starts_with(of)) {
            count += 1;
            println!("{name}");
            check(name).await;
        }
    }
    count
}

/// A turn that declares a result: who owes it, also after a restart cut the run
/// off, and what is handed in.
#[tokio::test]
async fn declared_results() {
    for name in [
        "output-asked",
        "output-asked-busy",
        "output-asked-steer",
        "output-asked-command",
        "output-asked-bad-schema",
        "output-resumed",
        "output-restart-continued",
        "output-submit",
        "output-submit-owed",
        "output-submit-not-asked",
        "output-submit-queued",
        "output-submit-stopped",
        "output-submit-interrupted",
    ] {
        check(name).await;
    }
}

macro_rules! cases {
    ($($test:ident: $name:literal),* $(,)?) => {$(
        #[tokio::test]
        async fn $test() {
            check($name).await;
        }
    )*};
}

cases! {
    first: "first",
    first_web: "first-web",
    first_named_thread: "first-named-thread",
    create_with_message: "create-with-message",
    create_in_worktree: "create-in-worktree",
    wake: "wake",
    wake_while_running: "wake-while-running",
    wake_behind_queue: "wake-behind-queue",
    wake_held_queue: "wake-held-queue",
    wake_snoozed: "wake-snoozed",
    wake_changed_model: "wake-changed-model",
    wake_starts: "wake-starts",
    wake_of_user: "wake-of-user",
    launch_notice: "launch-notice",
    launch_notice_running: "launch-notice-running",
    launch_notice_unproven: "launch-notice-unproven",
    launch_notice_behind_queue: "launch-notice-behind-queue",
    launch_notice_after_stop: "launch-notice-after-stop",
    link_notice: "link-notice",
    link_notice_running: "link-notice-running",
    link_notice_behind_queue: "link-notice-behind-queue",
    notice_command: "notice-command",
    notice_command_running: "notice-command-running",
    notice_command_goal: "notice-command-goal",
    notice_command_goal_paused: "notice-command-goal-paused",
    notice_command_goal_slash: "notice-command-goal-slash",
    notice_watch: "notice-watch",
    notice_watch_running: "notice-watch-running",
    notice_watch_goal: "notice-watch-goal",
    notice_monitor_goal: "notice-monitor-goal",
    notice_task_goal: "notice-task-goal",
    notice_delegated_running: "notice-delegated-running",
    continue_run: "continue",
    continue_behind_queue: "continue-behind-queue",
    continue_task: "continue-task",
    continue_lost_work: "continue-lost-work",
    continue_lost_server: "continue-lost-server",
    continue_ended: "continue-ended",
    continue_failed_start: "continue-failed-start",
    continue_twice: "continue-twice",
    continue_newer: "continue-newer",
    continue_other_agent: "continue-other-agent",
    continue_stopped: "continue-stopped",
    continue_settled: "continue-settled",
    continue_unknown: "continue-unknown",
    second: "second",
    second_capture_pending: "second-capture-pending",
    attachments: "attachments",
    changed_model: "changed-model",
    changed_model_before: "changed-model-before",
    changed_mode: "changed-mode",
    first_other_provider: "first-other-provider",
    archived: "archived",
    deleted: "deleted",
    missing_thread: "missing-thread",
    snoozed: "snoozed",
    settled: "settled",
    unsettled_by_hand: "unsettled-by-hand",
    idle_compact: "idle-compact",
    idle_compact_cold: "idle-compact-cold",
    idle_compact_small: "idle-compact-small",
    idle_compact_busy: "idle-compact-busy",
    idle_compact_settled: "idle-compact-settled",
    idle_compact_snoozed: "idle-compact-snoozed",
    idle_compact_archived: "idle-compact-archived",
    idle_compact_result_owed: "idle-compact-result-owed",
    after_compact: "after-compact",
    compact_first: "compact-first",
    fresh_context: "fresh-context",
    after_fresh_context: "after-fresh-context",
    defer_start: "defer-start",
    resume_interrupted: "resume-interrupted",
    resume_completed: "resume-completed",
    resume_after_stopped_setup: "resume-after-stopped-setup",
    scheduled: "scheduled",
    from_agent: "from-agent",
    goal: "goal",
    goal_pause: "goal-pause",
    too_long: "too-long",
    too_long_with_quote: "too-long-with-quote",
    long_with_quote: "long-with-quote",
    unknown_provider: "unknown-provider",
    steer_after_completion: "steer-after-completion",
    queue: "queue",
    queue_explicit: "queue-explicit",
    queue_while_starting: "queue-while-starting",
    queue_while_preparing: "queue-while-preparing",
    queue_changed_model: "queue-changed-model",
    queue_behind_changed_model: "queue-behind-changed-model",
    queue_other_provider: "queue-other-provider",
    queue_fresh_context: "queue-fresh-context",
    queue_slash_command: "queue-slash-command",
    queue_held_released: "queue-held-released",
    queue_held_agent: "queue-held-agent",
    queue_agent_order: "queue-agent-order",
    queue_after_failed_setup: "queue-after-failed-setup",
    queue_held_idle: "queue-held-idle",
    answer_held_queue: "answer-held-queue",
    queue_unsupported: "queue-unsupported",
    steer_auto: "steer-auto",
    steer_acknowledged: "steer-acknowledged",
    steer_explicit: "steer-explicit",
    steer_changed_model: "steer-changed-model",
    steer_rejected_model: "steer-rejected-model",
    steer_from_agent: "steer-from-agent",
    steer_above_limit: "steer-above-limit",
    steer_scheduled: "steer-scheduled",
    steer_scheduled_other_model: "steer-scheduled-other-model",
    steer_secret_request: "steer-secret-request",
    restart_secret_request: "restart-secret-request",
    steer_question_from_agent: "steer-question-from-agent",
    steer_question: "steer-question",
    steer_goal: "steer-goal",
    steer_goal_queues: "steer-goal-queues",
    steer_goal_status: "steer-goal-status",
    steer_goal_held: "steer-goal-held",
    steer_compact: "steer-compact",
    restart_compact: "restart-compact",
    steer_logout: "steer-logout",
    steer_while_stopping: "steer-while-stopping",
    auto_while_stopping: "auto-while-stopping",
    restart_while_stopping: "restart-while-stopping",
    steer_unknown_run: "steer-unknown-run",
    steer_queued_run: "steer-queued-run",
    steer_starting: "steer-starting",
    steer_starting_limited: "steer-starting-limited",
    steer_starting_goal: "steer-starting-goal",
    steer_unsupported: "steer-unsupported",
    steer_starting_unsupported: "steer-starting-unsupported",
    steer_files_refused: "steer-files-refused",
    steer_files_restart: "steer-files-restart",
    restart: "restart",
    restart_changed_model: "restart-changed-model",
    restart_session: "restart-session",
    restart_as_next_turn: "restart-as-next-turn",
    steer_other_provider: "steer-other-provider",
    declined: "declined",
    declined_behind_queue: "declined-behind-queue",
    declined_in_order: "declined-in-order",
    declined_after_end: "declined-after-end",
    declined_after_stop: "declined-after-stop",
    declined_moved_on: "declined-moved-on",
    declined_held_queue: "declined-held-queue",
    promote: "promote",
    promote_one_of_three: "promote-one-of-three",
    promote_acknowledged: "promote-acknowledged",
    promote_changed_model: "promote-changed-model",
    promote_model_changed_meanwhile: "promote-model-changed-meanwhile",
    promote_other_provider: "promote-other-provider",
    promote_restart: "promote-restart",
    promote_declined: "promote-declined",
    promote_starting: "promote-starting",
    promote_starting_limited: "promote-starting-limited",
    promote_starting_unsupported: "promote-starting-unsupported",
    promote_starting_goal: "promote-starting-goal",
    promote_while_compacting: "promote-while-compacting",
    promote_while_compacting_stopped: "promote-while-compacting-stopped",
    promote_while_compacting_goal: "promote-while-compacting-goal",
    promote_fresh: "promote-fresh",
    promote_wants_result: "promote-wants-result",
    promote_command: "promote-command",
    promote_command_behind: "promote-command-behind",
    promote_own_turn: "promote-own-turn",
    promote_own_turn_behind: "promote-own-turn-behind",
    promote_goal: "promote-goal",
    promote_goal_status: "promote-goal-status",
    promote_goal_pause: "promote-goal-pause",
    promote_stopping: "promote-stopping",
    promote_goal_stopping: "promote-goal-stopping",
    promote_unknown_target: "promote-unknown-target",
    promote_ended_target: "promote-ended-target",
    promote_not_queued: "promote-not-queued",
    promote_deleted_thread: "promote-deleted-thread",
    promote_scheduled: "promote-scheduled",
    promote_scheduled_other_model: "promote-scheduled-other-model",
    promote_scheduled_command: "promote-scheduled-command",
    promote_scheduled_own_turn: "promote-scheduled-own-turn",
    cancel: "cancel",
    cancel_one_of_three: "cancel-one-of-three",
    cancel_declined: "cancel-declined",
    cancel_running: "cancel-running",
    cancel_unknown: "cancel-unknown",
    cancel_guest: "cancel-guest",
    cancel_guest_waiting: "cancel-guest-waiting",
    promote_wake: "promote-wake",
    cancel_wake: "cancel-wake",
    cancel_wake_of_one: "cancel-wake-of-one",
    reorder_to_front: "reorder-to-front",
    reorder_to_end: "reorder-to-end",
    reorder_between: "reorder-between",
    reorder_same_place: "reorder-same-place",
    reorder_not_queued: "reorder-not-queued",
    reorder_before_running: "reorder-before-running",
    reorder_before_itself: "reorder-before-itself",
    edit: "edit",
    edit_keeps_files: "edit-keeps-files",
    edit_drops_file: "edit-drops-file",
    edit_context: "edit-context",
    edit_model: "edit-model",
    edit_provider: "edit-provider",
    edit_declined: "edit-declined",
    edit_parked: "edit-parked",
    edit_parked_command: "edit-parked-command",
    edit_parked_limited: "edit-parked-limited",
    edit_goal_pause: "edit-goal-pause",
    edit_wants_result: "edit-wants-result",
    edit_wants_result_command: "edit-wants-result-command",
    edit_empty: "edit-empty",
    edit_running: "edit-running",
    edit_guest: "edit-guest",
    edit_wake: "edit-wake",
    reorder_wake: "reorder-wake",
    reorder_before_wake: "reorder-before-wake",
    reorder_behind_wake: "reorder-behind-wake",
    resume: "resume",
    resume_empty: "resume-empty",
    resume_while_running: "resume-while-running",
    resume_after_failure: "resume-after-failure",
    resume_usage_limit: "resume-usage-limit",
    resume_failed_setup: "resume-failed-setup",
    resume_deleted: "resume-deleted",
    start_now: "start-now",
    start_now_first: "start-now-first",
    start_now_usage_limit: "start-now-usage-limit",
    start_now_while_running: "start-now-while-running",
    start_now_ended: "start-now-ended",
    switch_account: "switch-account",
    switch_account_back: "switch-account-back",
    switch_account_back_later: "switch-account-back-later",
    switch_shared_home: "switch-shared-home",
    switch_shared_home_busy: "switch-shared-home-busy",
    switch_account_busy: "switch-account-busy",
    switch_picked_before: "switch-picked-before",
    switch_other_agent: "switch-other-agent",
    switch_after_trouble: "switch-after-trouble",
    switch_after_compaction: "switch-after-compaction",
    switch_after_fresh: "switch-after-fresh",
    switch_fresh: "switch-fresh",
    switch_long: "switch-long",
    switch_not_told: "switch-not-told",
    switch_unknown: "switch-unknown",
    switch_restart: "switch-restart",
    switch_restart_back: "switch-restart-back",
    switch_restart_shared_home: "switch-restart-shared-home",
    imported: "imported",
    imported_second: "imported-second",
    imported_switch: "imported-switch",
    imported_switch_after_failure: "imported-switch-after-failure",
}

/// The continuation the server sends once a usage limit reset, and every way it
/// is no longer wanted.
#[tokio::test]
async fn continuations_after_a_usage_limit() {
    for name in [
        "limit-resume",
        "limit-resume-early",
        "limit-resume-other-request",
        "limit-resume-not-armed",
        "limit-resume-off",
        "limit-resume-snoozed",
        "limit-resume-settled",
        "limit-resume-archived",
        "limit-resume-after-a-turn",
        "limit-resume-refused-again",
        "limit-resume-refused-again-early",
    ] {
        check(name).await;
    }
}
