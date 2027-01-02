"""What `try-tabs` does with the windows a page asks for, in a tab that an agent may work in:

    windows-steps.py steps <part>            the steps, for the example `tabs`
    windows-steps.py heard <part> <file>     whether each came as the tab or the window that it is

Each of the PARTS is for a run of its own, so that they go at once.

The features and what Chromium makes of them are in windows.tsv; the rest a page could try."""

import re
import sys
from pathlib import Path
from urllib.parse import quote, unquote

HERE = Path(__file__).parent
SCRIPTS = HERE.parent / "crates/client/src/browser/driver"
FIRST = 1 << 30
PARTS = 4
SHIFT = 8

# WebKit's own word is for a window, whatever the text comes to: so it is one here and a tab in Chromium.
WINDOWS = ["popup=0,width=300,height=200", "popup=0,menubar=no,toolbar=no", "menubar,toolbar,location=no,status,scrollbars",
           "menubar,toolbar,status,scrollbars,width=300,height=200", "toolbar,toolbar=no,menubar,status,scrollbars"]
SHIFTED = "link.dispatchEvent(new MouseEvent('click', { shiftKey: true, bubbles: true, cancelable: true }))"
# On nothing. What the page made itself of Shift is over with it.
PRESS = ((600, 400, 0), "")
FRESH = "document.body.append(window.fresh = document.createElement('iframe')); "

# A script, and for each page that it opens whether that is a window of its own.
OTHERS = [
    ("open()", "0"),
    ("open('/two', '_blank', null)", "0"),
    ("open('/two', '_blank', undefined)", "0"),
    (SHIFTED + "; " + SHIFTED, "11"),
    ("link.click()", "1"),
    PRESS,
    ("link.addEventListener('click', () => document.body.dispatchEvent(new MouseEvent('click', { bubbles: true })), { once: true }); "
     + SHIFTED, "1"),
    PRESS,
    ("link.click()", "0"),
    ("apart.click()", "0"),
    ("form.submit()", "0"),
    # A frame that is new has another `open`, of which nothing is known.
    (FRESH + "fresh.contentWindow.open('/two')", "1"),
    ("fresh.contentWindow.open('/two', '_blank', 'popup')", "1"),
    ("fresh.contentWindow.open('/two')", "0"),
    # What was said before it is over once the page went elsewhere.
    ("open('/two', 'inner'); " + FRESH + "fresh.contentWindow.open('/two')", "1"),
    # Words that are others each time they are asked for, and that open a page themselves.
    ("let n = 0; open('/two', '_blank', { toString: () => (n++ ? 'popup' : '') })", "0"),
    ("let n = 0; open('/two', '_blank', { toString: () => (n++ ? '' : 'popup') })", "1"),
    ("open('/two', '_blank', { toString: () => (open('/two', '_blank', 'popup'), '') })", "10"),
    ("open('/two', '_blank', { toString: () => (open('/two'), 'popup') })", "01"),
    # What the page says itself, as the scripts would.
    ("for (const one of [window, document, document.documentElement]) one.dispatchEvent(new CustomEvent('talia-opens',"
     " { detail: '' })); open('/two', '_blank', 'popup')", "1"),
    ("const line = document.appendChild(document.createComment('talia-opens')); line.dispatchEvent(new"
     " CustomEvent('talia-opens', { detail: '' })); " + FRESH + "fresh.contentWindow.open('/two', '_blank', 'popup')", "1"),
    # Its own code in the midst of what is said, by what every object has, with an `open` that nobody watches.
    (FRESH + "window.native = fresh.contentWindow.open; let n = 0; Object.defineProperty(Object.prototype, 'bubbles', { configurable: true,"
     " get() { if (n++) throw 1; } }); try { open('/two', 'inner') } catch {} native.call(window, '/two', '_blank', 'popup')", "1"),
    ("Object.defineProperty(Object.prototype, 'bubbles', { configurable: true, get() { delete Object.prototype.bubbles;"
     " native.call(window, '/two', '_blank', 'popup') } }); open('/two', 'inner'); new CustomEvent('any', {})", "1"),
    # It writes itself anew.
    ("document.open(); document.write('<p>Anew'); document.close(); open('/two')", "0"),
    ("open('/two', '_blank', 'popup')", "1"),
    # From here on the page has its own of everything.
    ("window.CustomEvent = function () { return new Event('talia-opens') }; EventTarget.prototype.dispatchEvent = () => true;"
     " Reflect.apply = () => null; String.prototype.replace = () => ''; RegExp.prototype.exec = () => null;"
     " Object.defineProperty(Object.prototype, 'detail', { get: () => '' }); open('/two', '_blank', 'popup')", "1"),
    ("open('/two')", "0"),
    ("const own = open; window.open = (to, name) => own(to, name, 'scrollbars=yes'); open('/two', '_blank')", "1"),
]


