#!/usr/bin/env python3
"""Run an upstream oracle script under Node, or reuse the output of the same run.

A crate's tests/upstream/run.sh calls this after it has changed to upstream's
apps/server directory:

    python3 -I scripts/oracle-cache.py <script.mjs> [<out_dir> <input>...]

It does what `node - <args>... < script.mjs` does. The oracle runs upstream's
own code at the pinned commit, so the same script over the same inputs writes
the same files every time (checked: see docs/design/speed.md).

Only one shape of call is cached: the first argument is an existing, empty
directory that the script writes its output into, and the rest are input files
or directories. The first run's output files, stdout and stderr are saved as
raw bytes under a key made of everything the run reads:

- the script and every other file in its directory (the helpers it imports),
- each input's contents and its path (relative to the repository when it is
  inside it, else absolute), recursively for a directory,
- every TALIA_* environment variable, TZ, LANG and LC_ALL,
- upstream's commit, its dependency install (node_modules/.modules.yaml and
  node_modules/.pnpm/lock.yaml), its working directory and Node's version.

A later run with the same key copies the saved files into out_dir. The key
holds no checkout path for inputs inside the repository, so one cache serves
every worktree on the machine.

Everything else goes straight to Node, with nothing saved:
- TALIA_ORACLE_CACHE=off,
- no arguments, or a first argument that is not an existing empty directory
  (scripts that print their result or write one output file),
- upstream's checkout has uncommitted changes, or its install cannot be read,
- any NODE_* environment variable is set,
- a TALIA_* variable other than TALIA_COLLATE holds an absolute path (it may
  be an output, such as TALIA_SQL_LOG, or a database, such as
  TALIA_HISTORY_DB),
- an input file has a SQLite `-wal` or `-journal` file beside it,
- Node exits non-zero,
- an output, stdout or stderr contains the repository's, out_dir's or an
  outside input's absolute path (the saved bytes would not fit another run).

TALIA_ORACLE_CACHE=<dir> moves the cache (default ~/.cache/talia-oracle).
Nothing is removed automatically; delete the directory to start over.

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

VERSION = b"talia-oracle-cache 2\n"
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
IGNORED_ENV = {"TALIA_UPSTREAM", "TALIA_NODE_DIR", "TALIA_ORACLE_CACHE", "TALIA_REQUIRE_UPSTREAM"}
PATH_ENV_READ = {"TALIA_COLLATE"}


def file_hash(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def name_of(path):
    """The path as the key sees it: repository-relative inside it, else absolute."""
    full = os.path.abspath(path)
    if full.startswith(ROOT + os.sep):
        return os.path.relpath(full, ROOT)
    return full


def describe(h, path):
    """Adds a path's name and contents to the hash."""
    if os.path.isdir(path):
        h.update(b"D " + name_of(path).encode() + b"\n")
        for base, dirs, files in os.walk(path):
            dirs.sort()
            for name in sorted(files):
                full = os.path.join(base, name)
                h.update(f"  {os.path.relpath(full, path)} {file_hash(full)}\n".encode())
    else:
        h.update(f"F {name_of(path)} {file_hash(path)}\n".encode())


def git(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True)


