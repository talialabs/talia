//! Every command, with upstream's names and texts.

use crate::spec::{Flag, Kind, Positional, Spec};

const BASE_DIR: Flag = Flag {
    name: "base-dir",
    kind: Kind::Text,
    description: "Explicit talia data directory; runtime state is stored under userdata. Default: ~/.talia.",
};

const JSON: Flag = Flag {
    name: "json",
    kind: Kind::Switch,
    description: "Print JSON instead of text.",
};

const fn group(name: &'static str, description: &'static str, commands: &'static [Spec]) -> Spec {
    Spec {
        name,
        description,
        arguments: &[],
        flags: &[],
        commands,
        required: &[],
        optional: 0,
    }
}

const fn leaf(
    name: &'static str,
    description: &'static str,
    arguments: &'static [Positional],
    flags: &'static [Flag],
) -> Spec {
    Spec {
        name,
        description,
        arguments,
        flags,
        commands: &[],
        required: &[],
        optional: 0,
    }
}

const THREAD: Positional = Positional {
    name: "thread",
    description: "Thread id.",
};
const MESSAGE: Positional = Positional {
    name: "message",
    description: "Message for the agent, or - to read it from stdin.",
};
const PROVIDER: Flag = Flag {
    name: "provider",
    kind: Kind::Text,
    description: "Provider instance id. Pass with --model.",
};
const OPTION: Flag = Flag {
    name: "option",
    kind: Kind::Text,
    description: "Model option as id=value (Codex: reasoningEffort=high; Claude: effort=high). Ids depend on the model. Repeat for more. Needs --provider and --model.",
};
const OUTPUT_SCHEMA: Flag = Flag {
    name: "output-schema",
    kind: Kind::Text,
    description: "File holding a JSON Schema. The agent must return data matching it; --wait --json prints it as `output`.",
};
const WAIT: Flag = Flag {
    name: "wait",
    kind: Kind::Switch,
    description: "Wait for the agent to finish and print its reply. Exits 1 if the run fails and 2 if it waits for an answer.",
};

const THREAD_COMMANDS: &[Spec] = &[
    leaf(
        "list",
        "List a project's threads, newest first.",
        &[],
        &[
            BASE_DIR,
            Flag {
                name: "project",
                kind: Kind::Text,
                description: "Project id or a path inside the project. Defaults to this directory.",
            },
            JSON,
        ],
    ),
    leaf(
        "start",
        "Start a thread in a project and print its id.",
        &[
            Positional {
                name: "project",
                description: "Project id or a path inside the project, such as .",
            },
            MESSAGE,
        ],
        &[
            BASE_DIR,
            Flag {
                name: "title",
                kind: Kind::Text,
                description: "Thread title. Defaults to the message's first line.",
            },
            Flag {
                name: "generate-title",
                kind: Kind::Switch,
                description: "Generate the thread's title from the message. Until it's ready, the thread shows --title or the first line.",
            },
            PROVIDER,
            Flag {
                name: "model",
                kind: Kind::Text,
                description: "Model slug. Defaults to the project's default model.",
            },
            OPTION,
            Flag {
                name: "worktree",
                kind: Kind::Text,
                description: "Run in a new git worktree based on this branch, tag, or commit, instead of the project folder.",
            },
            Flag {
                name: "branch",
                kind: Kind::Text,
                description: "Branch name for the new worktree.",
            },
            OUTPUT_SCHEMA,
            WAIT,
            JSON,
        ],
    ),
    leaf(
        "send",
        "Send a message to a thread. A busy thread gets it as its next turn; nothing is interrupted. A thread waiting on a question gets it as the answer.",
        &[THREAD, MESSAGE],
        &[BASE_DIR, OUTPUT_SCHEMA, WAIT, JSON],
    ),
    leaf(
        "show",
        "Show a thread's state and its latest messages.",
        &[THREAD],
        &[
            BASE_DIR,
            Flag {
                name: "messages",
                kind: Kind::Count,
                description: "How many of the latest messages to print.",
            },
            JSON,
        ],
    ),
    leaf(
        "configure",
        "Show a thread's provider, model, and options, or change them with --provider and --model.",
        &[THREAD],
        &[
            BASE_DIR,
            PROVIDER,
            Flag {
                name: "model",
                kind: Kind::Text,
                description: "Model slug. Pass with --provider.",
            },
            OPTION,
            JSON,
        ],
    ),
];

