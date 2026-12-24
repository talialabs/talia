use super::*;

fn run(ordinal: u32, status: &str) -> Run {
    Run {
        id: format!("run-{ordinal}"),
        status: status.to_owned(),
        ordinal: i64::from(ordinal),
        active_attempt_id: Some(format!("attempt-{ordinal}")),
        ..Run::default()
    }
}

fn mark(turn: u32) -> Mark {
    Mark {
        id: format!("checkpoint-{turn}"),
        scope: "scope".to_owned(),
        run: (turn > 0).then(|| format!("run-{turn}")),
        turn: (turn > 0).then_some(turn),
        ordinal_in_scope: turn,
        status: "ready".to_owned(),
        conversation_only: false,
    }
}

fn turn(ordinal: u32) -> ProviderTurn {
    ProviderTurn {
        id: format!("turn-{ordinal}"),
        provider_thread_id: Some("agent".to_owned()),
        run_attempt_id: Some(format!("attempt-{ordinal}")),
        ordinal: i64::from(ordinal),
        ..ProviderTurn::default()
    }
}

/// A thread of three finished turns, each with its checkpoint, and the one from before them.
fn facts() -> Facts {
    Facts {
        thread: ThreadRecord {
            id: "thread".to_owned(),
            active_provider_thread_id: Some("agent".to_owned()),
            model_selection: Selection {
                instance_id: "claude".to_owned(),
            },
            ..ThreadRecord::default()
        },
        scopes: vec![Scope {
            id: "scope".to_owned(),
            repository_path: None,
            ..Scope::default()
        }],
        marks: (0..=3).map(mark).collect(),
        agents: vec![ProviderThread {
            id: "agent".to_owned(),
            provider_session_id: Some("session".to_owned()),
            provider_instance_id: Some("claude".to_owned()),
            app_thread_id: Some("thread".to_owned()),
            first_run_ordinal: Some(1),
            last_run_ordinal: Some(3),
            ..ProviderThread::default()
        }],
        turns: (1..=3).map(turn).collect(),
        attempts: Vec::new(),
        runs: (1..=3).map(|n| run(n, "completed")).collect(),
        targets: HashMap::new(),
        ..Facts::default()
    }
}

/// Each turn is a message and an answer.
fn said() -> Vec<Said<'static>> {
    [("ask-1", "run-1"), ("ask-2", "run-2"), ("ask-3", "run-3")]
        .into_iter()
        .flat_map(|(item, run)| {
            [
                Said {
                    item,
                    run,
                    by_user: true,
                    starts: true,
                },
                Said {
                    item: "answer",
                    run,
                    by_user: false,
                    starts: false,
                },
            ]
        })
        .collect()
}

fn found(facts: &Facts, more_history: bool) -> Vec<(String, u32)> {
    let mut found: Vec<_> = targets(facts, &said(), more_history).into_iter().collect();
    found.sort();
    found
}

fn pairs(pairs: &[(&str, u32)]) -> Vec<(String, u32)> {
    pairs.iter().map(|(a, b)| ((*a).to_owned(), *b)).collect()
}

#[test]
fn each_message_goes_back_to_the_turn_before_it() {
    let all = pairs(&[("ask-1", 0), ("ask-2", 1), ("ask-3", 2)]);
    assert_eq!(found(&facts(), false), all);
}

#[test]
fn the_first_loaded_message_has_no_way_back_while_older_ones_are_not_there() {
    assert_eq!(found(&facts(), true), pairs(&[("ask-2", 1), ("ask-3", 2)]));
}

#[test]
fn without_a_checkpoint_of_the_start_the_first_message_cannot_be_edited() {
    let mut facts = facts();
    facts.marks.remove(0);
    assert_eq!(found(&facts, false), pairs(&[("ask-2", 1), ("ask-3", 2)]));
}

#[test]
fn a_message_that_steered_a_turn_cannot_be_edited() {
    let facts = facts();
    let mut said = said();
    said.push(Said {
        item: "steer",
        run: "run-3",
        by_user: true,
        starts: false,
    });
    assert!(!targets(&facts, &said, false).contains_key("steer"));
}

