#!/usr/bin/env python3
"""How far has upstream moved under each study note?

Reads the notes as they were written (at OLD), finds the upstream files and line
numbers each cites, and compares them with the current pin. Writes a Markdown
table, or moves one note's line numbers to the pin (--remap). Python 3 standard
library and git only; the upstream checkout is read, never written.
"""

import argparse
import collections
import functools
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OLD = "5c94125ba96bf33835f8d2eddedd13bef4dee550"

ORCH = "apps/server/src/orchestration-v2/"
CLAUDE = ORCH + "Adapters/ClaudeAdapterV2.ts"
# Notes that say what a bare line number means, by note number.
DEFAULT_FILE = {
    "02": ORCH + "Orchestrator.ts",
    "03": ORCH + "Orchestrator.ts",
    "04": ORCH + "Orchestrator.ts",
    "05": ORCH + "ProviderSessionManager.ts",
    "07": CLAUDE,
    "08": CLAUDE,
    "16": ORCH + "ProjectionStore.ts",
    "17": ORCH + "ProjectionStore.ts",
    "18": ORCH + "Adapters/CodexAdapterV2.ts",
    "21": "packages/provider-acp/src/server/adapter.ts",
}
ALIASES = {
    "PSM": ORCH + "ProviderSessionManager.ts",
    "RES": ORCH + "RunExecutionService.ts",
    "CAV2": CLAUDE,
}

EXT = r"(?:ts|tsx|mts|mjs|cjs|js|json|sql|yaml|yml|toml|md)"
PATH_RE = re.compile(
    r"(?<![A-Za-z0-9_/.\-])"
    r"((?:\.repos/|\.github/)?(?:[A-Za-z0-9_@\-]|\{[A-Za-z0-9_,\-]+\}|\*)+"
    r"(?:[./](?:[A-Za-z0-9_@\-]|\{[A-Za-z0-9_,\-]+\}|\*)+)*"
    r"\." + EXT + r")(?![A-Za-z0-9_])"
)
GLOB_DIR_RE = re.compile(r"`([A-Za-z0-9_./\-]+/)\*`")
NUM = r"\d{1,5}(?:\s?[–-]\s?\d{1,5})?"
NUMS = r"(" + NUM + r"(?:(?:,| and|;)\s?" + NUM + r"(?![\d.]))*)"
AFTER_PATH_RE = re.compile(
    r"^`?(?::\s?|[ ,]\s?(?:lines?\s+)?(?=\d{2}))" + NUMS + r"(?![\w%]|\s?(?:KiB|MiB|ms\b|lines|bytes))"
)
ALIAS_RE = re.compile(r"\b(PSM|RES|CAV2)[`]?(?::| )" + NUMS + r"(?![\w%])")
CELL_RE = re.compile(r"^\|\s*(\d{2,5}(?:\s?[–-]\s?\d{1,5})?(?:,\s?" + NUM + r")*)\s*\|")
PAREN_RE = re.compile(r"\((\d{2,5}(?:\s?[–-]\s?\d{2,5})?(?:,\s?" + NUM + r")*)\)")
LINES_RE = re.compile(r"\blines?\s+(\d{2,5}(?:\s?[–-]\s?\d{2,5})?)(?![\w%])")
TALIA_PREFIXES = ("crates/", "verifier/", "../", "node_modules/", "talia")
# Basenames that say nothing by themselves.
SKIP_BARE = {"README.md", "AGENTS.md", "CLAUDE.md"}


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", repo, *args], check=True, capture_output=True, text=True, errors="replace"
    ).stdout


