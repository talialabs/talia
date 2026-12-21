#!/usr/bin/env python3
"""Turns raw captures into the files committed under ../captures.

    python3 -I verifier/claude-cli/tools/scrub.py <raw-dir> <work-dir> [scenario ...]

<raw-dir> and <work-dir> are the directories run.sh wrote to and ran the agent
in. Raw captures hold the account's email and organisation, its usage figures,
the names of its own skills, plugins and MCP servers, session and request ids,
and paths under the home directory. None of that may reach the repository, so
this script rewrites every file and then checks its own output for leftovers.

What is replaced (the structure and the field names stay as they were):

  paths            the agent's working directory becomes /work/<scenario>, the
                   Claude config directory /home/user/.claude, this repository
                   /talia, the upstream checkout /upstream, the home directory
                   /home/user; the user name and host name become user and host
  UUIDs            numbered in order of first appearance within one scenario
                   (00000000-0000-4000-8000-000000000001, ...), so that the same
                   id is still the same id everywhere in that scenario
  API ids          msg_..., req_... and toolu_... ids, numbered the same way
  thinking         the `signature` of a thinking block becomes "<signature>"
  account          every value under `account`, and the organisation uuid
  usage            usage and rate-limit figures become 0; the whole get_usage
                   response is blanked
  own names        lists of the account's commands, skills, agents and plugins
                   shrink to one placeholder element; MCP servers other than the
                   capture's own are renamed user-server-<n> and lose their
                   configuration and error text
  settings         the values in a get_settings response
  reminders        the text inside <system-reminder> blocks
  summaries        the body of a compaction summary, which the model writes
                   from everything in its context, the user's own instruction
                   files included
  streamed text    a path or id can be split across the deltas of one content
                   block, so each block's deltas are joined, rewritten as one
                   string and cut again into the same number of pieces
  process details  pids, the messaging socket path, the credential expiry time
  time             `t` becomes milliseconds since the scenario's first record

In a launch file the list of all environment variable names is dropped.
"""

import getpass
import json
import os
import re
import shutil
import socket
import sys

OWN_MCP_SERVERS = {"capture", "t3-code"}
REMOVED = "<removed>"

# Lists that name things the account owns. One placeholder element is kept.
NAME_LISTS = {
    "commands",
    "slash_commands",
    "terminal_slash_commands",
    "skills",
    "agents",
    "plugins",
    "skillFrontmatter",
    "attachmentsByType",
    "available_output_styles",
}
# Values blanked wholesale: strings become "<removed>", numbers 0.
BLANKED = {"account", "effective", "sources", "rate_limits", "limits", "spend", "extra_usage"}
# Usage figures.
ZEROED = {
    "utilization",
    "utilization_precise",
    "used_dollars",
    "limit_dollars",
    "remaining_dollars",
    "used_credits",
    "monthly_limit",
    "pid",
}
FIXED = {
    "signature": "<signature>",
    "stored_login_organization_uuid": "<organization uuid>",
    "credential_expires_at": "2027-01-01T00:00:00.000Z",
    "messaging_socket_path": "/run/user/1000/cc-socks/0.sock",
    "remote_control_policy_lock_reason": REMOVED,
    "subscription_type": REMOVED,
    "subscriptionType": REMOVED,
}

