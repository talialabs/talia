// Gives upstream's McpProviderSessions the pages of a few threads and asks for
// them back, and prints what it answered. Regenerate with record.sh.
// A page's text is a list of [piece, times].
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as Effect from "effect/Effect";

const marker = ["[Earlier output truncated]\n\n", 1];
const text = (pieces) => pieces.map(([piece, times]) => piece.repeat(times)).join("");

const one = [["<p>one</p>", 1]];
const two = [["<p>two</p>", 1]];
const long = [["x", 10_000], ["END", 1]];
const other = [["y", 10_000], ["END", 1]];
const wide = [["\u{1F600}", 5_000], ["z", 1]];
const frame = { title: "Chart", height: 320 };

// One thread each. `keep` are the pages shown, in order; `take` what is asked.
const cases = [
  {
    name: "inline pages are known by their text and frame",
    keep: [{ html: two, ...frame }, { html: one, ...frame }],
    take: [
      { html: one, ...frame, title: "Other" },
      { html: one, ...frame, height: 321 },
      { html: one, ...frame, height: "" },
      { html: one, ...frame, height: "tall" },
      { html: one, title: "Chart" },
      { html: [["", 1]], ...frame },
      { ...frame },
      { html: one, ...frame, height: " 320 " },
      { html: one, ...frame },
      { html: two, ...frame },
    ],
  },
  {
    name: "a path is taken in the order it was shown",
    keep: [
      { html: one, path: "/a.html", ...frame },
      { html: two, path: "/a.html", ...frame },
      { html: one, ...frame },
    ],
    take: [
      { path: "/a.html", html: one, ...frame },
      { path: "", html: one, ...frame },
      { path: "/b.html", ...frame },
      { path: "/a.html", ...frame, height: 100 },
      { path: "/a.html", html: null, ...frame },
      { path: "/a.html", ...frame },
      { path: "/a.html", ...frame },
      { path: null, html: one, ...frame },
    ],
  },
  {
    name: "the same page twice is taken twice",
    keep: [{ html: one, ...frame }, { html: one, ...frame }],
    take: [{ html: one, ...frame }, { html: one, ...frame }, { html: one, ...frame }],
  },
  {
    name: "a cut text is known by its end",
    keep: [{ html: long, ...frame }],
    take: [
      { html: [["x", 100], ["END", 1]], ...frame },
      { html: [marker, ["q", 1], ["END", 1]], ...frame },
      { html: [marker], ...frame },
      { html: [marker, ["x", 9_000], ["END", 1]], ...frame },
      { html: [marker, ["x", 100], ["END", 1]], ...frame },
    ],
  },
  {
    name: "a cut text that two pages end with is neither",
    keep: [{ html: long, ...frame }, { html: other, ...frame }],
    take: [
      { html: [marker, ["END", 1]], ...frame },
      { html: [marker, ["y", 1], ["END", 1]], ...frame },
    ],
  },
  {
    name: "a text no longer than its cut is not a cut one",
    keep: [{ html: one, ...frame }],
    take: [{ html: [marker, ...one], ...frame }, { html: [marker, ["</p>", 1]], ...frame }],
  },
  {
    name: "lengths count UTF-16 units",
    keep: [{ html: wide, ...frame }],
    take: [{ html: [marker, ["\u{1F600}", 3], ["z", 1]], ...frame }],
  },
  {
    name: "a reported attachment takes that page whatever the input",
    keep: [{ html: one, ...frame }, { html: two, ...frame }],
    take: [
      { ...frame, reported: 9 },
      { html: one, ...frame, reported: 1 },
      { html: two, ...frame },
      { html: one, ...frame },
    ],
  },
  {
    name: "64 pages of a thread are kept",
    keep: Array.from({ length: 70 }, (_, at) => ({ html: one, title: `${at}`, height: 320 })),
    take: [
      { html: one, title: "5", height: 320 },
      { html: one, title: "6", height: 320 },
    ],
  },
];

const answers = Effect.gen(function* () {
  const sessions = yield* McpProviderSessions.McpProviderSessions;
  for (const [number, scenario] of cases.entries()) {
    const thread = `thread-${number}`;
    for (const [at, { html, ...shown }] of scenario.keep.entries()) {
      yield* sessions.recordHtmlRender(
        thread,
        { ...shown, html: text(html) },
        { attachmentId: `page-${at}`, title: shown.title, height: shown.height },
      );
    }
    for (const asked of scenario.take) {
      const { reported, html, ...rest } = asked;
      const input = { ...rest, ...(html === undefined ? {} : { html: html && text(html) }) };
      const got = yield* sessions.takeHtmlRender(
        thread,
        input,
        reported === undefined ? undefined : { attachmentId: `page-${reported}` },
      );
      asked.got = got?.attachmentId ?? null;
    }
  }
  return cases;
});

const answered = await Effect.runPromise(
  Effect.provide(answers, McpProviderSessions.layer),
);
console.log(JSON.stringify(answered));