class Upstream:
    def __init__(self, repo, old, new):
        self.repo, self.old, self.new = repo, old, new
        self.old_blobs = self.tree(old)
        self.new_blobs = self.tree(new)
        self.by_name = collections.defaultdict(list)
        for path in self.old_blobs:
            self.by_name[path.rsplit("/", 1)[-1]].append(path)
        self.renames = {}
        for scope in (["--", ".", ":!.repos"], ["--", ".repos/effect"]):
            out = git(repo, "-c", "diff.renameLimit=40000", "diff", "--name-status", "-M", old, new, *scope)
            for line in out.splitlines():
                parts = line.split("\t")
                if parts[0].startswith("R"):
                    self.renames[parts[1]] = parts[2]

    def tree(self, rev):
        blobs = {}
        for line in git(self.repo, "ls-tree", "-r", rev).splitlines():
            meta, path = line.split("\t", 1)
            blobs[path] = meta.split()[2]
        return blobs

    def new_path(self, path):
        if path in self.new_blobs:
            return path
        return self.renames.get(path)

    @functools.cache
    def old_lines(self, path):
        return git(self.repo, "cat-file", "blob", self.old_blobs[path]).count("\n")

    @functools.cache
    def hunks(self, path):
        """(old_start, old_len, new_start, new_len) for each change to `path`."""
        new = self.new_path(path)
        if new is None or self.new_blobs[new] == self.old_blobs[path]:
            return ()
        out = git(
            self.repo, "diff", "--no-color", "-U0", "--diff-algorithm=histogram",
            self.old_blobs[path], self.new_blobs[new],
        )
        hunks = []
        for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", out, re.M):
            a, b, c, d = m.groups()
            hunks.append((int(a), 1 if b is None else int(b), int(c), 1 if d is None else int(d)))
        return tuple(hunks)

    def status(self, path):
        """(kind, added, removed, new_path)"""
        new = self.new_path(path)
        if new is None:
            return ("gone", 0, self.old_lines(path), None)
        added = sum(h[3] for h in self.hunks(path))
        removed = sum(h[1] for h in self.hunks(path))
        if new != path:
            return ("moved", added, removed, new)
        if self.new_blobs[new] == self.old_blobs[path]:
            return ("unchanged", 0, 0, new)
        return ("changed", added, removed, new)

    def move_range(self, path, start, end):
        """(intact, new_start, new_end) of old lines start..end."""
        intact, lo, hi = True, start, end
        for old_start, old_len, new_start, new_len in self.hunks(path):
            # With no old lines, the insertion sits after line old_start.
            last = old_start + old_len - 1
            delta = new_len - old_len
            if old_len == 0:
                if old_start < start:
                    lo += delta
                    hi += delta
                elif old_start < end:
                    intact = False
                    hi += delta
                continue
            if last < start:
                lo += delta
                hi += delta
            elif old_start <= end:
                intact = False
                # A range end inside a rewritten block goes to the matching end of the new text.
                if old_start <= start:
                    lo = new_start + min(start - old_start, new_len - 1) if new_len else new_start + 1
                if last >= end:
                    hi = new_start + max(new_len, 1) - 1
                else:
                    hi += delta
        return intact, max(lo, 1), max(hi, lo, 1)


def expand_braces(token):
    m = re.search(r"\{([^{}]*)\}", token)
    if not m:
        return [token]
    return [
        e
        for part in m.group(1).split(",")
        for e in expand_braces(token[: m.start()] + part + token[m.end() :])
    ]


def candidates(up, token):
    if token in up.old_blobs:
        return [token]
    if "*" in token:
        rx = re.compile(r"(^|/)" + re.escape(token).replace(r"\*", r"[^/]*") + r"$")
        return sorted(p for p in up.old_blobs if rx.search(p) and ".test." not in p)
    name = token.rsplit("/", 1)[-1]
    found = [p for p in up.by_name.get(name, []) if p == token or p.endswith("/" + token)]
    ours = [p for p in found if not p.startswith(".repos/")]
    return sorted(ours or found)


def narrow(paths, context_dirs):
    """Pick one of several same-named files from what else the note cites."""
    server = [p for p in paths if p.startswith(("apps/server/", "packages/"))]
    paths = server or paths
    if len(paths) == 1:
        return paths[0]
    scored = sorted(((context_dirs[os.path.dirname(p)], p) for p in paths), reverse=True)
    if scored[0][0] > scored[1][0]:
        return scored[0][1]
    return None


