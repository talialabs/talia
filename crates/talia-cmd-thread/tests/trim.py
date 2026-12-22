"""Keeps of each answer what tests/it reads, one file per case."""

import json
import pathlib
import sys

KEEP = ("now", "providers", "settings", "command", "before", "result", "plan")

source, target = map(pathlib.Path, sys.argv[1:])
target.mkdir(exist_ok=True)
for old in target.glob("*.json"):
    old.unlink()
for path in sorted(source.glob("*.json")):
    answer = json.loads(path.read_text())
    kept = {key: answer[key] for key in KEEP if key in answer}
    kept["before"] = {"threads": answer["before"]["threads"]}
    # What the orchestrator read of other threads: a group's members and their rows.
    if answer["command"]["type"] == "thread.group.set":
        shells = ("getShellSnapshot", "getThreadShell")
        kept["reads"] = [read for read in answer.get("reads", []) if read["method"] in shells]
    # Empty lists of a thread's records say nothing.
    for records in kept["before"]["threads"].values():
        for name in [name for name, value in records.items() if value == []]:
            del records[name]
    text = json.dumps(kept, separators=(",", ":"), ensure_ascii=False, sort_keys=True)
    (target / path.name).write_text(text + "\n")
