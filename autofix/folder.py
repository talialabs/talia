"""The agent's folder: the files of a commit and no git. What an agent writes there is only ever read as bytes and put into git by
its hash. Would git run in that folder, a `.git` that the agent made could name a program for it to start."""

import hashlib
import io
import os
import stat
import tarfile


class Refused(Exception):
    """The agent made something in its folder that no repair needs."""


def walk(folder):
    """Every file below: path to (mode, bytes). A link's bytes are where it leads, and it is not followed."""
    found, waiting = {}, [""]
    while waiting:
        below = waiting.pop()
        with os.scandir(os.path.join(folder, below)) as inside:
            here = list(inside)
        for one in here:
            path = os.path.join(below, one.name)
            if one.name.lower() == ".git":
                raise Refused(f"{path}: a repository in the folder")
            about = one.stat(follow_symlinks=False)
            if stat.S_ISLNK(about.st_mode):
                found[path] = ("120000", os.fsencode(os.readlink(one.path)))
            elif stat.S_ISDIR(about.st_mode):
                waiting.append(path)
            elif stat.S_ISREG(about.st_mode):
                with open(one.path, "rb") as file:
                    found[path] = ("100755" if about.st_mode & 0o100 else "100644", file.read())
            else:
                raise Refused(f"{path}: no file")
    return found


def marks(files):
    return {path: (mode, hashlib.sha256(content).hexdigest()) for path, (mode, content) in files.items()}


def fill(folder, archive):
    """Unpacks `git archive` and returns what is there, to compare with later."""
    os.makedirs(folder)
    with tarfile.open(fileobj=io.BytesIO(archive)) as packed:
        packed.extractall(folder, filter="tar")
    return marks(walk(folder))


def changed(folder, before):
    """What is not as it was: path to (mode, bytes), or to None when it is gone."""
    now = walk(folder)
    found = {path: now[path] for path, mark in marks(now).items() if before.get(path) != mark}
    return found | {path: None for path in before if path not in now}
