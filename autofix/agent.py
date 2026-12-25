"""Asks Claude once, with files at most: no shell, no web, no MCP server, nothing outside its folder, and nothing of whoever calls this."""

import getpass
import json
import os
import re
import signal
import subprocess
from pathlib import Path

LIMIT = 25 * 60
NO_ROOM = re.compile(r"(usage|session|weekly|rate|hit your|opus|5-hour)[ _-]*limit|overloaded|spend limit|out of (extra )?usage|organization has been disabled|request timed out|credit balance|not logged in|"
                     r"please run /login|authenticat|connection error|unable to connect|API Error: (401|403|429|5\d\d)", re.I)


class Failed(Exception):
    """No answer that can be used."""


class NoRoom(Failed):
    """This account or Claude itself is not there just now. It says nothing about the question."""


def surroundings(account):
    """All that Claude's process is told. Its keys are in the account's folder, which its file tools cannot reach."""
    # Without USER a Mac does not find the account's sign-in.
    return {"HOME": str(Path.home()), "USER": getpass.getuser(), "PATH": os.environ["PATH"], "LANG": "C.UTF-8",
            "CLAUDE_CONFIG_DIR": str(Path(account).expanduser())}


def ask(prompt, tools, schema, folder, model, account, limit=LIMIT):
    command = ["claude", "-p", "--restricted", "--safe-mode", "--strict-mcp-config", "--no-session-persistence",
               "--setting-sources", "", "--model", model, "--permission-mode", "acceptEdits", "--permission-prompts", "none",
               "--tools", tools, "--json-schema", json.dumps(schema), "--output-format", "json"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, cwd=folder,
                          start_new_session=True, env=surroundings(account)) as running:
        try:
            said, wrong = running.communicate(prompt, timeout=limit)
        except BaseException as why:
            # Also when this program is told to stop: no agent goes on alone.
            os.killpg(running.pid, signal.SIGKILL)
            if isinstance(why, subprocess.TimeoutExpired):
                raise Failed(f"no answer in {limit} s") from None
            raise
    try:
        answer = json.loads(said)
        if running.returncode or answer.get("is_error"):
            raise ValueError
        return answer["structured_output"]
    except (ValueError, KeyError, TypeError):
        pass
    try:
        answer = json.loads(said)
        # Only an error's words are Claude Code's own; others are an agent's.
        why, broke = str(answer.get("result") or ""), running.returncode or answer.get("is_error")
    except (ValueError, AttributeError):
        why, broke = said[-300:], True
    why = f"{why} {wrong[-300:]}".strip()
    kind = NoRoom if broke and NO_ROOM.search(why) else Failed
    raise kind(f"ended with {running.returncode}: {why[-300:]}")
