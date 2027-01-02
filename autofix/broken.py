"""What is red in the complete run of `main`, in parts that one repair each can mend, and the issue for each. Looks at logs, calls nobody."""

import re
from datetime import datetime

import form

# More groups than this have one cause that is no single module's.
MANY, TOGETHER = 5, "many tests"
TITLE = "main is red: "
# Of one test's log: for the issue, for the agent; of a whole job that is no test.
SHORT, FULL, JOB = 1200, 6000, 20000
# GitHub calls a job `cancelled` that ran to its time limit, which for those with tests is 30 minutes or more.
LIMIT = 29 * 60


def lane(name):
    """A job without its number: which part a test runs in changes."""
    return re.sub(r" (\d+/\d+|rest)$", "", name)


def module(test):
    """`names::a_dialog` is of `names`; nextest writes `talia-server::it names::a_dialog`."""
    program, _, path = test.rpartition(" ")
    return f"{program} {path.split('::')[0]}".strip()


def said_by(test, log):
    """What a test said as it fell, and the same with what stands around it."""
    own = re.escape(test.split(" ")[-1])
    fell = list(re.finditer(rf"(?m)^ *thread '{own}'[^\n]* panicked at ", log))
    if not fell:
        at = log.rfind(f"---- {test.split(' ')[-1]} stdout ----")
        return "", log[at:at + FULL] if at >= 0 else ""
    at = fell[-1].start()
    text = re.split(r"(?m)^ *(?:stack backtrace:|note: |---- )", log[at:at + SHORT])[0]
    return text.strip(), log[max(0, at - FULL * 2 // 3):at + FULL // 3]


def hung(job):
    if job["conclusion"] == "timed_out":
        return True
    began, ended = (datetime.fromisoformat((job.get(it) or "1970-01-01T00:00:00Z").replace("Z", "+00:00")) for it in ("started_at", "completed_at"))
    return job["conclusion"] == "cancelled" and (ended - began).total_seconds() > LIMIT


def groups(jobs, red_tests):
    found = {}
    for job in jobs:
        # Stopped, or it never began: nothing in the code says why.
        if job["conclusion"] == "cancelled" and not hung(job) or not job["log"]:
            continue
        for test in sorted(red_tests(job["log"])):
            group = found.setdefault(module(test), {"name": module(test), "tests": [], "job": None, "short": "", "log": ""})
            short, full = said_by(test, job["log"])
            group["tests"].append(test)
            group["short"] += f"{short}\n\n" if short else ""
            group["log"] += f"== {test}, in {job['name']}\n{full}\n\n"
        if not red_tests(job["log"]):
            text = job["log"].rpartition("##[error]Process completed")[0].strip() or job["log"].strip()
            text = "It ran to its time limit.\n" * hung(job) + text[-SHORT:], text[-JOB:]
            group = found.setdefault(lane(job["name"]), {"name": lane(job["name"]), "tests": [], "job": lane(job["name"]), "short": text[0], "log": ""})
            group["log"] += f"== {job['name']}\n{text[1]}\n\n"
    tests = [it for it in found.values() if it["tests"]]
    if len(tests) > MANY:
        found = {name: it for name, it in found.items() if not it["tests"]}
        found[TOGETHER] = {"name": TOGETHER, "tests": [name for it in tests for name in it["tests"]], "job": None,
                               "short": "".join(it["short"] for it in tests), "log": "".join(it["log"][:FULL // 2] for it in tests)}
    every = {test for it in tests for test in it["tests"]}
    lanes = {it["job"] for it in found.values() if it["job"]}
    return [it | {"log": it["log"][:JOB * 2], "beside": sorted(every - set(it["tests"])), "lanes": sorted(lanes - {it["job"]})}
            for it in found.values()]


def title(group):
    return f"{TITLE}{group['name']}"


def wrote(title, body):
    """Whether an issue looks like one from here. It has the name of the account that this runs with, but that person did not write it."""
    return title.startswith(TITLE) or bool(re.search(r"\b(is|are) red in the complete run of `main`, and (was|were) red again when ", body or ""))


def issue(group, run, short=True):
    """The issue in the fields of the form, as everybody's. `run`: the complete run, as GitHub tells of it."""
    if group["tests"]:
        what = "These tests are red in the complete run of `main`, and were red again when they ran once more:\n\n"
        names, more = group["tests"][:12], len(group["tests"]) - 12
        what += "\n".join(f"- `{it}`" for it in names) + (f"\n- and {more} more" if more > 0 else "")
    else:
        what = f"The job `{group['job']}` is red in the complete run of `main`, and was red again when it ran once more."
    # Four spaces make it code, in which nothing calls a person, closes an issue or begins a heading.
    code = "\n".join(f"    {line}" for line in form.plain(group["short"]).splitlines())[:1900] if short else ""
    fields = {
        "kind": "Something is wrong", "place": "Something else", "version": f"main {run['head_sha'][:10]}", "happened": what[:2900],
        "steps": f"The run: {run['html_url']}\n\nAll tests of a branch: `gh workflow run ci.yml --ref BRANCH`",
        "more": f"What it says:\n\n{code}" if code.strip() else form.NONE}
    return "\n\n".join(f"### {heading}\n\n{fields[key]}" for key, heading in form.HEADINGS) + "\n"