class Note:
    def __init__(self, up, path):
        self.up = up
        self.name = os.path.basename(path)
        self.number = self.name.split("-")[0]
        with open(path, encoding="utf-8") as f:
            self.text = f.read()
        self.lines = self.text.split("\n")
        self.cites = collections.Counter()  # upstream path -> mentions
        self.ambiguous = collections.Counter()
        self.refs = []  # (line index, column, end column, path, start, end)
        self.resolve()
        self.collect()

    def tokens(self, line):
        for m in PATH_RE.finditer(line):
            token = m.group(1)
            if line[: m.start()].endswith("://") or token.startswith(TALIA_PREFIXES):
                continue
            if token in SKIP_BARE:
                continue
            yield m, token

    def resolve(self):
        self.resolved = {}
        pending = set()
        dirs = collections.Counter()
        for line in self.lines:
            for _, token in self.tokens(line):
                for one in expand_braces(token):
                    found = candidates(self.up, one)
                    if len(found) == 1:
                        self.resolved[one] = found[0]
                        dirs[os.path.dirname(found[0])] += 1
                    elif found and "*" in one:
                        pass
                    elif found:
                        pending.add((one, tuple(found)))
        default = DEFAULT_FILE.get(self.number)
        if default:
            dirs[os.path.dirname(default)] += 100
        for token, found in sorted(pending):
            # A full path in the same note settles its bare name.
            same = {p for t, p in self.resolved.items() if t.endswith("/" + token)}
            pick = same.pop() if len(same) == 1 else narrow(list(found), dirs)
            if pick:
                self.resolved[token] = pick

    def add_ref(self, index, span, path, nums):
        limit = self.up.old_lines(path)
        for part in re.split(r",| and|;", nums):
            ends = [int(n) for n in re.findall(r"\d+", part)]
            if not ends:
                continue
            start, end = ends[0], ends[-1]
            if end < start:  # "1234–56" shorthand
                end = start - start % 10 ** len(str(end)) + end
            if 0 < start <= end <= limit:
                self.refs.append((index, span[0], span[1], path, start, end))

    def collect(self):
        default = DEFAULT_FILE.get(self.number)
        section_default = default
        for index, line in enumerate(self.lines):
            if default and self.number == "05" and line.startswith("#"):
                if re.search(r"\bRES\b|RunExecution", line):
                    section_default = ALIASES["RES"]
                elif re.search(r"\bPSM\b|SessionManager|^## ", line):
                    section_default = ALIASES["PSM"]
            taken = []
            for m, token in self.tokens(line):
                paths = []
                for one in expand_braces(token):
                    if one in self.resolved:
                        paths.append(self.resolved[one])
                    else:
                        found = candidates(self.up, one)
                        if "*" in one:
                            paths.extend(found)
                        elif found:
                            self.ambiguous[one] += 1
                for p in paths:
                    self.cites[p] += 1
                taken.append((m.start(), m.end()))
                after = AFTER_PATH_RE.match(line[m.end() :])
                if after and len(paths) == 1:
                    span = (m.end() + after.start(1), m.end() + after.end(1))
                    self.add_ref(index, span, paths[0], after.group(1))
                    taken.append(span)
            for m in GLOB_DIR_RE.finditer(line):
                prefix = m.group(1)
                for p in self.up.old_blobs:
                    d = os.path.dirname(p) + "/"
                    if (d == prefix or d.endswith("/" + prefix)) and not p.startswith(".repos/"):
                        if ".test." not in p:
                            self.cites[p] += 1
            for m in ALIAS_RE.finditer(line):
                path = ALIASES[m.group(1)]
                self.cites[path] += 1
                self.add_ref(index, m.span(2), path, m.group(2))
                taken.append(m.span(2))
            if not section_default:
                continue
            for rx in (CELL_RE, PAREN_RE, LINES_RE):
                for m in rx.finditer(line):
                    if any(m.start(1) < e and s < m.end(1) for s, e in taken):
                        continue
                    self.cites[section_default] += 1
                    self.add_ref(index, m.span(1), section_default, m.group(1))
                    taken.append(m.span(1))


def is_source(path):
    return (
        re.search(r"\.(ts|tsx|mjs|js|sql)$", path)
        and not re.search(r"\.test\.|\.testkit\.|\.spec\.|/testkit/|/fixtures/|/testing/|\.gen\.", path)
    )


class Report:
    def __init__(self, up, note):
        self.note = note
        self.rows = {}
        for path, mentions in note.cites.items():
            self.rows[path] = (mentions, *up.status(path))
        self.vendored = {p for p in self.rows if p.startswith(".repos/")}
        refs = [r for r in note.refs if r[3] not in self.vendored]
        self.refs = len(refs)
        self.intact = sum(up.move_range(r[3], r[4], r[5])[0] for r in refs)
        weight = churn = 0.0
        for path, (mentions, kind, added, removed, _) in self.rows.items():
            if path in self.vendored:
                continue
            old = max(up.old_lines(path), 1)
            weight += mentions
            churn += mentions * (1.0 if kind == "gone" else min(1.0, (added + removed) / old))
        self.churn = churn / weight if weight else None
        dirs = {os.path.dirname(p) for p in self.rows if p not in self.vendored}
        moved_to = set(up.renames.values())
        self.added = sorted(
            p
            for p in up.new_blobs
            if p not in up.old_blobs and p not in moved_to and os.path.dirname(p) in dirs and is_source(p)
        )

    @property
    def share(self):
        return self.intact / self.refs if self.refs >= 5 else None

    @property
    def verdict(self):
        if self.churn is None:
            return "n/a"
        share = 1.0 if self.share is None else self.share
        if share >= 0.95 and self.churn <= 0.05:
            return "high"
        if share >= 0.80 and self.churn <= 0.20:
            return "medium"
        return "low"

    @property
    def order(self):
        rank = {"high": 0, "medium": 1, "low": 2, "n/a": 3}[self.verdict]
        return (rank, -(self.share if self.share is not None else 1.0), self.churn or 0, self.note.name)

    def count(self, kind):
        return sum(1 for p, r in self.rows.items() if r[1] == kind and p not in self.vendored)

    def refs_text(self):
        if not self.refs:
            return "none"
        return f"{self.intact}/{self.refs} ({100 * self.intact // self.refs}%)"


