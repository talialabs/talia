// Records what upstream's ranking, matching and snippet functions answer.
//
//   . scripts/upstream-env.sh
//   node crates/talia-search/upstream/make-palette.mjs
import { cleanUp, load, shared, write } from "./lib.mjs";

const Palette = await shared("paletteSearch.ts");
const Search = await load("src/orchestration-v2/ThreadSearch.ts");
const Index = await load("src/orchestration-v2/messageSearchIndex.ts");
const Webhook = await load("src/scheduledTasks/webhookUrlToken.ts");

const queries = [
  "auth", "AUTH", "oauth", "tok", "token", "tokens", "auth tok", "tokens auth", "rust",
  "trust", "\"auth token\"", "\"auth  token\"", "\"the auth\"", "“auth token”", "\"ab\"",
  "fermeture", "fermee", "fermée", "FERMÉE", "fe\u0301e", "reparer", "straße", "strasse",
  "σοφ", "σοφος", "ΣΟΦΟΣ", "İstanbul", "istanbul", "don't", "don’t", "dont", "café", "cafe",
  "日本", "日本語", "検索", "テスト", "の検", "カ", "がき", "한국", "ไทย", "getUser", "getuser", "get user",
  "user", "snake_case", "snake case", "camelCase", "case", "deps/upgrade", "src/main.rs",
  "main.rs", "rs", "a_b", "[x]", "c++", "#123", "123", "1a2b3c4", "deadbeef", "v2.11.1",
  "🎉", "party 🎉", "ab", "x", "  spaced   out ", "ne%le", "*", "?", "re-run", "rerun",
  "e-mail", "email", "iOS", "ios", "macOS", "node.js", "nodejs", "O'Brien", "ﬁle", "file",
  "ǅ", "Ⅳ", "½", "naive", "naïve", "resume", "résumé", "ß", "ss",
];

const texts = [
  "Fix the auth token refresh",
  "the OAuth redirect is broken; tokens expire",
  "AuthToken, auth-token, auth_token and authtoken",
  "Trust me: rust is fine. Rustlang too",
  "auth\n  token",
  "auth   token",
  "the auth of the token",
  "Tokens for auth are cheap",
  "La fermeture est fermée; réparer la porte",
  "FERMÉE le lundi",
  "fe\u0301rme\u0301e de\u0301compose\u0301e",
  "Die Straße und die STRASSE",
  "Ο σοφός ΣΟΦΟΣ σοφο",
  "İstanbul ve istanbul",
  "don't stop, don’t stop, dont stop",
  "Un café, un cafe, deux CAFÉS",
  "日本語の検索テストです。検索 テスト",
  "カタカナのがぎぐげごとかき",
  "한국어 검색 테스트",
  "ภาษาไทยทดสอบ",
  "getUserById returns the user; get user",
  "a snake_case name and SNAKE_CASE",
  "camelCase CamelCase camel case HTTPServer XMLHttpRequest",
  "deps/upgrade-2026 and src/main.rs:42 and ./main.rs",
  "a_b a-b a.b a b [x] c++ C# f#",
  "see #123 and pull request 123, commit 1a2b3c4d5e and deadbeefcafe",
  "version v2.11.1 and 2.11.10",
  "release 🎉 party! 👩‍👩‍👧 family 🇫🇷 flags",
  "ab abc xab x",
  "spaced out text, spacedout",
  "100% ne%le needle * ? glob",
  "re-run the rerun, e-mail the email",
  "iOS and macOS, node.js and nodejs",
  "O'Brien and OBrien",
  "a ﬁle named file and ﬂag",
  "ǅ ǆ Ǆ Ⅳ ⅳ ½ ¼",
  "naïve naive résumé resume RÉSUMÉ",
  "weiß weiss WEISS ẞ",
  "  leading and trailing whitespace  ",
  "",
  "line one\n\nline two auth\nline three token",
  "# Heading auth\n\ntoken body",
  "## auth token\nrest",
  "`auth` **token** __auth__",
  "xauthx xxauth authxx preauth Preauth preAuth",
  "AUTHORIZATION Authorization authorisation",
  "auth, auth; auth! (auth) [auth] {auth} \"auth\" 'auth'",
  "\u{1d400}uth bold math, \u{10400}\u{10428} deseret",
  "1auth 2 auth3 auth_4",
];

