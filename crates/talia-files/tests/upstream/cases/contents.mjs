// `projects.searchContents` over trees/grep.json.

const asked = (query, switches = "", { limit = 100, cwd = "<root>/grep" } = {}) => [
  `${JSON.stringify(query)}${switches ? ` ${switches}` : ""}${limit === 100 ? "" : ` limit ${limit}`}${
    cwd === "<root>/grep" ? "" : ` in ${cwd}`
  }`,
  {
    cwd,
    query,
    limit,
    caseSensitive: switches.includes("case"),
    wholeWord: switches.includes("word"),
    useRegex: switches.includes("regex"),
  },
];

/** Every switch over one query. */
const every = (query) =>
  ["", "case", "word", "case word", "regex", "case regex", "word regex", "case word regex"].map(
    (switches) => asked(query, switches),
  );

const WORDS = "<root>/words";

export const contentsCases = [
  ...every("foo"),
  ...every("Foo"),
  ...every("needle"),
  ...every("word"),
  ...[
    "foo bar", "foo ", " foo", "  ", "a.b", "(", "[0]", "$x", "\\d", "(y) * z?", "foo(bar)",
    "foo-bar", "\t", "'CAFÉ", "nothing-has-this",
  ].flatMap((query) => [asked(query), asked(query, "word")]),
  // Letters whose case git and the engine could fold differently.
  ...[
    "café", "CAFÉ", "naïve", "σίγμα", "ΣΊΓΜΑ", "σ", "istanbul", "İstanbul", "straße", "STRAẞE",
    "ǆ", "k", "é", "αfoo", "🎉",
  ].flatMap((query) => [asked(query), asked(query, "case"), asked(query, "word")]),
  // What the engine reads as filters.
  ...[
    "*.ts needle", "needle *.ts", "src/ needle", "!test needle", "*.ts", "src/", "!test", "*.{ts,md} needle",
    "\\*.ts needle", "needle.ts needle", "src/needle.ts", "git:modified needle", "needle !*.ts",
  ].flatMap((query) => [asked(query), asked(query, "word")]),
  // Regexes. Greek runs, not single letters: newer PCRE2 counts a combining
  // accent as Greek, so git on another machine finds more.
  ...[
    "fo+", "^foo", "foo$", "^foo$", "^\\s*foo", "\\bfoo\\b", "\\bfoo", "foo\\b", "\\b\\b", "\\b",
    "f.o", "foo|bar", "(?i)FOO", "(?-i)Foo", "[A-Z_]{3,}", "\\d+(?=USD)", "foo(?!bar)", "(?<=foo)bar",
    "(foo)\\1", "(", "foo(", "[", "*", "+a", "x{", "foo\\n", "foo\\nbar", "foo\\r", "\\r$", "\\s+$",
    "^$", "x*", "bar|", "\\w+é", "\\p{Greek}{2,}", ".", "a{2,1}", "\\bfoo\\b|\\bbar\\b", " foo ", "need le",
    "(*UCP)\\bfoo\\b",
  ].flatMap((query) => [asked(query, "regex"), asked(query, "word regex")]),
  asked("FOO\\b", "case regex"),
  asked("\\bFoo\\b", "case word regex"),
  asked("fOO(", "case word regex"),
  // Long lines.
  ...["needle", "straddles", "needle$", "wordword", "word", "sword", "x needle"].flatMap((query) =>
    ["", "word", "regex", "word regex"].map((switches) =>
      asked(`long/ ${query}`, switches),
    ),
  ),
  ...["needle", "word"].flatMap((query) =>
    ["", "word", "regex"].map((switches) => asked(query, switches, { cwd: "<root>/grep/long" })),
  ),
  // Caps and pages.
  ...["", "word", "regex", "word regex"].flatMap((switches) => [
    asked("capped", switches, { limit: 500 }),
    asked("capped", switches, { limit: 100 }),
    asked("capped", switches, { limit: 7 }),
    asked("spread", switches, { limit: 500 }),
    asked("spread", switches, { limit: 60 }),
    asked("spread", switches, { limit: 59 }),
    asked("spread", switches, { limit: 1 }),
  ]),
  // A plain folder, which git cannot search.
  ...["needle", "foo", "café"].flatMap((query) =>
    ["", "word", "regex", "case"].map((switches) => asked(query, switches, { cwd: WORDS })),
  ),
  asked("foo(", "regex", { cwd: WORDS }),
  // A folder of a repository.
  ...["", "word", "regex"].map((switches) => asked("needle", switches, { cwd: "<root>/grep/src" })),
  asked("needle", "", { cwd: "<root>/nowhere" }),
  asked("needle", "", { cwd: "<root>/grep/src/needle.ts" }),
];
