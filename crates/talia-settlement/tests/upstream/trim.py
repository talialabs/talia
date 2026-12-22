"""Keeps of each answer what tests/it reads, one file per case."""

import json
import pathlib
import sys

KEEP = ("now", "command", "before", "result", "plan", "settings")

source, target = map(pathlib.Path, sys.argv[1:])
target.mkdir(parents=True, exist_ok=True)
for old in target.glob("*.json"):
    old.unlink()
for path in sorted(source.glob("*.json")):
    answer = json.loads(path.read_text())
    kept = {key: answer[key] for key in KEEP if key in answer}
    kept["before"] = {"threads": answer["before"]["threads"]}
    # The rows, for the cases that ask the database themselves.
    if "tables" in answer["before"]:
        kept["before"]["tables"] = answer["before"]["tables"]
    # Empty lists of a thread's records say nothing.
    for records in kept["before"]["threads"].values():
        for name in [name for name, value in records.items() if value == []]:
            del records[name]
    text = json.dumps(kept, separators=(",", ":"), ensure_ascii=False, sort_keys=True)
    (target / path.name).write_text(text + "\n")
