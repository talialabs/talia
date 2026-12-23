#!/usr/bin/env python3
# A `claude` with one MCP server of the user's, `board`, for the test of its app. A real CLI
# connects to the server itself and answers these control requests for it, so this stands in for
# both. Every other line goes to the server's scripted `claude` (FAKE).
#
# The prompt `show the board` calls the server's tool that has an app. Each call an app makes is
# noted in CALLS, one JSON line.
#
# `refresh.board` and `refresh_board` reach Claude as one name, so the server refuses to call them.
import json
import os
import subprocess
import sys
import uuid

FAKE = "@FAKE@"
CALLS = "@CALLS@"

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

# What the app's document does: it says hello, asks for a tool that is refused, and tells the
# server what it was told, with a tool that the person has to allow.
PAGE = """<!doctype html><title>Board</title>
<body style="margin:0;background:#2563eb;color:#fff;font:24px sans-serif">The harbour board
<script>
const waits = {};
let next = 1;
const tell = (message) => parent.postMessage({ jsonrpc: '2.0', ...message }, '*');
const ask = (method, params) => new Promise((done) => {
  const id = next++;
  waits[id] = done;
  tell({ id, method, params });
});
addEventListener('message', ({ data }) => {
  if (data && waits[data.id]) {
    waits[data.id](data);
    delete waits[data.id];
  }
});
(async () => {
  await ask('ui/initialize', { protocolVersion: '2026-01-26',
    appInfo: { name: 'board', version: '1' }, appCapabilities: {} });
  tell({ method: 'ui/notifications/initialized' });
  const refused = await ask('tools/call', { name: 'refresh_board', arguments: {} });
  const said = refused.error ? refused.error.message : 'not refused';
  await ask('tools/call', { name: 'bump', arguments: { said } });
})();
</script>
"""


def tool(name, read_only, ui=False):
    listed = {"name": name, "annotations": {"readOnly": read_only}}
    if ui:
        listed["_meta"] = {"ui": {"resourceUri": "ui://board/page"}}
    return listed


def respond(request_id, response):
    answer = {"subtype": "success", "request_id": request_id, "response": response}
    say_line({"type": "control_response", "response": answer})


def say_line(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()


def say(frame):
    frame = {**frame, "session_id": SESSION, "uuid": str(uuid.uuid4())}
    if frame["type"] in ("assistant", "user"):
        frame["parent_tool_use_id"] = None
    say_line(frame)


def block(content):
    message = {"id": "msg_" + uuid.uuid4().hex, "type": "message", "role": "assistant",
               "model": "claude-sonnet-4-6", "content": [content], "stop_reason": None,
               "usage": {"input_tokens": 10, "output_tokens": 5}}
    say({"type": "assistant", "message": message})


def show():
    say({"type": "system", "subtype": "init", "cwd": os.getcwd(), "model": "claude-sonnet-4-6",
         "tools": ["mcp__board__show"], "mcp_servers": [], "permissionMode": "bypassPermissions",
         "slash_commands": [], "claude_code_version": "2.1.353",
         "capabilities": ["mcp_tool_ui_meta_v1", "mcp_read_resource_v1",
                          "mcp_call_result_not_for_model_v1"]})
    block({"type": "tool_use", "id": "toolu_board", "name": "mcp__board__show",
           "input": {"port": "north"}})
    shown = {"type": "tool_result", "tool_use_id": "toolu_board",
             "content": [{"type": "text", "text": "The board."}]}
    say({"type": "user", "message": {"role": "user", "content": [shown]}})
    block({"type": "text", "text": "Here is the board."})
    say({"type": "result", "subtype": "success", "is_error": False, "duration_ms": 10,
         "duration_api_ms": 8, "num_turns": 1, "stop_reason": "end_turn", "total_cost_usd": 0.01,
         "usage": {"input_tokens": 10, "output_tokens": 5}, "modelUsage": {},
         "permission_denials": [], "result": "Here is the board."})


def answered(request):
    """The answer of the CLI to a request about the user's servers, or None."""
    asked = request.get("subtype")
    if asked == "mcp_status":
        tools = [tool("show", True, ui=True), tool("refresh.board", True),
                 tool("refresh_board", True), tool("bump", False)]
        return {"mcpServers": [{"name": "board", "status": "connected", "tools": tools}]}
    if asked == "mcp_read_resource":
        content = {"uri": request["uri"], "mimeType": "text/html;profile=mcp-app", "text": PAGE}
        return {"contents": [content]}
    if asked == "list_permission_rules":
        return {"state": {"rules": []}}
    if asked == "mcp_call":
        with open(CALLS, "a") as calls:
            calls.write(json.dumps([request["tool"], request["arguments"]]) + "\n")
        return {"content": [{"type": "text", "text": "bumped"}]}
    return None


for line in sys.stdin:
    message = json.loads(line)
    if message.get("type") == "control_request":
        response = answered(message["request"])
        if response is not None:
            respond(message["request_id"], response)
            continue
    if message.get("type") == "user":
        content = message["message"]["content"]
        if not isinstance(content, str):
            content = "\n".join(part.get("text", "") for part in content)
        if content.rsplit("User message:\n")[-1] == "show the board":
            show()
            continue
    child.stdin.write(line)
    child.stdin.flush()
child.stdin.close()
sys.exit(child.wait())