#[test]
fn the_message_of_a_turn_that_is_not_over_cannot_be_edited() {
    for status in ["queued", "preparing", "starting", "running", "waiting"] {
        let mut facts = facts();
        status.clone_into(&mut facts.runs[2].status);
        assert_eq!(
            found(&facts, false),
            pairs(&[("ask-1", 0), ("ask-2", 1)]),
            "{status}"
        );
    }
}

#[test]
fn a_turn_needs_the_agents_own_record_and_a_checkpoint() {
    // No checkpoint of the second turn, or only a discarded one: nothing to go back to before the
    // third.
    let mut without = facts();
    without.marks.remove(2);
    assert_eq!(found(&without, false), pairs(&[("ask-1", 0), ("ask-2", 1)]));
    let mut stale = facts();
    "stale".clone_into(&mut stale.marks[2].status);
    assert_eq!(found(&stale, false), pairs(&[("ask-1", 0), ("ask-2", 1)]));
    // Another agent's thread had the turn.
    let mut other = facts();
    other.turns[1].provider_thread_id = Some("old".to_owned());
    assert_eq!(found(&other, false), pairs(&[("ask-1", 0), ("ask-2", 1)]));
    // No provider turn at all, then one found through the attempt.
    let mut lost = facts();
    lost.turns[1].run_attempt_id = None;
    assert_eq!(found(&lost, false).len(), 2);
    lost.attempts.push(Attempt {
        id: "attempt-2".to_owned(),
        provider_turn_id: Some("turn-2".to_owned()),
        ..Attempt::default()
    });
    assert_eq!(found(&lost, false).len(), 3);
}

#[test]
fn nothing_can_be_edited_without_the_agents_session_or_with_another_provider_chosen() {
    let mut no_session = facts();
    no_session.agents[0].provider_session_id = None;
    assert_eq!(found(&no_session, false), []);
    let mut switched = facts();
    "codex".clone_into(&mut switched.thread.model_selection.instance_id);
    assert_eq!(found(&switched, false), []);
    let mut none = facts();
    none.thread.active_provider_thread_id = None;
    assert_eq!(found(&none, false), []);
}

#[test]
fn the_checkpoint_is_the_newest_of_the_threads_own_folder() {
    let mut facts = facts();
    facts.scopes.push(Scope {
        id: "repository".to_owned(),
        repository_path: Some("lib".to_owned()),
        ..Scope::default()
    });
    facts.marks.push(Mark {
        id: "of-repository".to_owned(),
        scope: "repository".to_owned(),
        ..mark(2)
    });
    facts.marks.push(Mark {
        id: "discarded".to_owned(),
        status: "stale".to_owned(),
        ..mark(2)
    });
    assert_eq!(mark_for(&facts, 2).expect("one").id, "checkpoint-2");
    facts.marks.push(Mark {
        id: "again".to_owned(),
        ..mark(2)
    });
    assert_eq!(mark_for(&facts, 2).expect("one").id, "again");
    assert_eq!(mark_for(&facts, 7), None);
}

#[test]
fn a_checkpoint_without_a_run_counts_only_as_the_start_or_as_a_conversation() {
    let mut facts = facts();
    facts.marks = vec![Mark {
        turn: None,
        ordinal_in_scope: 2,
        ..mark(2)
    }];
    assert_eq!(mark_for(&facts, 2), None);
    facts.marks[0].conversation_only = true;
    assert!(mark_for(&facts, 2).is_some());
    facts.marks = vec![mark(0)];
    assert!(mark_for(&facts, 0).is_some());
}

#[test]
fn files_come_back_only_in_a_worktree_from_a_ready_checkpoint() {
    let restore = |mark: &Mark, worktree| file_restore(&facts(), mark, worktree, None);
    assert_eq!(restore(&mark(1), true), Some(Restore::Files));
    assert_eq!(restore(&mark(1), false), None);
    for status in ["missing", "error", "stale"] {
        let mark = Mark {
            status: status.to_owned(),
            ..mark(1)
        };
        assert_eq!(restore(&mark, true), None, "{status}");
    }
    let talk = Mark {
        conversation_only: true,
        ..mark(1)
    };
    assert_eq!(restore(&talk, true), None);
}

