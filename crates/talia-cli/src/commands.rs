//! Every command, with upstream's names and texts.

mod setup;

use crate::completions;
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
    }
}

const THREAD: Positional = Positional {
    name: "thread",
    description: "Thread id.",
    optional: false,
};
const MESSAGE: Positional = Positional {
    name: "message",
    description: "Message for the agent, or - to read it from stdin.",
    optional: false,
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
                optional: false,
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
    optional: false,
};

const PROJECT_COMMANDS: &[Spec] = &[
    leaf(
        "add",
        "Add a project.",
        &[Positional {
            name: "path",
            description: "Workspace root to add as a project.",
            optional: false,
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
                optional: false,
            },
            Positional {
                name: "title",
                description: "New project title.",
                optional: false,
            },
        ],
        &[BASE_DIR],
    ),
];

const RUN: Positional = Positional {
    name: "run",
    description: "Run id.",
    optional: false,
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
    optional: false,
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
    leaf(
        "list",
        "List what workflows keep in the store.",
        &[Positional {
            name: "prefix",
            description: "Only keys that start with this.",
            optional: true,
        }],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "set",
        "Set a key of the store, as a person flipping a switch does.",
        &[
            KEY,
            Positional {
                name: "value",
                description: "The value, as JSON.",
                optional: false,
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
                optional: false,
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
            optional: false,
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

const BROWSER_COMMANDS: &[Spec] = &[
    leaf(
        "open",
        "Open a URL in the browser of the thread whose terminal runs this, or else in this host's browser.",
        &[Positional {
            name: "url",
            description: "The page to open.",
            optional: false,
        }],
        &[BASE_DIR],
    ),
    leaf(
        "setup",
        "Set up this Linux host for talia's browser: allow Chrome's sandbox and install its libraries and fonts.",
        &[],
        &[BASE_DIR],
    ),
];

const FEEDBACK_KINDS: &[&str] = &[
    "bug",
    "confusing",
    "missing_capability",
    "wrong_docs",
    "other",
];

/// Runs without a subcommand too, as its required flags tell the parser.
const FEEDBACK: Spec = Spec {
    name: "feedback",
    description: "Keep a feedback report about talia on this machine. Nothing is sent to anybody; `talia feedback list` shows what was kept.",
    arguments: &[],
    flags: &[
        BASE_DIR,
        Flag {
            name: "kind",
            kind: Kind::Choice(FEEDBACK_KINDS),
            description: "What went wrong.",
        },
        Flag {
            name: "subject",
            kind: Kind::Text,
            description: "The tool's name, a command written as `t3 thread send`, or `general`.",
        },
        Flag {
            name: "expected",
            kind: Kind::Text,
            description: "What you expected.",
        },
        Flag {
            name: "actual",
            kind: Kind::Text,
            description: "What happened instead.",
        },
        Flag {
            name: "workaround",
            kind: Kind::Text,
            description: "What you did instead.",
        },
    ],
    commands: &[leaf(
        "list",
        "List the feedback reports kept on this machine, newest first; nothing was sent. --json prints them whole, to send where you like.",
        &[],
        &[BASE_DIR, JSON],
    )],
    required: &["kind", "subject", "expected", "actual"],
};

/// talia's own; upstream has no such command.
const REPORT: Spec = Spec {
    name: "report",
    description: "Report a fault in talia itself. The report is kept in a folder on this machine and nothing is sent; what looks private is taken out of it.",
    arguments: &[],
    flags: &[
        BASE_DIR,
        Flag {
            name: "kind",
            kind: Kind::Choice(talia_reports::KINDS),
            description: "What it is.",
        },
        Flag {
            name: "place",
            kind: Kind::Choice(talia_reports::PLACES),
            description: "Where in talia.",
        },
        Flag {
            name: "subject",
            kind: Kind::Text,
            description: "The tool or command it is about, as in `talia doctor`.",
        },
        Flag {
            name: "expected",
            kind: Kind::Text,
            description: "What should have happened, in at most 300 characters.",
        },
        Flag {
            name: "actual",
            kind: Kind::Text,
            description: "What happened instead, in at most 300 characters. The first sentence is the title: at most 100 characters, with its full stop.",
        },
        Flag {
            name: "steps",
            kind: Kind::Text,
            description: "How to make it happen again, in at most 600 characters.",
        },
    ],
    commands: &[
        leaf(
            "list",
            "List the reports kept on this machine, newest first. --json prints them whole.",
            &[],
            &[BASE_DIR, JSON],
        ),
        leaf(
            "agents",
            "Say whether agents have a tool to file reports with, or switch it. It is on until you switch it off.",
            &[],
            &[
                BASE_DIR,
                Flag {
                    name: "set",
                    kind: Kind::Choice(&["on", "off"]),
                    description: "Give agents the tool, or take it away.",
                },
            ],
        ),
    ],
    required: &["kind", "place", "expected", "actual"],
};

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

const TTL: Flag = Flag {
    name: "ttl",
    kind: Kind::Text,
    description: "TTL, for example `5m`, `1h`, `30d`, or `15 minutes`.",
};
const LABEL: Flag = Flag {
    name: "label",
    kind: Kind::Text,
    description: "Optional human-readable label.",
};

const PAIRING_COMMANDS: &[Spec] = &[
    leaf(
        "create",
        "Issue a new client pairing token.",
        &[],
        &[
            BASE_DIR,
            SCOPE,
            TTL,
            LABEL,
            Flag {
                name: "base-url",
                kind: Kind::Text,
                description: "Optional public base URL used to print a ready `/pair#token=...` link.",
            },
            JSON,
        ],
    ),
    leaf(
        "list",
        "List active client pairing tokens without revealing their secrets.",
        &[],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "revoke",
        "Revoke an active client pairing token.",
        &[Positional {
            name: "id",
            description: "Pairing credential id to revoke.",
            optional: false,
        }],
        &[BASE_DIR],
    ),
];

const SESSION_COMMANDS: &[Spec] = &[
    leaf(
        "issue",
        "Issue a scoped bearer access token for headless or remote clients.",
        &[],
        &[
            BASE_DIR,
            SCOPE,
            TTL,
            LABEL,
            Flag {
                name: "subject",
                kind: Kind::Text,
                description: "Optional session subject.",
            },
            Flag {
                name: "token-only",
                kind: Kind::Switch,
                description: "Print only the issued bearer token.",
            },
            JSON,
        ],
    ),
    leaf(
        "list",
        "List active sessions without revealing bearer tokens.",
        &[],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "revoke",
        "Revoke an active session.",
        &[Positional {
            name: "session-id",
            description: "Session id to revoke.",
            optional: false,
        }],
        &[BASE_DIR],
    ),
];

const VERIFICATION_CODE: Positional = Positional {
    name: "code",
    description: "The code the device shows, such as `K7QM-2XFD`.",
    optional: false,
};

const CONNECT_DEVICE_COMMANDS: &[Spec] = &[
    leaf(
        "list",
        "List Talia Connect devices waiting for approval and those already trusted.",
        &[],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "approve",
        "Approve the waiting Talia Connect device that shows this code.",
        &[VERIFICATION_CODE],
        &[BASE_DIR],
    ),
    leaf(
        "revoke",
        "Stop trusting a Talia Connect device and end its sessions.",
        &[VERIFICATION_CODE],
        &[BASE_DIR],
    ),
];

const AUTH_COMMANDS: &[Spec] = &[
    group(
        "pairing",
        "Manage one-time client pairing tokens.",
        PAIRING_COMMANDS,
    ),
    group("session", "Manage bearer sessions.", SESSION_COMMANDS),
    group(
        "connect-device",
        "Approve and revoke devices that reach this host through Talia Connect.",
        CONNECT_DEVICE_COMMANDS,
    ),
];

const MCP_COMMANDS: &[Spec] = &[leaf(
    "url",
    "Print the MCP URL of the running server on this machine.",
    &[],
    &[BASE_DIR, JSON],
)];

const THEME_COMMANDS: &[Spec] = &[
    leaf(
        "set",
        "Set the environment's theme. The web app this server serves and the desktop app on this machine switch to it; a desktop app connected from another machine does not.",
        &[Positional {
            name: "theme",
            description: "A theme id (a built-in, or one this machine publishes, where themes/nightfall.json is \"nightfall\"), or a path to a theme JSON file to publish and set in one step.",
            optional: false,
        }],
        &[
            BASE_DIR,
            Flag {
                name: "id",
                kind: Kind::Text,
                description: "Theme id to publish a file under, instead of its filename.",
            },
        ],
    ),
    leaf(
        "clear",
        "Remove the environment's theme; clients keep what they have.",
        &[],
        &[BASE_DIR],
    ),
    leaf(
        "show",
        "Show the environment's theme and its published themes.",
        &[],
        &[BASE_DIR],
    ),
];

const ENVIRONMENT_COMMANDS: &[Spec] = &[
    leaf(
        "name",
        "Show or change this environment's name on every device.",
        &[Positional {
            name: "name",
            description: "The new name. Leave it out to show the current one.",
            optional: true,
        }],
        &[
            BASE_DIR,
            Flag {
                name: "reset",
                kind: Kind::Switch,
                description: "Use the machine's name again.",
            },
        ],
    ),
    leaf(
        "link",
        "Link another environment (talia or T3 Code), so agents here can work there. It shows up there under Authorized clients in Settings → Sharing & access, where it can be revoked.",
        &[Positional {
            name: "url",
            description: "Where the other environment answers: its Talia Connect, Tailscale, LAN or loopback address.",
            optional: true,
        }],
        &[
            BASE_DIR,
            Flag {
                name: "url",
                kind: Kind::Text,
                description: "Another address for the same environment, tried after the first.",
            },
            Flag {
                name: "pairing-code",
                kind: Kind::Text,
                description: "A pairing code from the other environment (`talia pair` there).",
            },
            Flag {
                name: "from",
                kind: Kind::Text,
                description: "Link several environments: a file with one `<url> <pairing-code>` per line, or - for stdin. Environments already linked are left as they are.",
            },
            Flag {
                name: "access",
                kind: Kind::Access,
                description: "What this environment's agents may do there: read-only, or the broadest runtime mode. (choices: read-only, approval-required, auto-accept-edits, auto, full-access)",
            },
        ],
    ),
    leaf(
        "list",
        "List linked environments and whether each answers now.",
        &[],
        &[BASE_DIR, JSON],
    ),
    leaf(
        "unlink",
        "Forget a linked environment here, and end its session there when that environment answers.",
        &[Positional {
            name: "environment-id",
            description: "The linked environment's id, from `talia environment list`.",
            optional: false,
        }],
        &[BASE_DIR],
    ),
];

const SINCE: Flag = Flag {
    name: "since",
    kind: Kind::Day,
    description: "Inclusive first UTC day (YYYY-MM-DD). Defaults to today.",
};

const UNTIL: Flag = Flag {
    name: "until",
    kind: Kind::Day,
    description: "Inclusive last UTC day (YYYY-MM-DD). Defaults to today.",
};

const USAGE_COMMANDS: &[Spec] = &[
    leaf(
        "limits",
        "Read cached subscription limits, including their checked/reset times. Never consumes resets.",
        &[],
        &[BASE_DIR],
    ),
    leaf(
        "tokens",
        "Read token totals and per-model daily buckets.",
        &[],
        &[BASE_DIR, SINCE, UNTIL],
    ),
    leaf(
        "cost",
        "Read estimated API-equivalent cost, not subscription charges.",
        &[],
        &[BASE_DIR, SINCE, UNTIL],
    ),
];

const SCOPE: Flag = Flag {
    name: "scope",
    kind: Kind::Text,
    description: "Authorization scope to grant. Repeat for multiple scopes; replaces the default set: orchestration:read, orchestration:operate, settings:write, providers:manage, environment:maintain, preview:operate, diagnostics:read, terminal:read, terminal:operate, source-control:write, filesystem:read, filesystem:write, relay:read, access:read, access:write, relay:write.",
};

const PAIR_FLAGS: &[Flag] = &[
    BASE_DIR,
    SCOPE,
    Flag {
        name: "administrative",
        kind: Kind::Switch,
        description: "Grant every scope, also the one to set up Talia Connect, as the app on this computer has.",
    },
    Flag {
        name: "ttl",
        kind: Kind::Text,
        description: "Token TTL, for example `5m`, `1h`, or `15 minutes`. Defaults to 5 minutes.",
    },
    Flag {
        name: "label",
        kind: Kind::Text,
        description: "Optional label shown in the server's connections list.",
    },
    Flag {
        name: "tailscale",
        kind: Kind::Switch,
        description: "Publish the server over Tailscale Serve HTTPS and pair through the tailnet URL.",
    },
    Flag {
        name: "tailscale-serve-port",
        kind: Kind::Count,
        description: "HTTPS port for Tailscale Serve when --tailscale is enabled.",
    },
    Flag {
        name: "connect",
        kind: Kind::Switch,
        description: "Pair through this machine's Talia Connect address, which is reachable from anywhere.",
    },
];

const DOCTOR: Spec = leaf(
    "doctor",
    "Inspect this talia data directory and repair it. The server must be stopped for a repair.",
    &[],
    &[
        BASE_DIR,
        Flag {
            name: "fix",
            kind: Kind::Switch,
            description: "Apply the recommended repairs without prompting.",
        },
        Flag {
            name: "dry-run",
            kind: Kind::Switch,
            description: "Show the repairs without changing anything, even with --fix.",
        },
    ],
);

const APP: Spec = leaf(
    "app",
    "Open a project in the running talia desktop app.",
    &[Positional {
        name: "path",
        description: "Project directory. Default: current directory.",
        optional: true,
    }],
    &[BASE_DIR],
);

const TRIAGE: Spec = leaf(
    "triage",
    "Investigate a talia problem on this machine with Claude Code, Codex, or Antigravity, and help file a good issue.",
    &[],
    &[
        BASE_DIR,
        Flag {
            name: "agent",
            kind: Kind::Choice(crate::triage::AGENT_IDS),
            description: "Agent CLI to use. Default: ask when multiple are installed.",
        },
        Flag {
            name: "model",
            kind: Kind::Text,
            description: "Model passed through to the agent CLI. Default: the agent's default.",
        },
    ],
);

pub(crate) static ROOT: Spec = group(
    "talia",
    "Work with talia from a terminal or a script.",
    &[
        APP,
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
            "Open pages in talia's browser and set it up on this host.",
            BROWSER_COMMANDS,
        ),
        FEEDBACK,
        REPORT,
        group(
            "trace",
            "Inspect the local server trace file.",
            TRACE_COMMANDS,
        ),
        group(
            "auth",
            "Manage the local auth control plane for headless deployments.",
            AUTH_COMMANDS,
        ),
        group(
            "mcp",
            "Connect outside agents to this environment over MCP.",
            MCP_COMMANDS,
        ),
        group(
            "environment",
            "Name this environment, or link other environments so agents here can work there.",
            ENVIRONMENT_COMMANDS,
        ),
        group(
            "theme",
            "Inspect and set environment-wide theme defaults.",
            THEME_COMMANDS,
        ),
        group(
            "usage",
            "Read usage and subscription limits as JSON from the running local server.",
            USAGE_COMMANDS,
        ),
        DOCTOR,
        leaf(
            "pair",
            "Mint a pairing token for a running talia server and print it as a QR code.",
            &[],
            PAIR_FLAGS,
        ),
        TRIAGE,
    ],
);

/// The server's own options, for the completions and the wizard: the server
/// reads them itself (`talia-server/src/options.rs`).
const SERVER_FLAGS: &[Flag] = &[
    Flag {
        name: "mode",
        kind: Kind::Choice(&["web", "desktop"]),
        description: "Runtime mode. `desktop` keeps loopback defaults unless overridden.",
    },
    Flag {
        name: "port",
        kind: Kind::Count,
        description: "Port for the HTTP/WebSocket server.",
    },
    Flag {
        name: "host",
        kind: Kind::Text,
        description: "Host/interface to bind (for example 127.0.0.1, 0.0.0.0, or a Tailnet IP).",
    },
    BASE_DIR,
    Flag {
        name: "dev-url",
        kind: Kind::Text,
        description: "Dev web URL to proxy/redirect to (equivalent to VITE_DEV_SERVER_URL).",
    },
    Flag {
        name: "static-dir",
        kind: Kind::Text,
        description: "The built web app. Default: the folder web beside the program.",
    },
    Flag {
        name: "no-browser",
        kind: Kind::Switch,
        description: "Disable automatic browser opening.",
    },
    Flag {
        name: "bootstrap-fd",
        kind: Kind::Count,
        description: "Read one-time bootstrap secrets from the given file descriptor.",
    },
    Flag {
        name: "auto-bootstrap-project-from-cwd",
        kind: Kind::Switch,
        description: "Create a project for the current working directory on startup when missing.",
    },
    Flag {
        name: "log-websocket-events",
        kind: Kind::Switch,
        description: "Emit server-side logs for outbound WebSocket push traffic (equivalent to T3CODE_LOG_WS_EVENTS).",
    },
    Flag {
        name: "lan",
        kind: Kind::Switch,
        description: "Accept connections from your local network and tailnet, not only this machine (equivalent to T3CODE_LAN).",
    },
    Flag {
        name: "tailscale-serve",
        kind: Kind::Switch,
        description: "Configure Tailscale Serve to expose this backend over HTTPS on the Tailnet.",
    },
    Flag {
        name: "tailscale-serve-port",
        kind: Kind::Positive,
        description: "HTTPS port for Tailscale Serve when --tailscale-serve is enabled.",
    },
];

const CWD: &[Positional] = &[Positional {
    name: "cwd",
    description: "Working directory for provider sessions (defaults to the current directory).",
    optional: true,
}];

/// `talia` with no command.
pub(crate) static SERVER_ROOT: Spec = Spec {
    flags: SERVER_FLAGS,
    arguments: CWD,
    ..group(
        "talia",
        "Run talia in this terminal and open it in your browser.",
        &[],
    )
};

/// The commands that start and keep the server.
static SERVE: &[Spec] = &[
    leaf(
        "serve",
        "Run talia in this terminal without opening a browser, and print pairing details.",
        CWD,
        SERVER_FLAGS,
    ),
    leaf(
        "start",
        "Run talia in this terminal and open it in your browser.",
        CWD,
        SERVER_FLAGS,
    ),
];

static OTHER_SERVER_COMMANDS: &[Spec] = &[
    leaf(
        "import",
        "Copy the projects, threads and settings of an installed app.",
        &[],
        &[
            Flag {
                name: "from",
                kind: Kind::Text,
                description: "The app's data directory. Default: ~/.t3.",
            },
            Flag {
                name: "to",
                kind: Kind::Text,
                description: "The new data directory. Default: ~/.talia.",
            },
            Flag {
                name: "replace",
                kind: Kind::Switch,
                description: "Keep what is in it as a backup, and import over it.",
            },
        ],
    ),
    leaf(
        "methods",
        "List the calls of the web app and what answers them.",
        &[],
        &[
            Flag {
                name: "missing",
                kind: Kind::Switch,
                description: "Only calls nothing answers.",
            },
            Flag {
                name: "placeholder",
                kind: Kind::Switch,
                description: "Only calls with a placeholder's answer.",
            },
        ],
    ),
    group(
        "service",
        "Manage the talia background service.",
        SERVICE_COMMANDS,
    ),
];

const SERVICE_COMMANDS: &[Spec] = &[
    leaf(
        "install",
        "Install talia as a background service for this user.",
        &[],
        &[
            Flag {
                name: "port",
                kind: Kind::Positive,
                description: "Port for the HTTP/WebSocket server.",
            },
            Flag {
                name: "host",
                kind: Kind::Text,
                description: "Host/interface to bind.",
            },
            Flag {
                name: "lan",
                kind: Kind::Switch,
                description: "Accept connections from your local network and tailnet.",
            },
            Flag {
                name: "tailscale-serve",
                kind: Kind::Switch,
                description: "Publish it over HTTPS on your tailnet with Tailscale Serve.",
            },
            Flag {
                name: "tailscale-serve-port",
                kind: Kind::Positive,
                description: "HTTPS port of that address (default 443).",
            },
            Flag {
                name: "static-dir",
                kind: Kind::Text,
                description: "The built web app.",
            },
            BASE_DIR,
        ],
    ),
    leaf("status", "Show whether the service is installed.", &[], &[]),
    leaf("restart", "Restart the background service.", &[], &[]),
    leaf("stop", "Stop the background service.", &[], &[]),
    leaf(
        "uninstall",
        "Stop and remove the background service.",
        &[],
        &[],
    ),
    setup::SERVICE_UPDATE,
    setup::SERVICE_PROTECT,
];

/// Every command `talia` takes, the server's first and last.
pub(crate) fn top() -> impl Iterator<Item = &'static Spec> {
    SERVE
        .iter()
        .chain(ROOT.commands)
        .chain(setup::SETUP)
        .chain(OTHER_SERVER_COMMANDS)
}

/// Whether `talia-server` reads the line of this command: it takes a switch by its name alone.
pub(crate) fn has_bare_switches(command: &str) -> bool {
    let mut others = setup::SETUP.iter().chain(OTHER_SERVER_COMMANDS);
    others.any(|other| other.name == command)
}

/// The tree a completion script completes.
pub(crate) fn completed() -> completions::Command {
    let mut root = completions::command(&SERVER_ROOT);
    root.subcommands = top().map(completions::command).collect();
    root
}
