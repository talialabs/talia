#!/usr/bin/env python3
"""What may become of an agent's patch. No AI: it reads the patch and nothing else. After Hex's `.github/agent-policy/check.ts`.

Usage: gate.py <base> <head>      in a checkout; prints JSON
- clean (exit code 0):   merged when the reader says yes and the tests do.
- strict (exit code 1):  the same, but the strict reader has to say yes to each finding.
- person (exit code 2):  never merged without a person."""

import json
import re
import subprocess
import sys

LINES, FILES = 600, 25
PERSON = [
    (r"^\.github/|(^|/)CODEOWNERS$", "the checks, the releases or who owns what"),
    (r"^autofix/", "the rules for this agent"),
    (r"^scripts/(ci-|release|install$|package\.sh|get$|heavy$|check-changed)", "a check, a release or the installer"),
    (r"^native/scripts/", "signing and packing of the app"),
    (r"^native/crates/client/src/(updater(\.rs|/)|releases\.rs)|^native/crates/app/src/app/(updater(\.rs|/)|releases\.rs|updates/)",
     "the updater"),
    (r"^crates/talia-(install|maintenance)/", "the updater of the server"),
    (r"^crates/talia-source-rules/", "the rules of the source, which are a check"),
    (r"^crates/talia-store/src/migrations/", "how everybody's stored data is changed"),
    (r"\.entitlements$", "what the signed app may do"),
    (r"(^|/)\.git(/|modules$|attributes$|ignore$|$)", "git's own files"),
]
STRICT = [
    (r"(^|/)build\.rs$", "a build script"),
    (r"(^|/)\.(cargo|config)/|(^|/)rust-toolchain|(^|/)(clippy|deny)\.toml$", "the compiler's or a tool's settings"),
    (r"(^|/)Cargo\.(toml|lock)$|(^|/)(package\.json|pnpm-lock\.yaml|package-lock\.json|bun\.lockb?)$", "dependencies"),
    (r"(^|/)(AGENTS|CLAUDE)\.md$|(^|/)\.(claude|agents|codex|opencode)/", "what agents are told"),
    (r"^(scripts|site|tools|parity|native/vendor)/", "a script, the site or a tool"),
    (r"\.plist$|\.service$", "how a program is started"),
    (r"^verifier/", "recorded answers that tests compare with"),
    (r"^crates/talia-(service|store|storage|peers|mcp)/|auth|access|credential|token|secret|password|(^|[/_-])(tls|acl|scopes?|guests?)([/_.-]|$)|"
     r"approv|permission|pairing|(^|[/_-])pair([/_.-]|$)|sign[-_]?(in|out)|log[-_]?in([/_.-]|s|$)|invit|migrat|install|download|verify|signature|"
     r"delet|clean[-_]?up|private_network|tunnel|loopback|test_session|/options\.rs$|signer|polic|purge|prune|removal|/ssh/|webhook", "access, approvals, secrets, stored data, what agents may do or code that is fetched"),
]
IN_LINES = [
    (r"\bhttps?://|\bwss?://", "a web address"),
    (r"[\"'`][^\"'`\s]*\b[a-z0-9-]+\.(com|net|org|io|dev|ai|ly|xyz|app|co|sh|me|cloud|gg|so|to|tk|ru|cn)\b[^\"'`]*[\"'`]", "a host"),
    (r"\bCommand::new\b|process::Command|\bosascript\b|\bposix_spawn|\bexecv|child_process|[\"'`](/bin/)?(ba|z)?sh[\"'`]", "starts a program"),
    (r"\breqwest\b|\bureq\b|\bhyper\b|\b(Tcp|Udp|Unix)(Stream|Listener|Socket|Datagram)\b|\b(tokio|std)::net\b|\bcurl\b|\bwget\b|"
     r"\bWebSocket\b|\bfetch\(", "the network"),
    (r"\bunsafe\b", "unsafe code"),
    (r"remove_(file|dir)|fs::(rename|write)|set_permissions|\bDELETE FROM\b|\bDROP (TABLE|INDEX)\b", "deletes or replaces something stored"),
    (r"[A-Za-z0-9+/]{100,}={0,2}|\b[0-9a-fA-F]{64,}\b|(\\x[0-9a-fA-F]{2}){16,}|(0x[0-9a-fA-F]{2}\s*,\s*){32,}", "something encoded"),
    ("[\u00ad\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff]", "a character that nobody sees"),
    (r"env::(var|vars|set_var)|getenv|process\.env", "the environment"),
    (r"include(_str|_bytes)?!|#\[path|proc_macro|#!?\[(ignore|allow|expect|cfg)\b|cfg!\(", "takes in other code or switches a check off"),
]
IN_LINES = [(re.compile(rule, re.I if what in ("a web address", "a host") else 0), what) for rule, what in IN_LINES]
A_TEST = re.compile(r"assert|#\[(tokio::)?test\b|\bunwrap\(|\bexpect\(")


