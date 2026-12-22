#!/usr/bin/env python3
"""Writes apps-scenarios.json: the stored events and the calls that upstream's
`McpAppRequests` (by `TaliaMcpApps.test.ts`) and talia's (`it::apps`) both run."""
import json
import os

NOW = "2026-01-02T03:04:05.000Z"
MODEL = {"instanceId": "codex", "model": "gpt-5.4"}


def thread(thread_id, parent=None, relationship=None, provider_thread=None):
    return {
        "createdBy": "user",
        "creationSource": "web",
        "id": thread_id,
        "projectId": "project-app",
        "title": thread_id,
        "providerInstanceId": "codex",
        "modelSelection": MODEL,
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "branch": None,
        "worktreePath": None,
        "activeProviderThreadId": provider_thread,
        "lineage": {
            "parentThreadId": parent,
            "relationshipToParent": relationship,
            "rootThreadId": parent or thread_id,
        },
        "forkedFrom": None,
        "createdAt": NOW,
        "updatedAt": NOW,
        "archivedAt": None,
        "settledOverride": None,
        "settledAt": None,
        "deletedAt": None,
    }


def provider_thread(provider_thread_id, session):
    return {
        "id": provider_thread_id,
        "driver": "codex",
        "providerInstanceId": "codex",
        "providerSessionId": session,
        "appThreadId": "thread-app",
        "ownerNodeId": None,
        "nativeThreadRef": {"driver": "codex", "nativeId": "native-" + provider_thread_id, "strength": "strong"},
        "nativeConversationHeadRef": None,
        "status": "idle",
        "firstRunOrdinal": 1,
        "lastRunOrdinal": 1,
        "handoffIds": [],
        "forkedFrom": None,
        "createdAt": NOW,
        "updatedAt": NOW,
    }


def run(run_id, ordinal, status="completed", started=True, **more):
    return {
        "id": run_id,
        "threadId": "thread-app",
        "ordinal": ordinal,
        "providerInstanceId": "codex",
        "modelSelection": MODEL,
        "providerThreadId": "pt-app",
        "userMessageId": "message-" + run_id,
        "rootNodeId": None,
        "activeAttemptId": None,
        "status": status,
        "requestedAt": NOW,
        "startedAt": NOW if started else None,
        "completedAt": None,
        "checkpointId": None,
        "contextHandoffId": None,
        **more,
    }


def item(item_id, ordinal, run_id=None, provider_thread_id="pt-app", thread_id="thread-app", **fields):
    return {
        "id": item_id,
        "threadId": thread_id,
        "runId": run_id,
        "nodeId": None,
        "providerThreadId": provider_thread_id,
        "providerTurnId": None,
        "nativeItemRef": None,
        "parentItemId": None,
        "ordinal": ordinal,
        "status": "completed",
        "title": None,
        "startedAt": None,
        "completedAt": None,
        "updatedAt": NOW,
        **fields,
    }


APP = {
    "attachmentId": "thread-app-00000000-0000-0000-0000-000000000000-html",
    "server": "weather",
    "tool": "get_weather",
    "resourceUri": "ui://weather/dashboard",
}


def app_item(item_id, ordinal, output=None, **where):
    return item(
        item_id,
        ordinal,
        type="dynamic_tool",
        toolName="weather.get_weather",
        input={},
        output={"t3McpApp": APP} if output is None else output,
        **where,
    )


def prompt(item_id, ordinal, run_id, **more):
    return item(
        item_id,
        ordinal,
        run_id=run_id,
        type="user_message",
        createdBy="user",
        creationSource="web",
        messageId="message-" + run_id,
        inputIntent="turn_start",
        text="go",
        attachments=[],
        **more,
    )


events = 0


def event(kind, payload, thread_id=None):
    global events
    events += 1
    return {
        "id": f"event:{events}",
        "type": kind,
        "threadId": thread_id or payload.get("threadId") or payload.get("appThreadId") or payload["id"],
        "occurredAt": NOW,
        "payload": payload,
    }