def corrected(repo_notes, name):
    try:
        with open(os.path.join(repo_notes, name), encoding="utf-8") as f:
            head = f.read(600)
    except FileNotFoundError:
        return "not imported"
    return "yes" if "corrected against" in head else "no"


def table(up, reports, repo_notes):
    out = [
        "# How far to trust each study note",
        "",
        "Generated by `tools/notes-drift/drift.py`; do not edit by hand. "
        f"Each note was read at upstream `{up.old[:8]}`; the pin is `{up.new[:10]}`.",
        "",
        "- **Lines intact**: of the line numbers and ranges the note cites, how many cover text that is "
        "byte-for-byte the same at the pin (it may have moved down or up).",
        "- **Churn**: lines added plus removed over old length, averaged over the cited files and weighted "
        "by how often the note cites each.",
        "- **Trust**: high = at least 95% intact and at most 5% churn; medium = at least 80% and at most 20%; "
        "low = anything else. It rates the note **as read at the old commit**. High does not mean complete: "
        "look at the new files listed under the note.",
        "- **Corrected**: the copy in this directory has since been checked against the pin. "
        "Trust a corrected note over its trust rating.",
        "- Links in the notes to `docs/design/`, `tools/` and `verifier/` (other than `verifier/claude-cli/`) "
        "point into the first attempt and do not resolve here.",
        "",
        "| Note | Trust | Lines intact | Churn | Files cited | unchanged | changed | moved | gone | Corrected |",
        "|---|---|---|---|---|---|---|---|---|---|",
    ]
    for r in sorted(reports, key=lambda r: r.order):
        name = r.note.name
        state = corrected(repo_notes, name)
        link = f"[{name[:-3]}]({name})" if state != "not imported" else name[:-3]
        churn = "–" if r.churn is None else f"{100 * r.churn:.0f}%"
        cited = len(r.rows) - len(r.vendored)
        out.append(
            f"| {link} | {r.verdict} | {r.refs_text()} | {churn} | {cited} | {r.count('unchanged')} "
            f"| {r.count('changed')} | {r.count('moved')} | {r.count('gone')} | {state} |"
        )
    out += [
        "",
        "## Per note",
        "",
        "Files that changed, moved or vanished, most changed first; `+a −d` is lines added and removed. "
        "Unchanged files are only counted.",
    ]
    for r in sorted(reports, key=lambda r: r.note.name):
        out += ["", f"### {r.note.name[:-3]}", ""]
        rows = [(p, v) for p, v in r.rows.items() if v[1] != "unchanged" and p not in r.vendored]
        rows.sort(key=lambda kv: (kv[1][1] != "gone", -(kv[1][2] + kv[1][3]), kv[0]))
        if not r.rows:
            out.append("Cites no upstream file.")
        elif not rows:
            out.append("Every cited file is unchanged.")
        else:
            out += ["| File | Now | Lines | Cites |", "|---|---|---|---|"]
            for path, (mentions, kind, added, removed, new) in rows:
                now = f"moved to `{new}`" if kind == "moved" else kind
                out.append(f"| `{path}` | {now} | +{added} −{removed} | {mentions} |")
        vendored = [p for p in r.vendored if r.rows[p][1] != "unchanged"]
        if vendored:
            out += [
                "",
                f"Vendored copies under `.repos/` that changed (not rated): {len(vendored)}. "
                "The installed `effect` (4.2.0, same patch) is the same at both commits.",
            ]
        if r.added:
            shown = ", ".join(f"`{p}`" for p in r.added[:20])
            more = f", and {len(r.added) - 20} more" if len(r.added) > 20 else ""
            out += ["", f"New source files in the directories it cites ({len(r.added)}): {shown}{more}."]
        if r.note.ambiguous:
            names = ", ".join(f"`{n}`" for n in sorted(r.note.ambiguous))
            out += ["", f"Not rated, several upstream files have this name: {names}."]
    return "\n".join(out) + "\n"


