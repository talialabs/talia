#!/usr/bin/env python3
"""The fields of an issue that was written with the form, or nothing. Strangers write issues: only this goes on to an agent.

Usage: form.py < issue.md > fields.json"""

import json
import re
import sys
from html.parser import HTMLParser

KINDS = {"Something is wrong", "Something small is missing"}
PLACES = {"Mac app", "Linux app", "Server", "Web app", "Command line", "Something else"}
# As in .github/ISSUE_TEMPLATE/report.yml, in its order.
HEADINGS = [("kind", "Kind"), ("place", "Where"), ("version", "Version"), ("happened", "What happens"),
            ("steps", "How to see it"), ("more", "Anything else")]
NONE = "_No response_"
MOST = {"happened": 3000, "steps": 3000, "more": 2000}
# Signs of a free text, as only a trusted account's issue has one.
FREE = 30000
# Not seen by the person who reads the issue, but by an agent.
HIDDEN = re.compile("[\u00ad\u034f\u061c\u115f-\u1160\u17b4-\u17b5\u180b-\u180e\u200b-\u200f\u202a-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0\ufff9-\ufffb\U000e0000-\U000e0fff]")


class NoForm(Exception):
    pass


def visible(text):
    return "".join(it for it in HIDDEN.sub("", text) if it in "\n\t" or it.isprintable())


def plain(text):
    """What a person sees of it. Again until nothing changes: what is taken out can bring together what stood around it."""
    text = visible(text)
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


class Shown(HTMLParser):
    """The words of an issue as GitHub shows it. Comments, the words of a picture and where a link leads are no words of that page."""
    LINES = {"p", "div", "li", "tr", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "details", "summary", "table", "ul", "ol"}
    # Formulas and diagrams can have words that are not drawn. What is crossed out was taken back, and `rp` is drawn nowhere.
    LEFT_OUT = {"math-renderer": "[picture]", "section": "[picture]"} | dict.fromkeys(("svg", "script", "style", "template", "del", "s", "strike", "rp"), "")
    # How GitHub shows a quote that begins with [!NOTE], and the lines of a file that a link leads to.
    QUOTES = {"markdown-alert", "blob-wrapper"}

    def __init__(self, page):
        super().__init__()
        self.lines, self.code, self.out, self.depth = [""], 0, None, 0
        # Of each open div and blockquote whether it is a quote; of each open list its next number.
        self.quotes, self.lists = [], []
        self.feed(page)
        self.close()
        # A space of another kind is still one: without it "not able" would be "notable".
        text = re.sub(r"[^\S\n\t]", " ", "\n".join(it.rstrip() for it in self.lines))
        self.text = re.sub(r"\n{3,}", "\n\n", visible(text)).strip()

    def line(self, empty=False):
        if empty or self.lines[-1].strip("> "):
            self.lines.append("")
        self.lines[-1] = "> " * sum(self.quotes)

    def handle_starttag(self, tag, attrs):
        about = dict(attrs)
        named = about.get("class") or ""
        if self.out:
            self.depth += tag == self.out
            return
        if tag in self.LEFT_OUT and (tag != "section" or "js-render" in named):
            self.out, self.depth = tag, 1
            self.lines[-1] += self.LEFT_OUT[tag]
            return
        if tag in ("div", "blockquote"):
            self.quotes.append(tag == "blockquote" or bool(self.QUOTES & set(named.split())))
        if tag in ("ul", "ol"):
            start = about.get("start") or "1"
            self.lists.append(int(start) if tag == "ol" and re.fullmatch(r"\d{1,9}", start) else None)
        if tag in self.LINES:
            self.line()
        if tag == "pre":
            self.code += 1
            self.lines[-1] += "```"
            self.line()
        if tag == "li":
            number = self.lists[-1] if self.lists else None
            self.lines[-1] += "- " if number is None else f"{number}. "
            if number is not None:
                self.lists[-1] += 1
        if tag == "img":
            self.lines[-1] += "[picture]"
        if tag == "input":
            self.lines[-1] += "[x]" if "checked" in about else "[ ]"

    def handle_endtag(self, tag):
        if self.out:
            self.depth -= tag == self.out
            self.out = self.out if self.depth else None
            return
        if tag == "pre":
            self.line()
            self.lines[-1] += "```"
            self.code -= 1
        if tag in ("div", "blockquote") and self.quotes:
            self.quotes.pop()
        if tag in ("ul", "ol") and self.lists:
            self.lists.pop()
        if tag in self.LINES:
            self.line()
        elif tag in ("td", "th"):
            self.lines[-1] += " | "

    def handle_data(self, data):
        if self.out:
            return
        # What stands between two tags of the page only sets them apart there.
        if not self.code and not data.strip():
            data = " "
        first, *others = data.split("\n")
        self.lines[-1] += first if self.code or self.lines[-1].strip("> ") else first.lstrip()
        for it in others:
            self.line(empty=self.code > 0)
            self.lines[-1] += it


def free(title, page):
    """An issue of a trusted account, which needs no form. `page`: its text as GitHub shows it, in HTML."""
    fields = {"title": visible(title).strip(), "text": Shown(page).text}
    if not fields["title"]:
        raise NoForm("it has no title")
    if len(fields["text"]) > FREE:
        raise NoForm("it is too long")
    return fields


if __name__ == "__main__":
    try:
        print(json.dumps(read(sys.stdin.read()), indent=1, ensure_ascii=False))
    except NoForm as why:
        sys.exit(f"no form: {why}")