const folded = queries.map((query) => ({
  query,
  folded: Palette.foldSearchQuery(query),
  tokens: Palette.messageSearchTokens(query),
  picked: Palette.pickedQuery(query),
}));

const matches = queries.map((query) => {
  const matcher = Palette.messageMatcher(query);
  return texts.map((text) => {
    const match = matcher(text);
    return match === null ? null : [match.quality, match.offset];
  });
});

const long = [
  "word ".repeat(30) + "needle " + "tail ".repeat(60),
  "needle" + " filler".repeat(60),
  "intro\n\n```js\nconst needle = 1;\n```\n\n**bold** `code` " + "more ".repeat(60),
  "é".repeat(100) + " needle " + "e\u0301".repeat(150),
  "👩‍👩‍👧 ".repeat(40) + "needle " + "🇫🇷".repeat(100),
  "a".repeat(20) + "\u0301\u0302\u0303" + "b".repeat(300),
  "x".repeat(23) + "👍🏽" + "y".repeat(214) + "👍🏽" + "z".repeat(50),
  "กำ".repeat(130),
  "क्षि ".repeat(80),
  "\n\n\n   \n\nneedle\n \n\ntail\r\n\r\nmore",
  "short text with needle",
  "한".repeat(20) + "\u1100\u1161\u11a8".repeat(100),
  "> quote\n> - list\n* **needle** *em* ~~gone~~ [link](u)\n" + "x ".repeat(200),
];
const snippets = long.flatMap((text) => {
  const at = text.indexOf("needle");
  const offsets = new Set([0, 1, 5, 23, 24, 25, 100, 240, text.length - 1, text.length]);
  if (at >= 0) offsets.add(at);
  return [...offsets]
    .filter((offset) => offset >= 0 && offset <= text.length)
    .map((offset) => ({ text, offset, snippet: Search.buildSearchSnippet(text, offset) }));
});

const webhooks = [
  "call https://talia.example/hooks/abc123/secret-token now",
  "/hooks/abc/def",
  "http://127.0.0.1:3773/api/hooks/scheduled-task:1/wh_0123456789abcdef?x=1",
  "[hook](https://h.example/hooks/1/token)",
  "see /hooks/ alone and /hooks/x",
  "no hook here",
  "https://h.example/hooks/id/tok<en> and https://h.example/hooks/id/token.",
].map((text) => ({ text, out: Webhook.withoutWebhookUrlToken(text) }));

const plain = [
  "a [link](https://example.com) here",
  "![image](pic.png) and [**bold**](u \"title\")",
  "<https://example.com/a> and <user@example.com>",
  "[ref][1] and [1]: http://x",
  "`[code](not)` and ```\n[block](x)\n```",
  "nested [a [b] c](d) and \\[escaped](e)",
  "[spaced] (no)",
  "[one](1)[two](2)",
  "[unclosed](http://x and more",
  "[paren](http://x/(y)) tail",
  "plain text, no links",
].map((text) => ({ text, out: Index.plainSearchText(text) }));

const NOW = Date.UTC(2026, 8, 28);
const DAY = 86_400_000;
const pr = (number, title, repository = "acme/widgets") => ({
  number,
  title,
  references: [`${repository}#${number}`, `https://github.com/${repository}/pull/${number}`],
});
const subject = (id, title, more = {}) => ({ id, title, activityAt: NOW - DAY, ...more });
const subjects = [
  subject("a", "Clean up auth tokens"),
  subject("b", "Fix oauth redirect", { pinned: true }),
  subject("c", "Rotate auth token store", { settled: true, activityAt: NOW - 40 * DAY }),
  subject("d", "Upgrade dependencies", {
    branch: "deps/upgrade-2026",
    pullRequests: [pr(12, "Bump serde"), pr(123, null), pr(7, "Auth client rewrite")],
  }),
  subject("e", "Investigate flake", {
    issues: [{ displayKey: "ENG-42", scope: "ENG", url: "https://linear.app/acme/issue/ENG-42" }],
  }),
  subject("f", "Flaky test in CI", { projectTitle: "Talia Server", activityAt: NOW - 3 * DAY }),
  subject("g", "New thread", { environmentLabel: "Studio Mac", projectTitle: "Docs Site" }),
  subject("h", "auth", { activityAt: NOW - 100 * DAY }),
  subject("i", "Auth", { untouchedAutomated: true }),
  subject("j", "Alpha release notes", {
    opens: {
      openedAt: NOW - 2 * DAY,
      score: 3,
      scoredAt: NOW - DAY,
      picks: [{ query: "alp", at: NOW - DAY }, { query: "release", at: NOW - 30 * DAY }],
    },
  }),
  subject("k", "Alphabetize imports", {
    opens: { openedAt: NOW - 20 * DAY, score: 9, picks: [{ query: "alpha", at: NOW - 5 * DAY }] },
  }),
  subject("l", "getUserById crashes", { branch: "fix/get-user" }),
  subject("m", "日本語の検索テスト"),
  subject("n", "Réparer la fermeture", { branch: "réparer" }),
  subject("o", "Straße und Gasse", { projectTitle: "Café" }),
  subject("p", "Worktree cleanup", { branch: "t3code/a1b2c3d4" }),
  subject("q", "release the release", { activityAt: NOW - 14 * DAY }),
  subject("r", "Release train", { activityAt: null }),
  subject("s", "tokenizer for the lexer", { projectTitle: "Compiler" }),
  subject("t", "snake_case_names", { branch: "chore/snake_case" }),
  subject("u", "camelCaseNames in HTTPServer"),
  subject("v", "The auth of the app", { environmentLabel: "build box" }),
];