const PROJECT_IDENTIFIER: Positional = Positional {
    name: "project",
    description: "Project id or workspace root to remove.",
};

const PROJECT_COMMANDS: &[Spec] = &[
    leaf(
        "add",
        "Add a project.",
        &[Positional {
            name: "path",
            description: "Workspace root to add as a project.",
        }],
        &[
            BASE_DIR,
            Flag {
                name: "title",
                kind: Kind::Text,
                description: "Optional project title.",
            },
            Flag {
                name: "track",
                kind: Kind::Text,
                description: "A folder outside the path that the project also works in. Repositories inside the path are found on their own. Repeat for more.",
            },
        ],
    ),
    leaf(
        "remove",
        "Remove a project.",
        &[PROJECT_IDENTIFIER],
        &[
            BASE_DIR,
            Flag {
                name: "force",
                kind: Kind::Switch,
                description: "Delete the project and all of its threads.",
            },
        ],
    ),
    leaf(
        "rename",
        "Rename a project.",
        &[
            Positional {
                name: "project",
                description: "Project id or workspace root to rename.",
            },
            Positional {
                name: "title",
                description: "New project title.",
            },
        ],
        &[BASE_DIR],
    ),
];

const RUN: Positional = Positional {
    name: "run",
    description: "Run id.",
};
const RUN_FLAG: Flag = Flag {
    name: "run",
    kind: Kind::Text,
    description: "Run id.",
};
const REASON: Flag = Flag {
    name: "reason",
    kind: Kind::Text,
    description: "Why, kept as the run's detail.",
};
const KEY: Positional = Positional {
    name: "key",
    description: "The key in the store.",
};

/// The statuses of a run (`WorkflowRunStatus`).
const RUN_STATUSES: &[&str] = &[
    "running",
    "waiting",
    "paused",
    "completed",
    "stopped",
    "skipped",
    "cancelled",
];

const STORE_COMMANDS: &[Spec] = &[
    Spec {
        optional: 1,
        ..leaf(
            "list",
            "List what workflows keep in the store.",
            &[Positional {
                name: "prefix",
                description: "Only keys that start with this.",
            }],
            &[BASE_DIR, JSON],
        )
    },
    leaf(
        "set",
        "Set a key of the store, as a person flipping a switch does.",
        &[
            KEY,
            Positional {
                name: "value",
                description: "The value, as JSON.",
            },
        ],
        &[BASE_DIR],
    ),
    leaf("delete", "Delete a key of the store.", &[KEY], &[BASE_DIR]),
];