#[test]
fn a_task_folders_repositories_come_back_where_one_can() {
    let missing = Mark {
        status: "missing".to_owned(),
        ..mark(1)
    };
    let of = |turn: u32, status: &str| Mark {
        scope: "lib".to_owned(),
        status: status.to_owned(),
        ..mark(turn)
    };
    let restore = |marks: Vec<Mark>, project_is_worktree| {
        let mut facts = facts();
        facts.scopes.push(Scope {
            id: "lib".to_owned(),
            repository_path: Some("lib".to_owned()),
            ..Scope::default()
        });
        facts.marks.extend(marks);
        file_restore(&facts, &missing, true, project_is_worktree)
    };
    let can = Some(Restore::Repositories);
    assert_eq!(restore(vec![of(1, "ready")], Some(false)), can);
    // Not before the folder has answered, and not where the project itself is the worktree.
    assert_eq!(restore(vec![of(1, "ready")], None), None);
    assert_eq!(restore(vec![of(1, "ready")], Some(true)), None);
    assert_eq!(restore(Vec::new(), Some(false)), None);
    // A later run's own snapshot holds its changes, not the state before them.
    assert_eq!(restore(vec![of(2, "ready")], Some(false)), None);
    // Where the repository joined later, the snapshot taken then has no run.
    let joined = Mark {
        run: None,
        ..of(2, "ready")
    };
    assert_eq!(restore(vec![joined.clone()], Some(false)), can);
    // A run in between whose snapshot failed may have changed it unrecorded.
    let failed = Mark {
        ordinal_in_scope: 2,
        ..of(2, "error")
    };
    let later = Mark {
        ordinal_in_scope: 3,
        run: None,
        ..of(3, "ready")
    };
    assert_eq!(restore(vec![failed, later], Some(false)), None);
}

#[test]
fn what_refuses_a_rewind() {
    let fine = Conditions {
        supported: true,
        connected: true,
        environment: "devbox",
        busy: false,
    };
    assert_eq!(refusal(fine), None);
    let unsupported = Conditions {
        supported: false,
        ..fine
    };
    assert!(
        refusal(unsupported)
            .expect("why")
            .contains("does not support")
    );
    let away = Conditions {
        connected: false,
        ..fine
    };
    assert_eq!(
        refusal(away).as_deref(),
        Some("Reconnect devbox before reverting checkpoints.")
    );
    let busy = Conditions { busy: true, ..fine };
    assert_eq!(
        refusal(busy).as_deref(),
        Some("Interrupt the current turn before reverting checkpoints.")
    );
}

#[test]
fn a_provider_can_unless_the_configuration_says_no() {
    let config = json!({"providers": [
        {"instanceId": "claude"},
        {"instanceId": "old", "supportsConversationRollback": false},
        {"instanceId": "new", "supportsConversationRollback": true},
    ]});
    assert!(supported(&config, "claude"));
    assert!(supported(&config, "new"));
    assert!(!supported(&config, "old"));
    assert!(!supported(&config, "unknown"));
    assert!(!supported(&Value::Null, "claude"));
    let mut facts = facts();
    assert_eq!(instance(&facts), "claude");
    facts.agents[0].provider_instance_id = None;
    "codex".clone_into(&mut facts.thread.model_selection.instance_id);
    assert_eq!(instance(&facts), "codex");
}

#[test]
fn the_command_names_the_checkpoint_and_says_whether_files_go_back() {
    let command = command("thread", "command:1", &mark(1), false);
    assert_eq!(
        command,
        json!({"type": "checkpoint.rollback", "commandId": "command:1", "threadId": "thread",
            "scopeId": "scope", "checkpointId": "checkpoint-1", "restoreFiles": false})
    );
}