def seed(*more):
    return [
        event("thread.created", thread("thread-app", provider_thread="pt-app")),
        event("provider-thread.updated", provider_thread("pt-app", "ps-app")),
        event("provider-thread.updated", provider_thread("pt-nosession", None)),
        event("provider-thread.updated", provider_thread("pt-closed", "ps-closed")),
        event("turn-item.updated", app_item("item-app", 1)),
        *more,
    ]


def call(method, item_id="item-app", thread_id="thread-app", fail=None, **input):
    step = {"call": method, "input": {"threadId": thread_id, "itemId": item_id, **input}}
    if fail is not None:
        step["fail"] = fail
    return step


def context(item_id="item-app", conversation="thread-app", thread_id="thread-app", **input):
    return call("updateModelContext", item_id, thread_id, conversationThreadId=conversation, **input)


def text(value):
    return [{"type": "text", "text": value}]


def entries(thread_id="thread-app"):
    return {"entries": thread_id}


def requests(item_id="item-app"):
    """One call of each kind that needs a running session."""
    return [
        call("toolInfo", item_id, name="refresh"),
        call("callTool", item_id, name="refresh", arguments={"city": "Oslo"}),
        call("readResource", item_id, uri="ui://weather/data"),
    ]


TOOLS = [
    {"name": "refresh", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True, "title": "Refresh it"}},
    {"name": "model_only", "inputSchema": {"type": "object"}, "_meta": {"ui": {"visibility": ["model"]}}},
    {"name": "app_only", "inputSchema": {"type": "object"}, "_meta": {"ui": {"visibility": ["app"]}}},
    {"name": "hidden", "inputSchema": {"type": "object"}, "_meta": {"ui": {"visibility": []}}},
    {"name": "plain", "description": "Plain.", "inputSchema": {"type": "object"}},
    {"name": "odd", "inputSchema": {"type": "object"}, "_meta": {"ui": {"visibility": "model"}},
     "annotations": {"readOnlyHint": "yes", "title": 7}},
]

scenarios = []


def scenario(name, steps, events_=None, apps=True, open_=True):
    scenarios.append({"name": name, "mcpApps": apps, "open": open_, "events": events_ or seed(), "steps": steps})


scenario(
    "the tools an app may call",
    [
        *[call("toolInfo", name=name) for name in ["refresh", "model_only", "app_only", "hidden", "plain", "odd", "missing"]],
        *[
            call("callTool", name=name, arguments={})
            for name in ["refresh", "model_only", "app_only", "hidden", "plain", "odd", "missing"]
        ],
        call("readResource", uri="ui://weather/data"),
        call("readResource", uri="file:///etc/hosts"),
    ],
)
scenario(
    "items that have no app",
    [
        step
        for item_id in ["item-missing", "item-plain", "item-bad", "item-nothread", "item-said"]
        for step in [*requests(item_id), context(item_id, content=text("x"))]
    ],
    seed(
        event("turn-item.updated", app_item("item-plain", 2, output={"value": 1})),
        event("turn-item.updated", app_item("item-bad", 3, output={"t3McpApp": {**APP, "server": ""}})),
        event("turn-item.updated", app_item("item-nothread", 4, provider_thread_id=None)),
        event("turn-item.updated", prompt("item-said", 5, "run-said")),
    ),
)
scenario(
    "no session to ask",
    [step for item_id in ["item-nosession", "item-closed", "item-lost"] for step in requests(item_id)],
    seed(
        event("turn-item.updated", app_item("item-nosession", 2, provider_thread_id="pt-nosession")),
        event("turn-item.updated", app_item("item-closed", 3, provider_thread_id="pt-closed")),
        event("turn-item.updated", app_item("item-lost", 4, provider_thread_id="pt-lost")),
    ),
)
scenario("a session that was never opened", requests(), open_=False)
scenario("a provider without apps", requests(), apps=False)
scenario(
    "an agent that fails",
    [
        {**step, "fail": fail}
        for fail in ["stopped", "protocol"]
        for step in requests()
    ]
    + [
        {**call("callTool", name="refresh", arguments={}), "fail": fail}
        for fail in ["call-stopped", "call-protocol"]
    ],
)
scenario(
    "what an app tells the model",
    [
        context(content=text("  indented value  ")),
        entries(),
        context(content=text("Filtered to overdue"), structuredContent={"filter": "overdue", "n": 1.5}),
        entries(),
        context(structuredContent={}),
        entries(),
        context(content=text("a") + text("b")),
        entries(),
        context(content=[{"type": "image", "data": "x"}]),
        context(content=[{"type": "text"}]),
        context(content=[{"type": "text", "text": 1}]),
        context(content=["text"]),
        context(content=text("表" * 6000)),
        context(content=text("x" * 16385)),
        entries(),
        context(content=text("x" * 16384)),
        entries(),
        context(content=text("   \n ")),
        entries(),
        context(content=text("back")),
        context(),
        entries(),
        context(content=text("back")),
        context(content=[]),
        entries(),
        context(conversation="thread-nowhere", content=text("x")),
    ],
    open_=False,
)
scenario(
    "whose conversation an app may write to",
    [
        context(conversation=conversation, content=text("Seen from " + conversation))
        for conversation in ["thread-fork", "thread-deep", "thread-helper", "thread-other", "thread-loop-a"]
    ]
    + [entries(name) for name in ["thread-app", "thread-fork", "thread-deep", "thread-helper", "thread-other"]]
    + [context(thread_id="thread-fork", conversation="thread-app", content=text("upwards"))],
    seed(
        event("thread.created", thread("thread-fork", "thread-app", "fork")),
        event("thread.created", thread("thread-deep", "thread-fork", "fork")),
        event("thread.created", thread("thread-helper", "thread-app", "subagent")),
        event("thread.created", thread("thread-other")),
        event("thread.created", thread("thread-loop-a", "thread-loop-b", "fork")),
        event("thread.created", thread("thread-loop-b", "thread-loop-a", "fork")),
    ),
    open_=False,
)


