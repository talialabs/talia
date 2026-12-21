#!/usr/bin/env python3 -I
"""Compare several raw dump runs of the same upstream commit.

Reports, per driver, which parts of the final state are identical across runs
once run-specific values are canonicalised, and which JSON paths still vary.
Paths that vary between two upstream runs cannot be compared against the Rust
server either, so they form the "volatile" list.

Usage: stability.py <dump-run-dir> <dump-run-dir> [<dump-run-dir> ...]
       [--events] [--write-volatile <file.json>]

--events compares the event logs too. Runs that follow the same tape have the
same event log; runs that schedule themselves do not.
"""
import collections
import glob
import json
import os
import re
import sys

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
SHA = re.compile(r"\b[0-9a-f]{40}\b")
TMP = re.compile(r"(?:/private)?/var/folders/[^\s\"']*?/T/[A-Za-z0-9._-]+")
INDEX = re.compile(r"/\[\d+\]")

# The parts of a dump that describe final state. Event logs are left out on
# purpose: their order and batching depend on scheduling.
STATE_KEYS = ("projections", "shellSnapshot", "capturedShellSnapshots", "commandOutput")


class Canon:
    """Renames run-specific values by order of first appearance."""

    def __init__(self, workspace):
        self.workspaces = sorted({workspace, os.path.realpath(workspace)}, key=len, reverse=True)
        self.seen = {}

    def _name(self, kind, value):
        key = (kind, value)
        if key not in self.seen:
            count = sum(1 for k in self.seen if k[0] == kind)
            self.seen[key] = f"<{kind}:{count}>"
        return self.seen[key]

    def text(self, value):
        for workspace in self.workspaces:
            value = value.replace(workspace, "<workspace>")
        value = TMP.sub(lambda m: self._name("tmp", m.group(0)), value)
        value = SHA.sub(lambda m: self._name("sha", m.group(0)), value)
        value = UUID.sub(lambda m: self._name("uuid", m.group(0)), value)
        return value

    def walk(self, node):
        if isinstance(node, str):
            return self.text(node)
        if isinstance(node, list):
            return [self.walk(item) for item in node]
        if isinstance(node, dict):
            return {self.text(key): self.walk(value) for key, value in node.items()}
        return node


def state_of(document, events=False):
    canon = Canon(document["workspace"])
    keys = STATE_KEYS + (("storedEvents",) if events else ())
    state = {key: document["result"].get(key) for key in keys}
    state["workspaceFilesAfter"] = document.get("workspaceFilesAfter")
    return canon.walk(state)


def diff(a, b, path, out):
    if type(a) is not type(b):
        out.append(path)
    elif isinstance(a, dict):
        for key in sorted(set(a) | set(b)):
            if key not in a or key not in b:
                out.append(f"{path}/{key}")
            else:
                diff(a[key], b[key], f"{path}/{key}", out)
    elif isinstance(a, list):
        if len(a) != len(b):
            out.append(f"{path}/#len")
        else:
            for index, (x, y) in enumerate(zip(a, b)):
                diff(x, y, f"{path}/[{index}]", out)
    elif a != b:
        out.append(path)


def generalise(path):
    """Drops array indexes and the thread id so paths group across fixtures."""
    path = INDEX.sub("/[]", path)
    return re.sub(r"^/projections/[^/]+", "/projections/*", path)


def main(argv):
    volatile_out = None
    events = "--events" in argv
    argv = [arg for arg in argv if arg != "--events"]
    if "--write-volatile" in argv:
        at = argv.index("--write-volatile")
        volatile_out = argv[at + 1]
        argv = argv[:at] + argv[at + 2 :]
    runs = argv
    if len(runs) < 2:
        print(__doc__)
        return 2

    names = sorted(
        os.path.relpath(path, runs[0])
        for path in glob.glob(os.path.join(runs[0], "**", "*.json"), recursive=True)
    )
    per_driver = collections.defaultdict(lambda: [0, 0])
    volatile = collections.Counter()
    volatile_by_file = {}
    missing = []
    for name in names:
        paths = [os.path.join(run, name) for run in runs]
        if not all(os.path.exists(path) for path in paths):
            missing.append(name)
            continue
        states = []
        for path in paths:
            with open(path) as handle:
                states.append(state_of(json.load(handle), events))
        found = set()
        for other in states[1:]:
            out = []
            diff(states[0], other, "", out)
            found.update(out)
        driver = name.split(os.sep)[0]
        per_driver[driver][1] += 1
        if not found:
            per_driver[driver][0] += 1
        else:
            volatile_by_file[name] = sorted(found)
            for path in {generalise(path) for path in found}:
                volatile[f"{driver} {path}"] += 1

    print(f"runs compared: {len(runs)}; recordings: {len(names)}; missing in some run: {len(missing)}")
    for name in missing:
        print("  missing:", name)
    print("\nfinal state identical across runs, after canonicalising ids, paths and commit hashes:")
    for driver in sorted(per_driver):
        same, total = per_driver[driver]
        print(f"  {driver:12} {same:3} of {total}")
    print("\npaths that vary (recordings affected):")
    for key, count in sorted(volatile.items(), key=lambda item: (-item[1], item[0])):
        print(f"  {count:3}  {key}")
    print("\nrecordings that vary:")
    for name, paths in volatile_by_file.items():
        print(f"  {name}: {len(paths)} paths")
    if volatile_out is not None:
        with open(volatile_out, "w") as handle:
            json.dump(volatile_by_file, handle, indent=1, sort_keys=True)
            handle.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