#[test]
fn a_rewind_needs_a_finished_turn_that_it_would_discard() {
    assert!(watch(&facts(), "r", 2).is_some());
    assert_eq!(watch(&facts(), "r", 3), None);
    let mut running = facts();
    "running".clone_into(&mut running.runs[2].status);
    assert_eq!(watch(&running, "r", 2), None);
}

/// As the server leaves it after going back to `turn`.
fn rewound(turn: u32) -> Facts {
    let mut facts = facts();
    for run in &mut facts.runs {
        if run.ordinal > i64::from(turn) {
            "rolled_back".clone_into(&mut run.status);
        }
    }
    facts.agents[0].last_run_ordinal = (turn > 0).then_some(turn);
    facts
}

#[test]
fn done_when_the_answer_and_the_conversation_and_the_runs_say_so() {
    let watching = watch(&facts(), "r", 1).expect("to watch");
    assert_eq!(outcome(&facts(), &watching, true), Outcome::Waiting);
    assert_eq!(outcome(&rewound(1), &watching, false), Outcome::Waiting);
    assert_eq!(outcome(&rewound(1), &watching, true), Outcome::Done(vec![]));
    // The runs are not rolled back yet.
    let mut half = rewound(1);
    "completed".clone_into(&mut half.runs[2].status);
    assert_eq!(outcome(&half, &watching, true), Outcome::Waiting);
    // Or the conversation is not cut yet.
    let mut uncut = rewound(1);
    uncut.agents[0].last_run_ordinal = Some(3);
    assert_eq!(outcome(&uncut, &watching, true), Outcome::Waiting);
}

#[test]
fn going_back_to_the_start_can_begin_another_conversation() {
    let watching = watch(&facts(), "r", 0).expect("to watch");
    assert_eq!(outcome(&rewound(0), &watching, true), Outcome::Done(vec![]));
    let mut fresh = rewound(0);
    fresh.agents[0].last_run_ordinal = Some(3);
    fresh.agents.push(ProviderThread {
        id: "new".to_owned(),
        provider_instance_id: Some("claude".to_owned()),
        app_thread_id: Some("thread".to_owned()),
        last_run_ordinal: None,
        ..ProviderThread::default()
    });
    assert_eq!(outcome(&fresh, &watching, true), Outcome::Done(vec![]));
    // Not a subagent's, nor another thread's.
    fresh.agents[1].owner_node_id = Some("node".to_owned());
    assert_eq!(outcome(&fresh, &watching, true), Outcome::Waiting);
}

#[test]
fn a_rewind_that_the_server_gave_up_says_why_and_only_for_this_request() {
    let watching = watch(&facts(), "r", 1).expect("to watch");
    let mut failed = facts();
    failed.thread.rollback_failure = Some(Failure {
        request_id: "other".to_owned(),
        message: "no".to_owned(),
    });
    assert_eq!(outcome(&failed, &watching, true), Outcome::Waiting);
    failed.thread.rollback_failure = Some(Failure {
        request_id: "r".to_owned(),
        message: "The rollback failed.".to_owned(),
    });
    assert_eq!(
        outcome(&failed, &watching, false),
        Outcome::Failed("The rollback failed.".to_owned())
    );
}

#[test]
fn repositories_left_as_they_were_are_named() {
    let watching = watch(&facts(), "r", 1).expect("to watch");
    let mut done = rewound(1);
    done.thread.rollback_unrestored = Some(Unrestored {
        request_id: "r".to_owned(),
        repositories: vec!["lib".to_owned()],
    });
    let Outcome::Done(names) = outcome(&done, &watching, true) else {
        panic!("done");
    };
    let warning = unrestored_warning(&names).expect("a warning");
    assert!(warning.contains("lib had no snapshot") && warning.contains("it keeps"));
    let two = unrestored_warning(&["a".to_owned(), "b".to_owned()]).expect("a warning");
    assert!(two.contains("a, b") && two.contains("they keep"));
    assert_eq!(unrestored_warning(&[]), None);
}