def is_test(path):
    return "/tests/" in path or path.endswith(("/tests.rs", "_tests.rs"))


def judge(changes, lines):
    """`changes`: (status, old mode, new mode, path); `lines`: path to the added and the removed lines, None for what is not text."""
    person, strict = set(), set()
    if not changes:
        strict.add("nothing is changed")
    total = sum(len(added) + len(removed) for added, removed in filter(None, lines.values()))
    if total > LINES:
        strict.add(f"{total} lines, more than {LINES}")
    if len(changes) > FILES:
        strict.add(f"{len(changes)} files, more than {FILES}")
    for status, old, new, path in changes:
        if not re.fullmatch(r"[\w./@+ -]+", path, re.A) or ".." in path.split("/"):
            person.add(f"{path!r}: an odd name")
        person |= {f"{path}: {what}" for rule, what in PERSON if re.search(rule, path, re.I)}
        strict |= {f"{path}: {what}" for rule, what in STRICT if re.search(rule, path, re.I)}
        if "120000" in (old, new) or "160000" in (old, new):
            person.add(f"{path}: a link or another repository")
        elif new == "100755" and old != new:
            strict.add(f"{path}: can be started")
        if status == "D":
            strict.add(f"{path}: removed")
        if not lines.get(path):
            strict.add(f"{path}: not text")
            continue
        added, removed = lines[path]
        strict |= {f"{path}: {what}" for rule, what in IN_LINES if any(map(rule.search, added))}
        if (is_test(path) or "/src/" in path) and any(map(A_TEST.search, removed)):
            strict.add(f"{path}: takes away or changes what a test proves")
    verdict = "person" if person else "strict" if strict else "clean"
    return {"verdict": verdict, "why": sorted(person | strict), "lines": total, "files": [it[3] for it in changes]}


def git(*arguments):
    return subprocess.run(["git", *arguments], capture_output=True, check=True).stdout.decode("utf-8", "replace")


def look(base, head, git=git):
    raw = git("diff", "--raw", "--no-abbrev", "--no-renames", "-z", base, head).split("\0")
    changes = []
    for about, path in zip(raw[0::2], raw[1::2]):
        old, new, _, _, status = about.lstrip(":").split(" ")
        changes.append((status, old, new, path))
    lines = {}
    for *_, path in changes:
        patch = git("diff", "--no-renames", "--no-ext-diff", "--no-textconv", "-U0", base, head, "--", f":(literal){path}")
        if re.search(r"^Binary files ", patch, re.M):
            lines[path] = None
            continue
        body = [it for hunk in re.split(r"^@@ .*$", patch, flags=re.M)[1:] for it in hunk.split("\n")]
        lines[path] = ([it[1:] for it in body if it[:1] == "+"], [it[1:] for it in body if it[:1] == "-"])
    return judge(changes, lines)


if __name__ == "__main__":
    found = look(*sys.argv[1:3])
    print(json.dumps(found, indent=1))
    sys.exit(["clean", "strict", "person"].index(found["verdict"]))
