#!/usr/bin/env python3 -I
"""Turn one recording run into the committed files.

Replaces the run's temporary workspace path with the literal `<workspace>`, so
the files carry no path of this machine and a replayer can put in its own.
Everything else is kept as upstream produced it. Records of a list are written
one per line, so that a changed recording shows what changed.

Usage: finalise.py <tape-dir> <work-dir> <verifier-dir>

Writes <verifier-dir>/tapes and <verifier-dir>/expected, and refuses a tape
whose recorder met something the format has no place for.
"""
import json
import os
import re
import shutil
import sys

LEFTOVER = re.compile(r"/tmp/t3-orchestrator-v2-[a-z0-9_]+-[A-Za-z0-9]{6}\b")


def compact(node):
    return json.dumps(node, ensure_ascii=False, separators=(",", ":"))


def spread(node, depth=0):
    """Compact JSON, with dictionaries near the top and lists spread over lines."""
    text = compact(node)
    if len(text) < 160 or depth > 4 or not isinstance(node, (dict, list)):
        return text
    if isinstance(node, list):
        return "[\n" + ",\n".join(compact(item) for item in node) + "\n]"
    items = (f"{compact(key)}:{spread(value, depth + 1)}" for key, value in node.items())
    return "{\n" + ",\n".join(items) + "\n}"


def files(root):
    for folder, _, names in os.walk(root):
        for name in names:
            if name.endswith(".json"):
                yield os.path.relpath(os.path.join(folder, name), root)


def finalise(source, target, clean, problems):
    shutil.rmtree(target, ignore_errors=True)
    listed = sorted(files(source))
    for name in listed:
        with open(os.path.join(source, name), encoding="utf-8") as handle:
            text = handle.read()
        workspace = json.loads(text)["workspace"]
        for path in sorted({workspace, os.path.realpath(workspace)}, key=len, reverse=True):
            text = text.replace(json.dumps(path)[1:-1], "<workspace>")
        document = json.loads(text)
        clean(name, document)
        out = os.path.join(target, name)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        written = spread(document) + "\n"
        with open(out, "w", encoding="utf-8") as handle:
            handle.write(written)
        if LEFTOVER.search(written):
            problems.append(f"{name}: still has a workspace path: {LEFTOVER.search(written).group(0)}")
    return listed


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    tapes, work, verifier = argv
    problems = []

    def clean_tape(name, tape):
        for check in tape["encodingChecks"].values():
            check.pop("sample", None)
        for anomaly in tape["anomalies"]:
            problems.append(f"{name}: {anomaly}")

    recorded = finalise(tapes, os.path.join(verifier, "tapes"), clean_tape, problems)
    states = finalise(
        os.path.join(work, "dump"), os.path.join(verifier, "expected"), lambda *_: None, problems
    )
    for name in sorted(set(recorded) ^ set(states)):
        problems.append(f"{name}: has only one of tape and final state")
    print(f"{len(recorded)} tapes, {len(states)} final states")
    for problem in problems:
        print("  ", problem)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