#[test]
fn attachments_are_carried_or_the_rewind_is_refused() {
    let stored = [
        json!({"type": "image", "id": "a", "name": "shot.png", "mimeType": "image/png"}),
        json!({"type": "file", "id": "b", "name": "log.csv", "mimeType": "text/csv"}),
    ];
    let both = carried(&stored).expect("both");
    assert_eq!(
        both.iter().map(|one| one.picture).collect::<Vec<_>>(),
        [true, false]
    );
    assert_eq!(resource(&both[1])["resource"]["fileName"], "log.csv");
    let odd = [json!({"type": "voice", "id": "c", "name": "n", "mimeType": "audio/x"})];
    assert_eq!(carried(&odd), Err(UNKNOWN_ATTACHMENT));
    assert_eq!(carried(&[json!({"type": "file"})]), Err(UNKNOWN_ATTACHMENT));
}

#[test]
fn context_that_cannot_be_put_back_refuses() {
    assert!(!loses_context(&Value::Null));
    let kept = json!({"records": [{"kind": "image"}, {"kind": "file"}, {"kind": "thread"},
        {"kind": "environment"}]});
    assert!(!loses_context(&kept));
    for kind in ["element", "preview-annotation", "something-new"] {
        let context = json!({"records": [{"kind": "file"}, {"kind": kind}]});
        assert!(loses_context(&context), "{kind}");
    }
    let lines = json!({"records": [{"kind": "terminal", "contextId": "t"},
        {"kind": "review-comment", "contextId": "r"}, {"kind": "file", "contextId": "f"}]});
    assert!(!loses_context(&lines));
    let carried: Vec<_> = carried_context(&lines)
        .iter()
        .map(|one| one["contextId"].clone())
        .collect();
    assert_eq!(carried, ["t", "r", "f"]);
    // A comment on a pull request has nowhere to go back to.
    let pull = json!({"records": [{"kind": "review-comment", "pullRequest": {"number": 1}}]});
    assert!(loses_context(&pull));
}

#[test]
fn the_text_comes_back_as_it_was_written() {
    assert_eq!(restored_prompt("  hello\nthere  ", &[]), "hello\nthere");
    assert_eq!(restored_prompt("Ultrathink:\nthink", &[]), "think");
    let only = "[User attached one or more files without additional text. Respond using the \
        conversation context and the attached files.]";
    assert_eq!(restored_prompt(only, &[]), "");
    assert_eq!(
        restored_prompt("PLEASE IMPLEMENT THIS PLAN:\n# Plan", &[]),
        ""
    );
}

#[test]
fn a_chip_stays_as_its_words_except_in_code() {
    let chip = "[notes.md](t3-context://v1/thread/abc)";
    assert_eq!(
        restored_prompt(
            &format!("see {chip} and ![a.png](t3-context://v1/image/x) now"),
            &[]
        ),
        "see notes.md and a.png now"
    );
    let code = format!("```\n{chip}\n```");
    assert_eq!(restored_prompt(&code, &[]), code);
    // What only looks like one stays whole.
    let not = "[a](t3-context://v1/thread/abc def) [b] (t3-context://v1/x)";
    assert_eq!(restored_prompt(not, &[]), not);
    assert_eq!(
        restored_prompt("](t3-context://v1/x)", &[]),
        "](t3-context://v1/x)"
    );
}

#[test]
fn a_chip_of_what_goes_back_stays_a_chip() {
    let kept = [json!({"contextId": "terminal_1"})];
    let sent = "see [Zsh line 3](t3-context://v1/terminal/terminal_1) and \
        [a.rs](t3-context://v1/thread/other)";
    assert_eq!(
        restored_prompt(sent, &kept),
        "see [Zsh line 3](t3-context://v1/terminal/terminal_1) and a.rs"
    );
}

#[test]
fn what_was_typed_stays_in_front_of_what_comes_back() {
    assert_eq!(joined("", "old"), "old");
    assert_eq!(joined("new", ""), "new");
    assert_eq!(joined("new", "old"), "new\n\nold");
}