def cache_key(script, inputs):
    """The key of this run, or None when it must not be cached."""
    if any(name.startswith("NODE_") for name in os.environ):
        return None
    h = hashlib.sha256(VERSION)
    upstream = os.environ.get("TALIA_UPSTREAM", "")
    head = git("-C", upstream, "rev-parse", "HEAD")
    status = git("-C", upstream, "status", "--porcelain")
    if not upstream or head.returncode != 0 or status.returncode != 0 or status.stdout.strip():
        return None
    for marker in ("node_modules/.modules.yaml", "node_modules/.pnpm/lock.yaml"):
        path = os.path.join(upstream, marker)
        if not os.path.isfile(path):
            return None
        h.update(f"install {marker} {file_hash(path)}\n".encode())
    node = subprocess.run(["node", "--version"], capture_output=True, text=True)
    h.update(f"upstream {head.stdout.strip()}\ncwd {os.getcwd()}\nnode {node.stdout.strip()}\n".encode())
    h.update(f"script {os.path.basename(script)}\n".encode())
    describe(h, os.path.dirname(os.path.abspath(script)))
    for name in sorted(os.environ):
        if not (name.startswith("TALIA_") or name in ("TZ", "LANG", "LC_ALL")) or name in IGNORED_ENV:
            continue
        value = os.environ[name]
        h.update(f"env {name}\n".encode())
        if os.path.isabs(value):
            if name not in PATH_ENV_READ or not os.path.isfile(value):
                return None
            describe(h, value)
        else:
            h.update(value.encode() + b"\n")
    for arg in inputs:
        h.update(b"arg\n")
        if not os.path.exists(arg):
            h.update(arg.encode() + b"\n")
            continue
        if os.path.isfile(arg) and any(os.path.exists(arg + s) for s in ("-wal", "-journal")):
            return None
        describe(h, arg)
    return h.hexdigest()


def run_node(script, args, capture):
    with open(script, "rb") as f:
        return subprocess.run(["node", "-", *args], stdin=f, capture_output=capture)


def read_tree(path):
    files = {}
    for base, _dirs, names in os.walk(path):
        for name in names:
            full = os.path.join(base, name)
            with open(full, "rb") as f:
                files[os.path.relpath(full, path)] = f.read()
    return files


def save(entry, files, stdout, stderr):
    parent = os.path.dirname(entry)
    os.makedirs(parent, exist_ok=True)
    tmp = tempfile.mkdtemp(dir=parent, prefix=".new-")
    try:
        os.makedirs(os.path.join(tmp, "out"))
        for rel, data in files.items():
            dst = os.path.join(tmp, "out", rel)
            os.makedirs(os.path.dirname(dst), exist_ok=True)
            with open(dst, "wb") as f:
                f.write(data)
        for name, data in (("stdout", stdout), ("stderr", stderr)):
            with open(os.path.join(tmp, name), "wb") as f:
                f.write(data)
        try:
            os.rename(tmp, entry)
            tmp = None
        except OSError:
            pass  # another run saved the same key first
    finally:
        if tmp:
            shutil.rmtree(tmp, ignore_errors=True)


def emit(stdout, stderr):
    sys.stdout.buffer.write(stdout)
    sys.stdout.buffer.flush()
    sys.stderr.buffer.write(stderr)
    sys.stderr.buffer.flush()


def main():
    if len(sys.argv) < 2:
        print("usage: oracle-cache.py <script.mjs> [<out_dir> <input>...]", file=sys.stderr)
        return 2
    script, args = sys.argv[1], sys.argv[2:]
    cache = os.environ.get("TALIA_ORACLE_CACHE") or os.path.expanduser("~/.cache/talia-oracle")
    cacheable = (cache not in ("off", "0") and args and os.path.isdir(args[0])
                 and not os.listdir(args[0]))
    key = cache_key(script, args[1:]) if cacheable else None
    if key is None:
        return run_node(script, args, capture=False).returncode

    out_dir, inputs = args[0], args[1:]
    entry = os.path.join(cache, key)
    if os.path.isdir(entry):
        shutil.copytree(os.path.join(entry, "out"), out_dir, dirs_exist_ok=True)
        with open(os.path.join(entry, "stdout"), "rb") as f:
            stdout = f.read()
        with open(os.path.join(entry, "stderr"), "rb") as f:
            stderr = f.read()
        emit(stdout, stderr)
        return 0

    done = run_node(script, args, capture=True)
    emit(done.stdout, done.stderr)
    if done.returncode == 0:
        paths = [ROOT, os.path.abspath(out_dir)]
        paths += [os.path.abspath(a) for a in inputs
                  if os.path.exists(a) and not os.path.abspath(a).startswith(ROOT + os.sep)]
        files = read_tree(out_dir)
        blobs = [done.stdout, done.stderr, *files.values()]
        if not any(p.encode() in blob for p in paths for blob in blobs):
            save(entry, files, done.stdout, done.stderr)
    return done.returncode


if __name__ == "__main__":
    sys.exit(main())