const scoreQueries = [
  "auth", "Auth", "oauth", "tok", "token", "auth tok", "auth token", "tokne", "tokesn",
  "atuh", "relaese", "release", "alp", "alph", "alpha", "#123", "123", "12", "pr 12", "pr #7",
  "pull request 123", "acme/widgets#12", "https://github.com/acme/widgets/pull/123",
  "https://github.com/acme/widgets/pull/12/files", "bump serde", "serde", "deps/upgrade",
  "upgrade 2026", "ENG-42", "eng 42", "https://linear.app/acme/issue/ENG-42", "talia",
  "talia serv", "server flaky", "studio", "studio mac", "docs new", "getuser", "get user",
  "user crash", "日本", "検索", "fermeture", "reparer", "strasse", "cafe", "a1b2c3d4",
  "t3code/a1b2c3d4", "worktree a1b2", "release train", "\"release the\"", "\"auth token\"",
  "the", "the auth", "lexer compiler", "snake", "camel names", "http server", "zzz", "au", "a",
];

const optionsList = [
  { typos: false, picks: true },
  { typos: true, picks: true },
  { typos: false, picks: false },
];

const flat = (match) =>
  match === null
    ? null
    : [
        match.score,
        match.quality,
        match.wholeWords,
        match.strong,
        match.pickedAt ?? null,
        match.pickedExactly ?? false,
        match.linked ?? false,
        match.settled ?? false,
        match.use,
      ];

const scores = scoreQueries.map((query) => {
  const normalized = Palette.foldSearchQuery(query);
  const ranked = Palette.rankSearchItems(subjects, (item, options) =>
    Palette.scoreThreadSearch(normalized, item, NOW, options),
  );
  return {
    query,
    matches: optionsList.map((options) =>
      subjects.map((item) => flat(Palette.scoreThreadSearch(normalized, item, NOW, options))),
    ),
    ranked: ranked.map(({ item }) => item.id),
  };
});

const messageSubjects = subjects.map((item) => ({ ...item, title: "" }));
const ranking = ["auth", "\"auth token\"", "release", "alp", "alpha", "zzz"].map((query) => {
  const hits = messageSubjects.flatMap((_, at) =>
    [0, 1].map((n) => ({
      at,
      source: (at + n) % 3 === 0 ? "assistant" : "user",
      quality: [1, 0.8, 1.25, 1][(at * 7 + n) % 4],
      hits: 1 + ((at * 5 + n) % 4),
      messageCreatedAt: n === 0 && at % 5 === 0 ? null : new Date(NOW - ((at * 3 + n) % 9) * DAY).toISOString(),
    })),
  );
  const ranked = Palette.rankMessageMatches(
    hits,
    (hit) => messageSubjects[hit.at],
    Palette.foldSearchQuery(query),
    NOW,
    { picks: true },
  );
  return { query, hits, order: ranked.map((hit) => hits.indexOf(hit)) };
});

write("palette.json", {
  now: NOW,
  queries: folded,
  texts,
  matches,
  snippets,
  webhooks,
  plain,
  subjects,
  scores,
  ranking,
});
cleanUp();
