#!/usr/bin/env python3
"""Run an upstream oracle script under Node, or reuse the output of the same run.

A crate's tests/upstream/run.sh calls this after it has changed to upstream's
apps/server directory:

    python3 -I scripts/oracle-cache.py <script.mjs> <out_dir> <input>...

It does what `node - <out_dir> <input>... < script.mjs` does. The oracle runs
upstream's own code at the pinned commit, so the same script over the same
inputs writes the same files every time (checked: see docs/design/speed.md).
The first run's out_dir, stdout and stderr are saved under a key made of
everything the run reads:

- the script and every other file in its directory (the helpers it imports),
- each input's contents and its name (relative to the repository, or its
  file name when it is outside), recursively for a directory,
- every TALIA_* environment variable (a path is read for its contents),
  TZ, LANG and LC_ALL,
- upstream's commit, its working directory and Node's version.

Later runs with the same key copy the saved files into out_dir. The cache is
shared by every worktree on the machine, because the answer key and the
scripts are the same in all of them. Absolute paths of the repository, of
out_dir and of inputs outside the repository are written as placeholders in
the saved text and put back on the way out.

The run goes straight to Node, with nothing saved, when:
- TALIA_ORACLE_CACHE=off,
- upstream's checkout has uncommitted changes,
- a TALIA_* variable names a path that does not exist (it may be an output),
- Node exits non-zero (failures are never saved),
- a binary output file contains one of the absolute paths.

TALIA_ORACLE_CACHE=<dir> moves the cache (default ~/.cache/talia-oracle).
Entries not used for seven days are removed.

What a hit cannot catch is something the run reads that is not in the key.
The coordinator's batch check therefore runs with TALIA_ORACLE_CACHE=off
from time to time (scripts/merge-branches.sh --check --fresh-oracles).
"""

import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
import time

VERSION = b"talia-oracle-cache 1\n"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
IGNORED_ENV = {"TALIA_UPSTREAM", "TALIA_NODE_DIR", "TALIA_ORACLE_CACHE", "TALIA_REQUIRE_UPSTREAM"}
KEEP_DAYS = 7


def file_hash(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def name_of(path):
    real = os.path.realpath(path)
    if real.startswith(ROOT + os.sep):
        return os.path.relpath(real, ROOT)
    return os.path.basename(real.rstrip(os.sep))


def describe(h, path):
    """Adds a path's name and contents to the hash."""
    if os.path.isdir(path):
        h.update(b"D " + name_of(path).encode() + b"\n")
        for base, dirs, files in os.walk(path):
            dirs.sort()
            for name in sorted(files):
                full = os.path.join(base, name)
                rel = os.path.relpath(full, path)
                h.update(f"  {rel} {file_hash(full)}\n".encode())
    else:
        h.update(f"F {name_of(path)} {file_hash(path)}\n".encode())


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True)


def cache_key(script, inputs):
    h = hashlib.sha256(VERSION)
    upstream = os.environ.get("TALIA_UPSTREAM", "")
    head = git("-C", upstream, "rev-parse", "HEAD")
    status = git("-C", upstream, "status", "--porcelain")
    if head.returncode != 0 or status.returncode != 0 or status.stdout.strip():
        return None
    node = subprocess.run(["node", "--version"], capture_output=True, text=True)
    h.update(f"upstream {head.stdout.strip()}\ncwd {os.getcwd()}\nnode {node.stdout.strip()}\n".encode())
    folder = os.path.dirname(os.path.abspath(script))
    h.update(f"script {os.path.basename(script)}\n".encode())
    describe(h, folder)
    for name in sorted(os.environ):
        if not (name.startswith("TALIA_") or name in ("TZ", "LANG", "LC_ALL")) or name in IGNORED_ENV:
            continue
        value = os.environ[name]
        h.update(f"env {name}\n".encode())
        if os.path.isabs(value):
            if not os.path.exists(value):
                return None
            describe(h, value)
        else:
            h.update(value.encode() + b"\n")
    for arg in inputs:
        h.update(b"arg\n")
        if os.path.exists(arg):
            describe(h, arg)
        else:
            h.update(arg.encode() + b"\n")
    return h.hexdigest()