def features():
    lines = (HERE / "windows.tsv").read_text().splitlines()
    return [line.split("\t") for line in lines if not line.startswith("#")]


def cases(part):
    if part == 0:
        # A press on the page's buttons, with Shift and without: one opens as it goes down.
        for x, y in ((50, 20), (290, 20)):
            yield (x, y, SHIFT), "1"
            yield (x, y, 0), "0"
        # Two links at once, and a frame that has the one above it open the page.
        for x, y, comes in ((530, 20, 2), (50, 230, 1), (530, 20, 2)):
            yield (x, y, SHIFT), "1" * comes
            yield (x, y, 0), "0" * comes
        # A click with Shift that the page makes itself as a press begins, and then no more of it.
        yield (440, 230, 0), "1"
        yield (50, 20, 0), "0"
        # A script is of no press, also when the last one was with Shift.
        yield (600, 400, SHIFT), ""
        yield (None, 1100), ""
        yield "open('/two')", "0"
        yield (600, 400, SHIFT), ""
        yield (None, 1100), ""
        yield "link.click()", "0"
        yield from OTHERS
        return
    for is_window, text in features()[part - 1 :: PARTS - 1]:
        is_window = "1" if unquote(text) in WINDOWS else is_window
        yield f"open('/two', '_blank', decodeURIComponent('{text}'))", is_window


def steps(part):
    scripts = [quote((SCRIPTS / name).read_text(), safe="") for name in ("page.js", "console.js")]
    print("> here 0 1", "> drives 0 " + " ".join(scripts), "size 1 640 480 1", "> open 1 BASE/windows 1",
          "> kept 1 1", "until at|1|1|BASE/windows|Windows|0|", "wait 500", sep="\n")
    new = FIRST
    for number, (script, comes) in enumerate(cases(part), 1000):
        if script[0] is None:
            print(f"wait {script[1]}")
        elif isinstance(script, str):
            print(f"> run 1 {number} " + quote(script + "; return 'done'", safe=""))
        else:
            x, y, holds = script
            print(*(f"> point 1 {what} {x} {y} 0 {held} 1 {holds}" for what, held in (("down", 1), ("up", 0))), sep="\n")
        # A page may open four in a second.
        print(f"wait {400 * max(len(comes), 1)}")
        for _ in comes:
            print(f"> close {new}")
            new += 1
    print("wait 500")


def heard(part, file):
    came = dict(re.findall(r"^popup\|1\|(\d+)\|([01])\|1$", Path(file).read_text(), re.M))
    new, wrong = FIRST, 0
    for script, comes in cases(part):
        for is_window in comes:
            if came.get(str(new)) != is_window:
                wrong += 1
                print(f"{unquote(str(script))}: {came.get(str(new))} and not {is_window}")
            new += 1
    print(f"{new - FIRST} pages, {wrong} wrong")
    return wrong or len(came) != new - FIRST


if __name__ == "__main__":
    what, part, *file = sys.argv[1:]
    sys.exit(steps(int(part)) if what == "steps" else bool(heard(int(part), *file)))
