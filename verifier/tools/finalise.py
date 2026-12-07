#!/usr/bin/env python3 -I
"""Turn one raw dump run into the committed answer key.

Replaces the run's temporary workspace path with the literal `<workspace>`, so
the files carry no machine-specific paths and a replayer can substitute its own
workspace. Everything else is kept as upstream produced it.

Usage: finalise.py <raw-dump-run-dir> <expected-dir>
"""
import glob
import json
import os
import re
import sys

LEFTOVER_TMP = re.compile(r"/var/folders/|/private/tmp/|/tmp/t3-")


def main(argv):
    if len(argv) != 2:
        print(__doc__)
        return 2
    source, target = argv
    leftovers = []
    count = 0
    for path in sorted(glob.glob(os.path.join(source, "**", "*.json"), recursive=True)):
        name = os.path.relpath(path, source)
        with open(path) as handle:
            text = handle.read()
        workspace = json.loads(text)["workspace"]
        # Longest first: the real path is the temp path with a /private prefix.
        for candidate in sorted({workspace, os.path.realpath(workspace), "/private" + workspace}, key=len, reverse=True):
            text = text.replace(json.dumps(candidate)[1:-1], "<workspace>")
        document = json.loads(text)
        if LEFTOVER_TMP.search(text):
            leftovers.append(name)
        out = os.path.join(target, name)
        os.makedirs(os.path.dirname(out), exist_ok=True)
        with open(out, "w") as handle:
            json.dump(document, handle, indent=1, ensure_ascii=False)
            handle.write("\n")
        count += 1
    print(f"wrote {count} files to {target}")
    if leftovers:
        print(f"{len(leftovers)} files still contain a temp path:")
        for name in leftovers:
            print("  ", name)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
