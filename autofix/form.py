#!/usr/bin/env python3
"""The fields of an issue that was written with the form, or nothing. Strangers write issues: only this goes on to an agent.

Usage: form.py < issue.md > fields.json"""

import json
import re
import sys

KINDS = {"Something is wrong", "Something small is missing"}
PLACES = {"Mac app", "Linux app", "Server", "Web app", "Command line", "Something else"}
# As in .github/ISSUE_TEMPLATE/report.yml, in its order.
HEADINGS = [("kind", "Kind"), ("place", "Where"), ("version", "Version"), ("happened", "What happens"),
            ("steps", "How to see it"), ("more", "Anything else")]
NONE = "_No response_"
MOST = {"happened": 3000, "steps": 3000, "more": 2000}
# Not seen by the person who reads the issue, but by an agent.
HIDDEN = re.compile("[\u00ad\u034f\u061c\u115f-\u1160\u17b4-\u17b5\u180b-\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff9-\ufffb\U000e0000-\U000e0fff]")


class NoForm(Exception):
    pass


def plain(text):
    """What a person sees of it. Again until nothing changes: what is taken out can bring together what stood around it."""
    text = "".join(it for it in HIDDEN.sub("", text) if it in "\n\t" or it.isprintable())
    for _ in range(20):
        before, text = text, once(text)
        if text == before:
            return text.strip()
    return re.sub(r"[<>\[\]()/]", "", text).strip()


def once(text):
    text = re.sub(r"<!--.*?(-->|\Z)", "", text, flags=re.S)
    text = re.sub(r"!?\[([^\]\n]*)\]\([^)\n]*\)", r"\1", text)
    text = re.sub(r"\b[a-z][a-z0-9+.-]*://\S+|\bwww\.\S+", "[address]", text, flags=re.I)
    return re.sub(r"<[^>\n]{0,2000}>", "", text)


def read(body):
    # Before any expression looks at it: some take long over what somebody wrote to make them.
    if len(body or "") > 12000:
        raise NoForm("it is too long")
    rest = "\n" + (body or "").replace("\r\n", "\n").strip()
    fields = {}
    for number, (key, heading) in enumerate(HEADINGS):
        start = f"\n### {heading}\n"
        if not rest.startswith(start):
            raise NoForm(f"no heading {heading}")
        rest = rest[len(start):]
        if number + 1 < len(HEADINGS):
            following = f"\n### {HEADINGS[number + 1][1]}\n"
            value, found, rest = rest.partition(following)
            if not found:
                raise NoForm(f"nothing after {heading}")
            rest = following + rest
        else:
            value = rest
        value = plain(value)
        fields[key] = "" if value == NONE else value
    if fields["kind"] not in KINDS or fields["place"] not in PLACES:
        raise NoForm("kind or place is not of the list")
    if not re.fullmatch(r"[A-Za-z0-9.,+() _-]{1,100}", fields["version"]):
        raise NoForm("the version is none")
    for key, most in MOST.items():
        if len(fields[key]) > most:
            raise NoForm(f"{key} is too long")
        if not fields[key] and key != "more":
            raise NoForm(f"{key} is empty")
    return fields


if __name__ == "__main__":
    try:
        print(json.dumps(read(sys.stdin.read()), indent=1, ensure_ascii=False))
    except NoForm as why:
        sys.exit(f"no form: {why}")
