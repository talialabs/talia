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

pub(crate) static ROOT: Spec = group(
    "talia",
    "Work with talia from a terminal or a script.",
    &[group(
        "thread",
        "Start, message, and read threads on the running server.",
        THREAD_COMMANDS,
    )],
);
