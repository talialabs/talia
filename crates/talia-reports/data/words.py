#!/usr/bin/env python3
"""How words.txt was made. In the repository's root:

  words.py suggest <en_US.dic> <upstream checkout>
      small words of our own and upstream's writing, in three files or more,
      that the dictionary has too. What it prints is read by a person before it
      goes into the list.
  words.py forms <en_US.dic> < words.txt
      the list with the other forms of its words: plurals and tenses.
"""

import collections
import glob
import re
import sys

base, flags = set(), {}
for line in open(sys.argv[2], encoding="utf-8", errors="replace").read().split("\n")[1:]:
    word, _, marks = line.strip().partition("/")
    if re.fullmatch(r"[a-z]+", word):
        base.add(word)
        flags[word] = marks
ENDINGS = [("s", ""), ("es", ""), ("ies", "y"), ("ed", ""), ("ed", "e"), ("ied", "y"),
           ("ing", ""), ("ing", "e"), ("er", ""), ("er", "e"), ("ly", ""), ("est", ""),
           ("est", "e"), ("able", ""), ("ness", "")]


def known(word):
    if word in base:
        return True
    for end, instead in ENDINGS:
        if word.endswith(end) and word[: -len(end)] + instead in base:
            return True
    twice = re.fullmatch(r"(.+?)(.)\2(ed|ing|er)", word)
    if twice and twice[1] + twice[2] in base:
        return True
    return any(word.startswith(it) and word[len(it):] in base for it in ("un", "re"))


def forms(word):
    """What the dictionary's own rules for S, D, G and Y make of it."""
    marks = flags.get(word, "")
    consonant_y = bool(re.search(r"[^aeiou]y$", word))
    if "S" in marks:
        yield word[:-1] + "ies" if consonant_y else (
            word + "es" if re.search(r"[sxzh]$", word) else word + "s")
    if "D" in marks:
        yield word + "d" if word.endswith("e") else (
            word[:-1] + "ied" if consonant_y else word + "ed")
    if "G" in marks:
        yield word[:-1] + "ing" if word.endswith("e") else word + "ing"
    if "Y" in marks:
        yield word + "ly"


if sys.argv[1] == "forms":
    words = set(sys.stdin.read().split())
    words |= {form for word in words for form in forms(word)}
    print("\n".join(sorted(words)))
    sys.exit()

seen = collections.defaultdict(set)
files = glob.glob("docs/**/*.md", recursive=True)
files += glob.glob(sys.argv[3] + "/docs/**/*.md", recursive=True)
files += [it for it in glob.glob("crates/*/src/**/*.rs", recursive=True) if "test" not in it]
files += [it for it in glob.glob("native/crates/*/src/**/*.rs", recursive=True) if "test" not in it]
for name in files:
    text = open(name, errors="replace").read()
    if name.endswith(".rs"):
        text = "\n".join(it for it in text.split("\n") if re.match(r"\s*//", it))
    for word in re.findall(r"(?<![\w/.\-])[a-z]+(?![\w/\-])", text):
        seen[word].add(name)
print("\n".join(sorted(it for it in seen if len(seen[it]) >= 3 and known(it))))
