"""Asks Claude once, with files at most: no shell, no web, no MCP server, nothing outside its folder, and nothing of whoever calls this."""

import getpass
import json
import os
import signal
import subprocess
from pathlib import Path

LIMIT = 25 * 60


class Failed(Exception):
    """No answer that can be used."""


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
        raise Failed(f"ended with {running.returncode}: {(said + wrong)[-300:]}") from None
