#!/usr/bin/env python3
# A `claude` whose answers arrive in pieces, for tests that watch one being written. The server's
# scripted `claude` (FAKE) answers everything else and gets every other line as it comes.
#
# The prompt `stream A | B | C` says A at once, B when there is a file `1` in GATE, C when there is
# `2`, and ends the turn when there is `3`. So a test says how fast it goes, without a clock. A file
# is taken away when it is seen, so that the next such prompt waits again.
#
# The prompt `fail once X` fails the first time it is heard, and is answered the second time.
#
# The prompt `workflow of your own` runs a workflow in the background with two agents, one at work
# and one waiting, until the server stops it. The frames are those of `parity/fake-claude`.
import json
import os
import subprocess
import sys
import threading
import time
import uuid

FAKE = "@FAKE@"
GATE = "@GATE@"

args = sys.argv[1:]
if "--version" in args or "-v" in args or ("-p" in args and "--json-schema" in args):
    os.execv(FAKE, [FAKE, *args])


def given(name):
    for at, arg in enumerate(args):
        if arg.startswith(name + "="):
            return arg[len(name) + 1 :]
        if arg == name and at + 1 < len(args):
            return args[at + 1]
    return None


SESSION = given("--session-id") or given("--resume") or str(uuid.uuid4())
child = subprocess.Popen([FAKE, *args], stdin=subprocess.PIPE, text=True)
lock = threading.Lock()
stop = threading.Event()
writing = None
USAGE = {"input_tokens": 10, "output_tokens": 5}


def say(frame):
    frame = {**frame, "session_id": SESSION, "uuid": str(uuid.uuid4())}
    if frame["type"] in ("assistant", "user", "stream_event"):
        frame["parent_tool_use_id"] = None
    with lock:
        sys.stdout.write(json.dumps(frame) + "\n")
        sys.stdout.flush()


def event(body):
    say({"type": "stream_event", "event": body})


def result(text, error):
    say(
        {
            "type": "result",
            "subtype": "error_during_execution" if error else "success",
            "is_error": bool(error),
            "duration_ms": 10,
            "duration_api_ms": 8,
            "num_turns": 1,
            "stop_reason": None if error else "end_turn",
            "total_cost_usd": 0.01,
            "usage": USAGE,
            "modelUsage": {},
            "permission_denials": [],
            **({"errors": [], "terminal_reason": "aborted_streaming"} if error else {"result": text}),
        }
    )


def opened(number):
    gate = os.path.join(GATE, str(number))
    while not os.path.exists(gate):
        if stop.wait(0.01):
            return False
    os.remove(gate)
    return True


def fails_now(prompt):
    """Whether this is the first time that a `fail once` prompt is heard."""
    mark = os.path.join(GATE, "failed-" + uuid.uuid5(uuid.NAMESPACE_OID, prompt).hex)
    if os.path.exists(mark):
        return False
    open(mark, "w").close()
    return True


