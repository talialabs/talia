"""Which tests were red in a job, by what its log says, and which of them are dangerous to get wrong. For `decide`."""
import re

# Nobody may lean on a second try where a mistake costs the person something: approvals, answers, sending, stopping, deleting, the
# updater, signing, sign-in, stored data. Known to be none of that are only the tests of these crates, which reckon or show.
HARMLESS = {"talia-placeholders", "talia-run-output", "talia-search", "talia-themes"}
HIGH = re.compile(r"approv|allow|den[iy]|answer|interrupt|sen[dt]|stop|resum|delet|remov|updat|sign|token|secret|password|pair|stor|sav|writ|migrat", re.I)


def high(test):
    return test["kind"] != "server" or test["crate"] not in HARMLESS or bool(HIGH.search(test["name"]))


def called(test):
    return f"{test['kind']} {test['crate'] + '::' + test['target'] + ' ' if test['crate'] else ''}{test['name']}"


def plain(name):
    """`called` begins with the kind, the test runner's own names do not."""
    return re.sub(r"^(server|native) ", "", name)


def dangerous(name):
    """The same as `high`, of a name as the test runner prints it: "<crate>::<target> <test>"."""
    of_server = re.fullmatch(r"(?:server )?([\w-]+)(?:::\S+)? (\S+)", name)
    return high({"kind": "server", "crate": of_server[1], "name": of_server[2]}) if of_server else True


def lines_of(log):
    """A log without the times and colours."""
    return [re.sub(r"\x1b\[[0-9;]*m", "", re.sub(r"^\ufeff?\d{4}-\S+Z ?", "", line)) for line in log.split("\n")]


def twice_in(lines):
    """The tests that needed a second try. Their job is green, so nothing else tells it."""
    found = []
    for line in lines:
        name = re.match(r"\s*(?:TRY \d+ PASS|FLAKY \d+/\d+) +\[[^\]]*\] *(?:\([^)]*\) *)?(.+)$", line) or re.match(r"FLAKY (\S+ .+)$", line)
        if name:
            found.append(name[1].strip())
    return list(dict.fromkeys(found))


def names_in(title, lines):
    """The red tests in the log of the job of this name."""
    found = {}

    def add(kind, crate, target, name):
        found.setdefault((kind, crate, target, name), {"kind": kind, "crate": crate, "target": target, "name": name})

    broken = any(re.match(r"error(\[|:)|Diff in", line) for line in lines)
    if title.startswith("lint"):
        add("lint", "", "", title)
    # The programs of the app's tests: in part 1 four of them, one after the other (scripts/ci-native-tests); `it` in the others.
    programs = [("talia-native-client", "lib"), ("talia-native-client", "it"), ("talia-native", "lib")] if re.match(r"native \(1/", title) else []
    nth, here = -1, ("talia-native", "it")
    for line in lines:
        # nextest: "FAIL [ 0.8s] (2/30) talia-x::it a::b".
        red = re.match(r"\s+(?:TRY \d+ )?(?:FAIL|TIMEOUT|ABORT|SIG\w+|LEAK-FAIL) \[[^\]]*\] (?:\([^)]*\) )?(\S+) (\S+)$", line)
        if red:
            both = re.escape(f"{red[1]} {red[2]}")
            if not any(re.match(rf"\s+(?:TRY \d+ PASS|FLAKY[^\[]*) \[.*{both}$", other) for other in lines):
                crate, _, target = red[1].partition("::")
                add("server", crate, target or "lib", red[2])
        # cargo names each program.
        runs = re.match(r"\s+Running (?:unittests )?\S+ \(target/debug/build/([a-z0-9_-]+)/.*/out/(\w+)-[0-9a-f]+\)$", line)
        if runs:
            programs = [*[None] * (nth + 1), (runs[1], "it" if runs[2] == "it" else "lib")]
            continue
        if re.match(r"running \d+ tests?$", line):
            nth += 1
            here = programs[nth] if nth < len(programs) else ("talia-native", "it")
        red = re.match(r"test (\S+) \.\.\. FAILED$", line)
        if red and title.startswith(("native (", "parts (", "named")):
            add("native", *here, red[1])
        red = re.match(r"(\d\d-[a-z0-9-]+) +FAIL\b", line)
        if red and title.startswith(("parity", "chosen")) and f"FLAKY parity {red[1]}" not in lines:
            add("parity", "", "", red[1])
        red = re.match(r"\[([a-z0-9-]+)(?:, again)?\] FAIL  (.*)  \(.*\)$", line)
        if red and title.startswith("walk") and f"FLAKY walk {red[2]}" not in lines:
            add("walk", "", "", red[2])
    if title == "parts (0)" and not found and broken:
        add("lint", "", "", title)
    return list(found.values())