UUID = re.compile(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
API_ID = re.compile(r"\b(msg|req|toolu|srvtoolu)_[A-Za-z0-9]{6,}\b")
EMAIL = re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
REMINDER = re.compile(r"<system-reminder>.*?</system-reminder>", re.S)
SUMMARY_PREFIX = "This session is being continued from a previous conversation"
PLACEHOLDER_UUID = re.compile(r"^00000000-0000-4000-8000-[0-9a-f]{12}$")


def slug(path: str) -> str:
    """How the CLI turns a path into a directory name."""
    return re.sub(r"[^A-Za-z0-9]", "-", path)


class Scrubber:
    def __init__(self, work_root: str) -> None:
        home = os.path.expanduser("~")
        user = getpass.getuser()
        host = socket.gethostname()
        here = os.path.dirname(os.path.abspath(__file__))
        repo = os.path.abspath(os.path.join(here, "..", "..", ".."))
        config = os.environ.get("CLAUDE_CONFIG_DIR") or os.path.join(home, ".claude")
        upstream = os.environ.get("TALIA_UPSTREAM")
        work_real = os.path.realpath(work_root)
        pairs = [
            (work_real, "/work"),
            (work_root, "/work"),
            (slug(work_real), "-work"),
            (slug(work_root), "-work"),
            (repo, "/talia"),
            (os.path.realpath(repo), "/talia"),
            (config, "/home/user/.claude"),
            (slug(config), "-home-user--claude"),
            (home, "/home/user"),
            (slug(home), "-home-user"),
        ]
        if upstream:
            pairs.append((upstream, "/upstream"))
        # Longest first, so that a path is replaced before its prefix.
        self.literals = sorted({p for p in pairs if p[0]}, key=lambda p: -len(p[0]))
        self.words = [(user, "user"), (host, "host")]
        self.forbidden = {home, user, host, slug(home)}
        self.ids: dict[str, str] = {}
        self.servers: dict[str, str] = {}

    # -- strings -----------------------------------------------------------

    def _uuid(self, match: re.Match) -> str:
        raw = match.group(0)
        if PLACEHOLDER_UUID.match(raw):
            return raw
        self.forbidden.add(raw)
        if raw not in self.ids:
            self.ids[raw] = f"00000000-0000-4000-8000-{len(self.ids) + 1:012x}"
        return self.ids[raw]

    def _api_id(self, match: re.Match) -> str:
        raw = match.group(0)
        if re.fullmatch(r"[a-z]+_\d{4}", raw):
            return raw
        self.forbidden.add(raw)
        if raw not in self.ids:
            self.ids[raw] = f"{match.group(1)}_{len(self.ids) + 1:04d}"
        return self.ids[raw]

    def text(self, value: str) -> str:
        for old, new in self.literals:
            value = value.replace(old, new)
        for old, new in self.words:
            value = re.sub(rf"(?<![A-Za-z0-9]){re.escape(old)}(?![A-Za-z0-9])", new, value)
        for old, new in self.servers.items():
            value = value.replace(old, new)
        value = EMAIL.sub(self._email, value)
        value = REMINDER.sub(f"<system-reminder>{REMOVED}</system-reminder>", value)
        value = UUID.sub(self._uuid, value)
        value = API_ID.sub(self._api_id, value)
        return value

    def _email(self, match: re.Match) -> str:
        raw = match.group(0)
        if raw.endswith("@example.com"):
            return raw
        self.forbidden.add(raw)
        return "user@example.com"

    # -- structures --------------------------------------------------------

    def blank(self, value):
        if isinstance(value, dict):
            return {key: self.blank(item) for key, item in value.items()}
        if isinstance(value, list):
            return [self.blank(value[0])] if value else []
        if isinstance(value, bool) or value is None:
            return value
        if isinstance(value, (int, float)):
            return 0
        return REMOVED

    def server(self, entry):
        """One element of `mcp_servers` (init) or `mcpServers` (mcp_status)."""
        if not isinstance(entry, dict) or entry.get("name") in OWN_MCP_SERVERS:
            return self.walk(entry)
        name = entry.get("name")
        if isinstance(name, str):
            if name not in self.servers:
                self.servers[name] = f"user-server-{len(self.servers) + 1}"
                self.forbidden.add(name)
            entry = {**entry, "name": self.servers[name]}
        cleaned = {}
        for key, item in entry.items():
            if key in ("name", "status", "scope", "source", "transport"):
                cleaned[key] = item
            elif key == "config" and isinstance(item, dict):
                cleaned[key] = {"type": item.get("type")}
            else:
                cleaned[key] = self.blank(item)
        return cleaned

    def walk(self, value, key=None):
        if key in FIXED and (isinstance(value, str) or key == "signature"):
            return FIXED[key]
        if key in ZEROED and isinstance(value, (int, float)) and not isinstance(value, bool):
            return 0
        if key in BLANKED and isinstance(value, (dict, list)):
            return self.blank(value)
        if key in NAME_LISTS and isinstance(value, list):
            return [self.blank(value[0])] if value else []
        if key in ("mcp_servers", "mcpServers") and isinstance(value, list):
            return [self.server(entry) for entry in value]
        if isinstance(value, dict):
            return {self.text(k): self.walk(item, k) for k, item in value.items()}
        if isinstance(value, list):
            return [self.walk(item, key) for item in value]
        if isinstance(value, str):
            return self.text(value)
        return value

    def record(self, record: dict, t0: int) -> dict:
        """One line of a wire or driver file."""
        message = record.get("msg")
        # get_usage: the whole response is account data.
        if (
            isinstance(message, dict)
            and message.get("type") == "control_response"
            and isinstance(message.get("response"), dict)
            and isinstance(message["response"].get("response"), dict)
            and "rate_limits_available" in message["response"]["response"]
        ):
            message["response"]["response"] = self.blank(message["response"]["response"])
        if isinstance(message, dict) and message.get("type") == "user":
            inner = message.get("message")
            if isinstance(inner, dict) and isinstance(inner.get("content"), str):
                if inner["content"].startswith(SUMMARY_PREFIX):
                    inner["content"] = SUMMARY_PREFIX + "\n\n<summary removed>"
        if record.get("name") == "query.usage" and "value" in record:
            record["value"] = self.blank(record["value"])
        if record.get("name") == "query.mcpServerStatus" and isinstance(record.get("value"), list):
            record["value"] = [self.server(entry) for entry in record["value"]]
        cleaned = self.walk(record)
        if "t" in cleaned:
            cleaned["t"] = record["t"] - t0
        return cleaned


DELTA_FIELDS = {"text_delta": "text", "thinking_delta": "thinking", "input_json_delta": "partial_json"}


def rejoin_stream_deltas(scrubber: Scrubber, records: list[dict]) -> None:
    """Rewrites the deltas of each streamed content block as one string."""
    open_blocks: dict[tuple, list[tuple[dict, str]]] = {}

    def flush(parts: list[tuple[dict, str]]) -> None:
        full = "".join(delta[field] for delta, field in parts)
        cleaned = scrubber.text(full)
        if cleaned == full or not full:
            return
        position = 0
        consumed = 0
        for number, (delta, field) in enumerate(parts):
            consumed += len(delta[field])
            end = len(cleaned) if number == len(parts) - 1 else round(len(cleaned) * consumed / len(full))
            delta[field] = cleaned[position:end]
            position = end

    for record in records:
        message = record.get("msg")
        if not isinstance(message, dict) or message.get("type") != "stream_event":
            continue
        event = message.get("event") or {}
        key = (message.get("parent_tool_use_id"), event.get("index"))
        if event.get("type") == "content_block_start":
            open_blocks[key] = []
        elif event.get("type") == "content_block_delta":
            delta = event.get("delta") or {}
            field = DELTA_FIELDS.get(delta.get("type"))
            if field is not None and isinstance(delta.get(field), str):
                open_blocks.setdefault(key, []).append((delta, field))
        elif event.get("type") == "content_block_stop":
            flush(open_blocks.pop(key, []))
    for parts in open_blocks.values():
        flush(parts)


def first_pass_servers(scrubber: Scrubber, paths: list[str]) -> None:
    """Learns the account's MCP server names before any text is rewritten."""
    for path in paths:
        if not path.endswith(".ndjson"):
            continue
        with open(path) as f:
            for line in f:
                def visit(value, key=None):
                    if key in ("mcp_servers", "mcpServers") and isinstance(value, list):
                        for entry in value:
                            name = entry.get("name") if isinstance(entry, dict) else None
                            if isinstance(name, str) and name not in OWN_MCP_SERVERS:
                                if name not in scrubber.servers:
                                    scrubber.servers[name] = f"user-server-{len(scrubber.servers) + 1}"
                                    scrubber.forbidden.add(name)
                    if isinstance(value, dict):
                        for k, item in value.items():
                            visit(item, k)
                    elif isinstance(value, list):
                        for item in value:
                            visit(item, key)
                visit(json.loads(line))


def scrub_scenario(raw: str, out: str, work_root: str) -> list[str]:
    scrubber = Scrubber(work_root)
    names = sorted(os.listdir(raw), key=lambda n: (n == "driver.ndjson", n))
    paths = [os.path.join(raw, n) for n in names]
    first_pass_servers(scrubber, paths)

    t0 = None
    for path in paths:
        if path.endswith(".ndjson"):
            with open(path) as f:
                for line in f:
                    t = json.loads(line).get("t")
                    if isinstance(t, (int, float)):
                        t0 = t if t0 is None else min(t0, t)
    t0 = t0 or 0

    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    written = []
    for name, path in zip(names, paths):
        target = os.path.join(out, name)
        if name.endswith(".ndjson"):
            with open(path) as f:
                records = [json.loads(line) for line in f]
            rejoin_stream_deltas(scrubber, records)
            with open(target, "w") as g:
                for record in records:
                    cleaned = scrubber.record(record, t0)
                    g.write(json.dumps(cleaned, ensure_ascii=False) + "\n")
        elif name.endswith(".json"):
            with open(path) as f:
                launch = json.load(f)
            launch.pop("envNames", None)
            with open(target, "w") as g:
                json.dump(scrubber.walk(launch), g, indent=2, ensure_ascii=False)
                g.write("\n")
        else:
            with open(path, errors="replace") as f:
                text = f.read()
            if not text.strip():
                continue
            with open(target, "w") as g:
                g.write(scrubber.text(text))
        written.append(target)

    # Check the output for anything that should have been replaced.
    problems = []
    forbidden = sorted((s for s in scrubber.forbidden if len(s) >= 4), key=len, reverse=True)
    for target in written:
        with open(target) as f:
            text = f.read()
        for needle in forbidden:
            if needle in text:
                problems.append(f"{target}: still contains {needle!r}")
                break
        for match in EMAIL.finditer(text):
            if not match.group(0).endswith("@example.com"):
                problems.append(f"{target}: still contains an email address")
                break
    return problems


def main() -> int:
    if len(sys.argv) < 3:
        sys.stderr.write(__doc__)
        return 2
    raw_root, work_root = sys.argv[1], sys.argv[2]
    scenarios = sys.argv[3:] or sorted(os.listdir(raw_root))
    here = os.path.dirname(os.path.abspath(__file__))
    out_root = os.path.join(here, "..", "captures")
    problems = []
    for scenario in scenarios:
        raw = os.path.join(raw_root, scenario)
        if not os.path.isdir(raw):
            continue
        problems += scrub_scenario(raw, os.path.join(out_root, scenario), work_root)
        print(f"scrubbed {scenario}")
    for problem in problems:
        sys.stderr.write(problem + "\n")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