const WORKFLOW_COMMANDS: &[Spec] = &[
    Spec {
        required: &["key"],
        ..leaf(
            "start",
            "Start a workflow run and print it.",
            &[Positional {
                name: "workflow",
                description: "Workflow name.",
            }],
            &[
                BASE_DIR,
                Flag {
                    name: "input",
                    kind: Kind::Text,
                    description: "The run's payload, as JSON. Defaults to {}.",
                },
                Flag {
                    name: "key",
                    kind: Kind::Text,
                    description: "Required. Names this run: starting again with the same key is the same run, not a second one.",
                },
                JSON,
            ],
        )
    },
    leaf(
        "list",
        "List workflow runs, newest first.",
        &[],
        &[
            BASE_DIR,
            Flag {
                name: "status",
                kind: Kind::Choice(RUN_STATUSES),
                description: "Only runs in this state. A skipped run is listed only with `skipped`, unless another run invoked it.",
            },
            Flag {
                name: "tag",
                kind: Kind::Text,
                description: "Only runs their workflow tagged with this.",
            },
            Flag {
                name: "subject",
                kind: Kind::Text,
                description: "Only runs about this: the web address of their subject, or a thread id.",
            },
            Flag {
                name: "limit",
                kind: Kind::Page,
                description: "List at most this many runs, 1 to 500. Says on stderr when more follow.",
            },
            Flag {
                name: "before",
                kind: Kind::Text,
                description: "Only runs listed after this run id: pass the last run of a page.",
            },
            JSON,
        ],
    ),
    leaf(
        "show",
        "Show a run and its steps.",
        &[RUN],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "resume",
        "Run a paused run's failed step again.",
        &[RUN],
        &[BASE_DIR, JSON],
    ),
    leaf("cancel", "Cancel a run.", &[RUN], &[BASE_DIR, REASON, JSON]),
    leaf(
        "signal",
        "Wake a waiting run, or answer its question.",
        &[Positional {
            name: "value",
            description: "What the wait receives, as JSON. A question takes {\"choice\": ...}.",
        }],
        &[
            BASE_DIR,
            Flag {
                name: "run",
                kind: Kind::Text,
                description: "Run id. Pass with --wait, not with --workflow and --channel.",
            },
            Flag {
                name: "wait",
                kind: Kind::Text,
                description: "The wait's or question's name in that run.",
            },
            Flag {
                name: "workflow",
                kind: Kind::Text,
                description: "Workflow name. Pass with --channel when the run is not known.",
            },
            Flag {
                name: "channel",
                kind: Kind::Text,
                description: "The channel the wait opened with.",
            },
            Flag {
                name: "id",
                kind: Kind::Text,
                description: "Names this signal: sending it again with the same id is the same signal.",
            },
        ],
    ),
    Spec {
        required: &["run", "wait"],
        ..leaf(
            "withdraw",
            "End a run's open question unanswered. The run goes on as if the question timed out.",
            &[],
            &[
                BASE_DIR,
                RUN_FLAG,
                Flag {
                    name: "wait",
                    kind: Kind::Text,
                    description: "The question's name in that run.",
                },
                Flag {
                    name: "reason",
                    kind: Kind::Text,
                    description: "Why, kept on the question's step.",
                },
                JSON,
            ],
        )
    },
    leaf(
        "questions",
        "List the questions runs are waiting on a person to answer.",
        &[],
        &[
            BASE_DIR,
            Flag {
                name: "kind",
                kind: Kind::Text,
                description: "Only questions of this kind, as their workflow's `asks` names it.",
            },
            JSON,
        ],
    ),
    leaf(
        "hooks",
        "List the URL paths that start runs. Each holds its hook's secret; add the server's origin.",
        &[],
        &[BASE_DIR, JSON],
    ),
    group(
        "store",
        "See and change what workflows keep between runs.",
        STORE_COMMANDS,
    ),
];

const BROWSER_COMMANDS: &[Spec] = &[leaf(
    "open",
    "Open a URL in the browser of the thread whose terminal runs this, or else in this host's browser.",
    &[Positional {
        name: "url",
        description: "The page to open.",
    }],
    &[BASE_DIR],
)];

const TRACE_COMMANDS: &[Spec] = &[leaf(
    "summary",
    "Summarize the local server trace file: counts, rates, and latency.",
    &[],
    &[
        BASE_DIR,
        Flag {
            name: "since",
            kind: Kind::Duration,
            description: "Only count spans that ended in this window, for example 30m or 2h.",
        },
        Flag {
            name: "limit",
            kind: Kind::Positive,
            description: "Number of span names to show, busiest first.",
        },
    ],
)];

pub(crate) static ROOT: Spec = group(
    "talia",
    "Work with talia from a terminal or a script.",
    &[
        group("project", "Manage projects.", PROJECT_COMMANDS),
        group(
            "thread",
            "Start, message, and read threads on the running server.",
            THREAD_COMMANDS,
        ),
        group(
            "workflow",
            "Start, inspect and steer durable workflow runs on the running server.",
            WORKFLOW_COMMANDS,
        ),
        group(
            "browser",
            "Open pages in talia's browser.",
            BROWSER_COMMANDS,
        ),
        group(
            "trace",
            "Inspect the local server trace file.",
            TRACE_COMMANDS,
        ),
    ],
);