def substitutions(out_dir, inputs):
    """(absolute path, placeholder) pairs, longest path first."""
    pairs = [(os.path.abspath(out_dir), "@@OUT@@"), (ROOT, "@@ROOT@@")]
    for i, arg in enumerate(inputs):
        if os.path.isabs(arg) and os.path.exists(arg):
            real = os.path.abspath(arg)
            if not real.startswith(ROOT + os.sep):
                where = real if os.path.isdir(real) else os.path.dirname(real)
                pairs.append((where, f"@@IN{i}@@"))
    pairs.sort(key=lambda p: -len(p[0]))
    return [(a.encode(), b.encode()) for a, b in pairs]


def swap(data, pairs, forward):
    for path, mark in pairs:
        data = data.replace(path, mark) if forward else data.replace(mark, path)
    return data


def is_text(data):
    try:
        data.decode("utf-8")
        return True
    except UnicodeDecodeError:
        return False


def run_node(script, out_dir, inputs):
    with open(script, "rb") as f:
        return subprocess.run(["node", "-", out_dir, *inputs], stdin=f, capture_output=True)


def save(entry, out_dir, done, pairs):
    """Writes a finished run to the cache. False when it cannot be saved."""
    parent = os.path.dirname(entry)
    os.makedirs(parent, exist_ok=True)
    tmp = tempfile.mkdtemp(dir=parent, prefix=".new-")
    try:
        files = os.path.join(tmp, "out")
        for base, _dirs, names in os.walk(out_dir):
            for name in names:
                src = os.path.join(base, name)
                dst = os.path.join(files, os.path.relpath(src, out_dir))
                os.makedirs(os.path.dirname(dst), exist_ok=True)
                with open(src, "rb") as f:
                    data = f.read()
                if is_text(data):
                    data = swap(data, pairs, True)
                elif any(path in data for path, _ in pairs):
                    return False
                with open(dst, "wb") as f:
                    f.write(data)
        os.makedirs(files, exist_ok=True)
        for stream, data in (("stdout", done.stdout), ("stderr", done.stderr)):
            with open(os.path.join(tmp, stream), "wb") as f:
                f.write(swap(data, pairs, True))
        try:
            os.rename(tmp, entry)
            tmp = None
        except OSError:
            pass  # another run saved the same key first
        return True
    finally:
        if tmp:
            shutil.rmtree(tmp, ignore_errors=True)


def restore(entry, out_dir, pairs):
    files = os.path.join(entry, "out")
    for base, _dirs, names in os.walk(files):
        for name in names:
            src = os.path.join(base, name)
            dst = os.path.join(out_dir, os.path.relpath(src, files))
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            with open(src, "rb") as f:
                data = f.read()
            if is_text(data):
                data = swap(data, pairs, False)
            with open(dst, "wb") as f:
                f.write(data)
    out = {}
    for stream in ("stdout", "stderr"):
        with open(os.path.join(entry, stream), "rb") as f:
            out[stream] = swap(f.read(), pairs, False)
    os.utime(entry)
    return out


def prune(cache):
    cutoff = time.time() - KEEP_DAYS * 86400
    for name in os.listdir(cache):
        path = os.path.join(cache, name)
        try:
            if os.path.getmtime(path) < cutoff:
                shutil.rmtree(path, ignore_errors=True)
        except OSError:
            pass


def emit(stdout, stderr):
    sys.stdout.buffer.write(stdout)
    sys.stdout.buffer.flush()
    sys.stderr.buffer.write(stderr)
    sys.stderr.buffer.flush()


def main():
    if len(sys.argv) < 3:
        print("usage: oracle-cache.py <script.mjs> <out_dir> <input>...", file=sys.stderr)
        return 2
    script, out_dir, inputs = sys.argv[1], sys.argv[2], sys.argv[3:]
    cache = os.environ.get("TALIA_ORACLE_CACHE") or os.path.expanduser("~/.cache/talia-oracle")
    key = None if cache in ("off", "0") else cache_key(script, inputs)
    if key is None:
        done = run_node(script, out_dir, inputs)
        emit(done.stdout, done.stderr)
        return done.returncode

    pairs = substitutions(out_dir, inputs)
    entry = os.path.join(cache, key)
    if os.path.isdir(entry):
        saved = restore(entry, out_dir, pairs)
        emit(saved["stdout"], saved["stderr"])
        return 0

    done = run_node(script, out_dir, inputs)
    emit(done.stdout, done.stderr)
    if done.returncode == 0:
        if save(entry, out_dir, done, pairs):
            prune(cache)
    return done.returncode


if __name__ == "__main__":
    sys.exit(main())