def remap(up, note):
    """The note with cited line numbers moved to the pin; changed ranges get a `~`."""
    lines = list(note.lines)
    by_span = collections.defaultdict(list)
    for index, a, b, path, start, end in note.refs:
        # A bare name under .repos/ usually means the installed package, which is not in git.
        if path.startswith(".repos/"):
            continue
        by_span[(index, a, b)].append((path, start, end))
    changed = []
    for (index, a, b), refs in sorted(by_span.items(), key=lambda kv: (kv[0][0], -kv[0][1])):
        text = lines[index][a:b]
        for path, start, end in refs:
            intact, lo, hi = up.move_range(path, start, end)
            gone = up.new_path(path) is None
            old = f"{start}" if start == end else None
            pattern = rf"(?<![\d~]){start}(?!\d)" if old else rf"(?<![\d~]){start}(\s?[–-]\s?)\d+"
            mark = "" if intact else "~"

            def sub(m, lo=lo, hi=hi, mark=mark, gone=gone, ranged=not old):
                if gone:
                    return m.group(0)
                return f"{mark}{lo}{m.group(1)}{hi}" if ranged and lo != hi else f"{mark}{lo}"

            text = re.sub(pattern, sub, text, count=1)
            if not intact:
                changed.append((index + 1, path, start, end, lo, hi))
        lines[index] = lines[index][:a] + text + lines[index][b:]
    return "\n".join(lines), sorted(changed)


def stamp(up, reports, repo_notes):
    """Puts the line saying how far to trust it on top of each imported note not yet corrected."""
    for r in reports:
        path = os.path.join(repo_notes, r.note.name)
        if not os.path.exists(path):
            continue
        with open(path, encoding="utf-8") as f:
            text = f.read()
        first, _, rest = text.partition("\n")
        if first.startswith("> Read at "):
            if "corrected against" in first:
                continue
            text = rest.lstrip("\n")
        detail = []
        if r.refs:
            detail.append(f"{r.refs_text()} of cited lines unchanged")
        if r.churn is not None:
            detail.append(f"{100 * r.churn:.0f}% churn in cited files")
        line = (
            f"> Read at upstream `{up.old[:8]}`. Drift to the pin `{up.new[:10]}`: **{r.verdict}** trust, "
            f"{', '.join(detail) or 'cites no upstream file'} ([drift table](drift.md)). Not yet corrected."
        )
        with open(path, "w", encoding="utf-8") as f:
            f.write(f"{line}\n\n{text}")


def pinned_commit():
    with open(os.path.join(ROOT, "scripts", "upstream-pin.sh"), encoding="utf-8") as f:
        return re.search(r'^UPSTREAM_COMMIT="([0-9a-f]{40})"', f.read(), re.M).group(1)


def main():
    home = os.path.expanduser("~")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--notes", default=os.path.join(home, "talia-restart/first-attempt/docs/upstream"),
                        help="the notes as written at the old commit")
    parser.add_argument("--repo-notes", default=os.path.join(ROOT, "docs/upstream"))
    parser.add_argument("--upstream", default=os.environ.get("TALIA_UPSTREAM"))
    parser.add_argument("--old", default=OLD)
    parser.add_argument("--new", default=None, help="default: the pin in scripts/upstream-pin.sh")
    parser.add_argument("--out", help="default: stdout")
    parser.add_argument("--stamp", action="store_true", help="also write the trust line on top of each note in --repo-notes")
    parser.add_argument("--remap", metavar="NOTE", help="print NOTE with its line numbers moved to the pin")
    args = parser.parse_args()
    new = args.new or pinned_commit()
    repo = args.upstream or os.path.join(home, "code", f"t3code-{new[:7]}")
    up = Upstream(repo, args.old, new)

    if args.remap:
        text, changed = remap(up, Note(up, args.remap))
        sys.stdout.write(text)
        for line, path, start, end, lo, hi in changed:
            print(f"note line {line}: {path}:{start}-{end} changed, now about {lo}-{hi}", file=sys.stderr)
        return

    names = sorted(n for n in os.listdir(args.notes) if re.match(r"\d\d-.*\.md$", n))
    reports = [Report(up, Note(up, os.path.join(args.notes, n))) for n in names]
    if args.stamp:
        stamp(up, reports, args.repo_notes)
    text = table(up, reports, args.repo_notes)
    if args.out:
        with open(args.out, "w", encoding="utf-8") as f:
            f.write(text)
    else:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()
