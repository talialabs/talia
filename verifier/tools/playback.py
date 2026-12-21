#!/usr/bin/env python3 -I
"""Check playback runs against the run that made the tapes.

A conversation is good in a playback run when upstream did everything the tape
shows and nothing else, and ended with the same final state and the same event
log, id for id up to renaming.

Usage: playback.py <recorded-work-dir> <playback-work-dir> [<playback-work-dir> ...]

A work directory is what upstream-tape/run.sh leaves: dump/ and report/.
"""
import json
import os
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from stability import diff, generalise, state_of  # noqa: E402


def load(path):
    try:
        with open(path) as handle:
            return json.load(handle)
    except FileNotFoundError:
        return None


def names(root):
    for folder, _, files in os.walk(root):
        for file in files:
            if file.endswith(".json"):
                yield os.path.relpath(os.path.join(folder, file), root)


def problems(recorded, played, report):
    out = []
    if report is None:
        return ["did not run"]
    if report.get("divergence"):
        out.append(f"diverged: {report['divergence'][:600]}")
    if report.get("left"):
        out.append(f"{report['left']} entries left, first {report['firstLeft'][:1]}"[:400])
    if report.get("notes"):
        out.append(f"notes: {report['notes'][:2]}"[:400])
    if played is None:
        out.append("no final state")
        return out
    found = []
    diff(state_of(recorded, True), state_of(played, True), "", found)
    if found:
        paths = sorted({generalise(path) for path in found})
        out.append(f"{len(found)} differences: {', '.join(paths[:6])}")
    return out


def main(argv):
    if len(argv) < 2:
        print(__doc__)
        return 2
    base, runs = argv[0], argv[1:]
    listed = sorted(names(os.path.join(base, "dump")))
    good = {name: 0 for name in listed}
    for run in runs:
        bad = 0
        for name in listed:
            recorded = load(os.path.join(base, "dump", name))
            played = load(os.path.join(run, "dump", name))
            report = load(os.path.join(run, "report", name))
            found = problems(recorded, played, report)
            if found:
                bad += 1
                print(f"{run}: {name}")
                for line in found:
                    print(f"    {line}")
            else:
                good[name] += 1
        print(f"{run}: {len(listed) - bad} of {len(listed)} the same")
    always = sum(1 for count in good.values() if count == len(runs))
    print(f"the same in all {len(runs)} runs: {always} of {len(listed)}")
    return 0 if always == len(listed) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