def stream(pieces):
    model = "claude-sonnet-4-6"
    say(
        {
            "type": "system",
            "subtype": "init",
            "cwd": os.getcwd(),
            "model": model,
            "tools": ["Bash"],
            "mcp_servers": [],
            "permissionMode": "bypassPermissions",
            "slash_commands": [],
            "claude_code_version": "2.1.353",
        }
    )
    message = {"id": "msg_" + uuid.uuid4().hex, "type": "message", "role": "assistant", "model": model}
    event({"type": "message_start", "message": {**message, "content": [], "stop_reason": None, "usage": USAGE}})
    event({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}})
    said = ""
    for number, piece in enumerate(pieces):
        if number and not opened(number):
            return
        said += piece
        event({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": piece}})
    if not opened(len(pieces)):
        return
    content = [{"type": "text", "text": said}]
    say({"type": "assistant", "message": {**message, "content": content, "stop_reason": None, "usage": USAGE}})
    event({"type": "content_block_stop", "index": 0})
    event({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": None}, "usage": USAGE})
    event({"type": "message_stop"})
    result(said, False)


TASK = "task-workflow"
CALL = "toolu_workflow"
workflow = False


def system(subtype, **fields):
    say({"type": "system", "subtype": subtype, **fields})


def answer(block, delta):
    """One message of the answer, a text or a call of a tool."""
    message = {"id": "msg_" + uuid.uuid4().hex, "type": "message", "role": "assistant", "model": "claude-sonnet-4-6"}
    empty = {**block, "input": {}} if block["type"] == "tool_use" else {**block, "text": ""}
    reason = "tool_use" if block["type"] == "tool_use" else "end_turn"
    event({"type": "message_start", "message": {**message, "content": [], "stop_reason": None, "usage": USAGE}})
    event({"type": "content_block_start", "index": 0, "content_block": empty})
    event({"type": "content_block_delta", "index": 0, "delta": delta})
    say({"type": "assistant", "message": {**message, "content": [block], "stop_reason": None, "usage": USAGE}})
    event({"type": "content_block_stop", "index": 0})
    event({"type": "message_delta", "delta": {"stop_reason": reason, "stop_sequence": None}, "usage": USAGE})
    event({"type": "message_stop"})


def progress(states):
    now = int(time.time() * 1000)
    agents = [
        {"type": "workflow_agent", "index": index, "label": label, "state": state,
         "phaseIndex": 0, "phaseTitle": "Read", "queuedAt": now, **({} if state == "queued" else {"startedAt": now})}
        for index, (label, state) in enumerate(zip(["read the sources", "read the tests"], states))
    ]
    phases = [{"type": "workflow_phase", "index": 0, "title": "Read"}]
    system("task_progress", task_id=TASK, tool_use_id=CALL, description="Read",
           usage={"total_tokens": 500, "tool_uses": 1, "duration_ms": 20}, workflow_progress=phases + agents)


def run_workflow():
    global workflow
    workflow = True
    system("init", cwd=os.getcwd(), model="claude-sonnet-4-6", tools=["Workflow"], mcp_servers=[],
           permissionMode="bypassPermissions", slash_commands=[], claude_code_version="2.1.353")
    script = "export const meta = { name: 'own-review' };\n"
    given_input = {"script": script}
    answer({"type": "tool_use", "id": CALL, "name": "Workflow", "input": given_input},
           {"type": "input_json_delta", "partial_json": json.dumps(given_input)})
    system("task_started", task_id=TASK, tool_use_id=CALL, description="Review the project",
           task_type="local_workflow", workflow_name="own-review", prompt=script)
    launched = {"type": "tool_result", "tool_use_id": CALL, "content": "Workflow launched in background."}
    say({"type": "user", "message": {"role": "user", "content": [launched]},
         "tool_use_result": {"status": "async_launched", "taskType": "local_workflow", "taskId": TASK,
                             "workflowName": "own-review"}})
    tasks = [{"task_id": TASK, "task_type": "local_workflow", "description": "Review the project"}]
    system("background_tasks_changed", tasks=tasks)
    progress(["start", "queued"])
    reply = "The review runs in the background."
    answer({"type": "text", "text": reply}, {"type": "text_delta", "text": reply})
    result(reply, False)


def stop_workflow(request):
    global workflow
    workflow = False
    response = {"subtype": "success", "request_id": request, "response": {}}
    with lock:
        sys.stdout.write(json.dumps({"type": "control_response", "response": response}) + "\n")
        sys.stdout.flush()
    progress(["error", "error"])
    system("background_tasks_changed", tasks=[])
    system("task_notification", task_id=TASK, tool_use_id=CALL, status="stopped", output_file="",
           summary="Review the project", usage={"total_tokens": 500, "tool_uses": 1, "duration_ms": 20})


def prompt_of(frame):
    content = frame.get("message", {}).get("content")
    if isinstance(content, list):
        content = "\n".join(part.get("text", "") for part in content if part.get("type") == "text")
    return (content or "").rsplit("User message:\n", 1)[-1]


for line in sys.stdin:
    try:
        frame = json.loads(line)
    except ValueError:
        continue
    kind = frame.get("type")
    if kind == "user" and prompt_of(frame).startswith("stream "):
        pieces = prompt_of(frame)[len("stream ") :].split("|")
        stop.clear()
        writing = threading.Thread(target=stream, args=(pieces,), daemon=True)
        writing.start()
        continue
    if kind == "user" and prompt_of(frame) == "workflow of your own":
        run_workflow()
        continue
    request = frame.get("request", {}) if kind == "control_request" else {}
    if workflow and request.get("subtype") == "stop_task" and request.get("task_id") == TASK:
        stop_workflow(frame["request_id"])
        continue
    if kind == "user" and prompt_of(frame).startswith("fail once ") and fails_now(prompt_of(frame)):
        frame["message"]["content"] = "break down"
        line = json.dumps(frame) + "\n"
    interrupted = kind == "control_request" and frame.get("request", {}).get("subtype") == "interrupt"
    if interrupted and writing is not None and writing.is_alive():
        stop.set()
        writing.join()
        answer = {"subtype": "success", "request_id": frame["request_id"], "response": {"still_queued": []}}
        with lock:
            sys.stdout.write(json.dumps({"type": "control_response", "response": answer}) + "\n")
            sys.stdout.flush()
        result("", True)
        # As the real one does after an interrupt.
        child.kill()
        os._exit(1)
    try:
        child.stdin.write(line)
        child.stdin.flush()
    except BrokenPipeError:
        break

stop.set()
try:
    child.stdin.close()
except BrokenPipeError:
    pass
sys.exit(child.wait())