def ran(*args, **more):
    return {"event": event("run.created", run(*args, **more))}


def updated(*args, **more):
    return {"event": event("run.updated", run(*args, **more))}


def made(item_id, ordinal, run_id):
    return {"event": event("turn-item.updated", app_item(item_id, ordinal, run_id=run_id))}


scenario(
    "what is left after a clear and a rollback",
    [
        ran("run-1", 1),
        made("item-1", 2, "run-1"),
        ran("run-2", 2),
        made("item-2", 3, "run-2"),
        context("item-app", content=text("no run")),
        context("item-1", content=text("first")),
        context("item-2", content=text("second")),
        context("item-1", conversation="thread-fork", content=text("forked first")),
        context("item-2", conversation="thread-fork", content=text("forked second")),
        entries(),
        updated("run-2", 2, status="rolled_back"),
        entries(),
        entries("thread-fork"),
        ran("run-3", 3, status="queued", started=False, freshContext=True),
        entries(),
        updated("run-3", 3, status="cancelled", started=False, freshContext=True),
        entries(),
        ran("run-4", 4, freshContext=True),
        {"event": event("turn-item.updated", prompt("prompt-4", 4, "run-4", scheduledTaskId="task-1"))},
        entries(),
        ran("run-5", 5, freshContext=False),
        entries(),
        ran("run-6", 6, status="cancelled", started=False, freshContext=True, restartContinuationOfRunId="run-5"),
        entries(),
        entries("thread-fork"),
        made("item-7", 7, "run-6"),
        context("item-7", content=text("after the clear")),
        entries(),
        updated("run-6", 6, status="rolled_back", freshContext=True),
        entries(),
        ran("run-8", 8, status="cancelled", started=True, freshContext=True),
        {"event": event("turn-item.updated", prompt("prompt-8", 8, "run-8"))},
        entries(),
    ],
    seed(event("thread.created", thread("thread-fork", "thread-app", "fork"))),
    open_=False,
)

here = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(here, "apps-scenarios.json"), "w") as out:
    json.dump({"tools": TOOLS, "scenarios": scenarios}, out, ensure_ascii=False, separators=(",", ":"))
    out.write("\n")
