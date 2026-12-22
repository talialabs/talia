// A message with context chips and quotes as the agent gets it
// (packages/shared/src/composerContextReferences.ts, assistantCitations.ts).
import { Schema, chance, contracts, many, pick, random, below, upstream } from "../harness.mjs";

const refs = await upstream("packages/shared/src/composerContextReferences.ts");
const citations = await upstream("packages/shared/src/assistantCitations.ts");

// A record upstream cannot decode is dropped, as from a stored message.
const decodeRecord = Schema.decodeUnknownOption(
  Schema.toCodecJson(contracts.ComposerContextRecord),
);
const decoded = (records) =>
  JSON.parse(JSON.stringify(records)).flatMap((record) => {
    const result = decodeRecord(record);
    return result._tag === "Some" ? [result.value] : [];
  });

// How often the random groups run. Raise it to hunt for differences.
const scale = Number(process.env.TALIA_FUZZ ?? 1);

export default function (group) {
  const project = (text, records = []) =>
    group.add(
      "project_composer_context_for_provider",
      null,
      { text, records },
      refs.projectComposerContextForProvider({ text, records: decoded(records) }),
    );
  const collect = (text) =>
    group.add(
      "collect_composer_context_references",
      null,
      { text },
      refs
        .collectComposerContextReferences(text)
        .map((r) => [r.kind, r.contextId, r.label, r.image, r.source, r.start]),
    );

  const link = (kind, id, label = kind, bang = kind === "image" ? "!" : "") =>
    `${bang}[${label}](t3-context://v1/${kind}/${id})`;
  const base = (kind, contextId, label = `the ${kind}`) => ({
    version: 1,
    contextId,
    label,
    kind,
  });
  const attachment = (kind, id, mimeType, name) => ({
    ...base(kind, id, name),
    attachmentId: `thread-1-${id}`,
    name,
    mimeType,
    sizeBytes: 12345,
  });
  const element = {
    pageUrl: "http://localhost:3000/a?b=1&c=<2>",
    pageTitle: "A page",
    tagName: "button",
    selector: "#save > span",
    htmlPreview: '  <button id="save">\n    Save</button>\n  ',
    componentName: "SaveButton",
    source: { functionName: "Save", fileName: "src/Save.tsx", lineNumber: 12, columnNumber: 3 },
    styles: "color: red;\nmargin: 0;",
  };
  const bare = {
    pageUrl: "http://localhost/",
    pageTitle: null,
    tagName: "div",
    selector: null,
    htmlPreview: "   ",
    componentName: "",
    source: null,
    styles: "",
  };
  const citation = {
    version: 1,
    environmentId: "env-1",
    threadId: "thread:9",
    messageId: "message:4",
    text: "Use the  queue,\n not the <lock> & \"wait\".",
    start: 4,
    end: 44,
    prefix: "You could ",
    suffix: " here.",
  };

  const every = [
    attachment("image", "img_png", "image/png", "shot.png"),
    attachment("image", "img_jpg", "image/jpeg", "photo.jpg"),
    attachment("image", "img_gif", "image/gif", "anim.gif"),
    attachment("image", "img_webp", "image/webp", "art.webp"),
    { ...attachment("image", "img_snap", "image/png", "window.png"), source: undefined },
    attachment("file", "file_1", "text/x-rust", "main.rs"),
    {
      ...base("terminal", "term_1"),
      terminalId: "t1",
      terminalLabel: "Terminal 1",
      lineStart: 7,
      lineEnd: 9,
      text: "$ cargo test\nrunning 3 tests\r\nok\nbeyond the range",
    },
    {
      ...base("terminal", "term_one"),
      terminalId: "t2",
      terminalLabel: "Build",
      lineStart: 0,
      lineEnd: 0,
      text: "",
    },
    {
      ...base("terminal", "term_short"),
      terminalId: "t2",
      terminalLabel: "Short",
      lineStart: 2,
      lineEnd: 40,
      text: "a\nb",
    },
    { ...base("element", "el_full"), ...element },
    { ...base("element", "el_bare"), ...bare },
    {
      ...base("element", "el_line"),
      ...bare,
      source: { functionName: null, fileName: "a.ts", lineNumber: null, columnNumber: 4 },
    },
    {
      ...base("preview-annotation", "note_full"),
      annotationId: "a1",
      pageUrl: "http://localhost:3000/",
      pageTitle: "  Home  ",
      comment: "  make it bigger\nand bold  ",
      targetSummary: "2 elements",
      styleChanges: ["font-size: 12px -> 16px", "font-weight: 700"],
      elements: [element, bare],
      elementIds: ["e1", "e2"],
      regionCount: 1,
      strokeCount: 2,
      screenshotContextId: "img_png",
    },
    {
      ...base("preview-annotation", "note_bare"),
      annotationId: "a2",
      pageUrl: "http://localhost:3000/x",
      pageTitle: "   ",
      comment: "  ",
      targetSummary: "",
      styleChanges: [],
    },
    {
      ...base("review-comment", "review_1"),
      sectionId: "s1",
      sectionTitle: "Working tree",
      filePath: "src/lib.rs",
      startIndex: 3,
      endIndex: 5,
      rangeLabel: "+3 to +5",
      text: "  rename this\n\nplease  ",
      diff: "@@ -1 +1 @@\n-old\n+new\n\n\n",
    },
    {
      ...base("review-comment", "review_2"),
      sectionId: "s2",
      sectionTitle: "",
      filePath: "a b.ts",
      startIndex: 0,
      endIndex: 0,
      rangeLabel: "",
      text: "",
      diff: "  \n ",
      fenceLanguage: "",
    },
    {
      ...base("review-comment", "review_3"),
      sectionId: "s3",
      sectionTitle: "PR",
      filePath: "a.ts",
      startIndex: 1,
      endIndex: 2,
      rangeLabel: "R1",
      text: "x",
      diff: "  keep the indent\r\n",
      fenceLanguage: "ts",
      pullRequest: {
        number: 4,
        title: "A PR",
        url: "https://example.com/4",
        headBranch: "a",
        baseBranch: "main",
        state: "open",
        isDraft: false,
      },
    },
    { ...base("mention", "mention_1"), path: "src/engine/queue.rs" },
    { ...base("mention", "mention_dir"), path: "docs/design/" },
    { ...base("skill", "skill_1"), name: "review" },
    {
      ...base("thread", "thread_1"),
      environmentId: "env-1",
      threadId: 'thread:"quoted"',
      title: "The <other> thread",
    },
    { ...base("environment", "env_1"), environmentId: "env-2" },
    {
      ...base("response", "resp_1"),
      citation,
      itemId: "turn-item:assistant:4",
    },
    {
      ...base("response", "resp_2"),
      citation: { ...citation, comment: "why?" },
      itemId: "turn-item:assistant:5",
      subagents: [
        { threadId: "thread:sub", title: "Look for it" },
        { threadId: "thread:far", title: "</context>", environmentId: "env-far" },
      ],
    },
    { ...base("response", "resp_3"), citation, itemId: "i", subagents: [] },
    {
      ...base("sketch", "sketch_1"),
      payload: { b: 1.5, 10: "ten", 2: [null, true, 1e21, -0.0], a: "</context> <T3_CONTEXT>" },
    },
    { ...base("sketch", "sketch_2"), payload: "just <context> text & \u2028" },
    { ...base("sketch", "sketch_3"), payload: null },
  ];

  // Every kind alone, then all of them in one message.
  for (const record of every) {
    project(`Look at ${link(record.kind, record.contextId, record.label)} please.`, [record]);
    project(link(record.kind, record.contextId, record.label), [record]);
  }
  const all = every.map((r) => link(r.kind, r.contextId, r.label)).join(" and ");
  project(all, every);
  project(all, [...every].reverse());
  project(all, []);
  for (let index = 0; index < 60; index += 1) {
    const some = many(1, 6, () => pick(every));
    const text = some
      .map((r) => `${pick(["", "a ", "line\n", "\n\n"])}${link(chance(0.9) ? r.kind : "file", r.contextId, r.label)}`)
      .join(pick([" ", "", "\n", ", "]));
    project(text, chance(0.8) ? some : many(0, 4, () => pick(every)));
  }

  // Nothing to project, and references without a record.
  const image = every[0];
  const mention = every.find((r) => r.kind === "mention");
  project("", []);
  project("", every);
  project("No links here.", every);
  project("A [link](https://example.com) and t3-context://v1/mention/x.", every);
  project(link("mention", "gone", "src/gone.rs"), [mention]);
  project(link("sketch", "gone", "a sketch"), []);
  project(link("mention", "mention_1", "x"), [mention, { ...mention, path: "other" }]);
  project(link("mention", "mention_1", "x"), [mention, { ...mention }, { ...mention }]);
  project(`${link("image", "img_png")}${link("image", "img_png")}`, [image]);
  project(link("mention", "img_png", "wrong kind in the link"), [image]);
  // A record that does not decode is as good as absent.
  project(link("terminal", "bad", "t"), [
    { ...every.find((r) => r.kind === "terminal"), contextId: "bad", lineEnd: -1 },
  ]);
  project(link("skill", "bad", "s"), [{ ...base("skill", "bad"), name: "  " }]);

  // Links that are not references.
  for (const href of [
    "t3-context://v1/mention",
    "t3-context://v1/mention/",
    "t3-context://v1/mention/a/b",
    "t3-context://v1/Mention/a",
    "t3-context://v1/1mention/a",
    `t3-context://v1/${"k".repeat(40)}/a`,
    `t3-context://v1/${"k".repeat(41)}/a`,
    `t3-context://v1/mention/${"a".repeat(128)}`,
    `t3-context://v1/mention/${"a".repeat(129)}`,
    `t3-context://v1/mention/${"a".repeat(192)}`,
    "t3-context://v1/mention/A_b-9",
    "t3-context://v1/mention/a.b",
    "t3-context://v1/mention/a%20",
    "t3-context://v1/mention/a b",
    "t3-context://v2/mention/a",
    "t3-context://v1/mention/a(b",
    "t3-context://v1/[x](t3-context://v1/mention/a",
  ]) {
    project(`see [x](${href}) here`, [mention]);
    collect(`see [x](${href}) here`);
  }
  for (const label of [
    "",
    " ",
    "a  b",
    "a\rb",
    "a\tb\u00a0c\ufeff",
    "back\\slash",
    "semi;colon ]",
    "</context>",
    "<t3_context>",
    "<contextual>",
    "é".repeat(200),
    "é".repeat(201),
    "a".repeat(512),
    "a".repeat(513),
    "😀".repeat(256),
    "😀".repeat(257),
    "[nested]",
    "new\nline",
  ]) {
    project(`[${label}](t3-context://v1/mention/mention_1)`, [mention]);
    collect(`![${label}](t3-context://v1/image/img_png)`);
  }

  // Code: a link in a closed fence is an example, and so is an unbound one in
  // inline code.
  const bound = link("mention", "mention_1", "q");
  const unbound = link("mention", "nobody", "n");
  for (const wrap of [
    (x) => `\`${x}\``,
    (x) => `\`\`a ${x} b\`\``,
    (x) => `\`a ${x}`,
    (x) => `\`\`\`\n${x}\n\`\`\``,
    (x) => `\`\`\`\n${x}`,
    (x) => `\`\`\`\n${x}\n\`\``,
    (x) => `\`\`\`ts\n${x}\n\`\`\`\nafter ${x}`,
    (x) => `~~~\n${x}\n~~~~`,
    (x) => `~~~\n${x}\n\`\`\``,
    (x) => `  \`\`\`\n  ${x}\n  \`\`\``,
    (x) => `    \`\`\`\n    ${x}\n    \`\`\``,
    (x) => `> \`\`\`\n> ${x}\n> \`\`\`\n${x}`,
    (x) => `> \`\`\`\n> ${x}\n${x}`,
    (x) => `- \`\`\`\n  ${x}\n  \`\`\`\n${x}`,
    (x) => `- \`\`\`\n  ${x}\n\`\`\`\n${x}\n\`\`\``,
    (x) => `1. item\n\n   \`\`\`\n   ${x}\n   \`\`\`\n2. ${x}`,
    (x) => `\ufeff\`\`\`\n${x}\n\`\`\``,
    (x) => `\ufeff\`${x}\``,
    (x) => `\`\`\`\r\n${x}\r\n\`\`\`\r\n${x}`,
    (x) => `\`\`\`\r${x}\r\`\`\`\r${x}`,
    (x) => `${x}\n\n\`\`\`\ncode\n\`\`\``,
    (x) => `<div>\n\`\`\`\n${x}\n\`\`\`\n</div>`,
    (x) => `<!--\n\`\`\`\n-->\n${x}\n\`\`\``,
    (x) => `\`\`\`\n\n\`\`\`\n${x}`,
    (x) => `\`\`\`\`\n\`\`\`\n${x}\n\`\`\`\`\n${x}`,
    (x) => `\`\`\` a\`b\n${x}\n\`\`\``,
    (x) => `\t\`\`\`\n${x}\n\t\`\`\``,
    (x) => `text\n\`\`\`\n${x}\n\`\`\`   \nmore \`x\` ${x}`,
    (x) => `[a \`](x) ${x} \``,
    (x) => `<a href="\`">${x}\``,
    (x) => `\\\`${x}\``,
  ]) {
    for (const inner of [bound, unbound, `${bound} ${unbound}`]) {
      project(wrap(inner), [mention]);
      collect(wrap(inner));
    }
  }

  // Code spans in an image's description are not code to upstream's parser.
  project(`![\`${unbound}\`](u) then \`${unbound}\``, []);
  project(`[\`${unbound}\`](u) ![a \`${unbound}\`][r]\n\n[r]: u`, []);

  // Random Markdown around links. (Tabs mixed with block quote markers are
  // where the two parsers part; few such inputs are drawn.)
  const pieces = [
    "```", "```", "~~~", "````", "`", "`", "``", " ", "  ", "    ", "\t", "\n", "\n", "\n",
    "\r\n", "\r", "> ", ">", "- ", "* ", "1. ", "text", "ts", "#", "<div>", "</div>", "<!--",
    "-->", "[x]: y", "<", ">", "\"", "'", "![a ", "](u)", "http://a.b", "<a@b.c>", "***", "===", "+ ", "2) ", "<span title='", "'>", "\\", "[", "]", "(", ")", "![", "**", "_", "|", "\ufeff",
    bound, bound, unbound, unbound, link("image", "img_png", "i"),
  ];
  for (let index = 0; index < 700 * scale; index += 1) {
    const text = many(1, 14, () => pick(pieces)).join("");
    if (!text.includes("](t3-context:")) continue;
    project(text, chance(0.5) ? [mention, image] : [mention]);
  }
  // The same, line by line, so that fences and containers meet more often.
  const prefixes = ["", "", "", " ", "   ", "    ", "> ", ">", "- ", "  ", "1. ", "   > ", "> - ", "\t"];
  const contents = ["```", "```", "````", "~~~", "``` ts", "`", "", "text", bound, unbound, `a \`${unbound}`, "<div>", "- x", "***", "[x]: y"];
  for (let index = 0; index < 700 * scale; index += 1) {
    const text = many(2, 9, () => `${pick(prefixes)}${chance(0.3) ? pick(prefixes) : ""}${pick(contents)}`).join(
      pick(["\n", "\n", "\n", "\r\n"]),
    );
    if (!text.includes("](t3-context:")) continue;
    project(text, [mention]);
  }

  // Quotes of earlier answers.
  const quote = (patch = {}) => citations.serializeAssistantCitation({ ...citation, ...patch });
  const expand = (text) => {
    group.add(
      "expand_assistant_citations_for_provider",
      null,
      { text },
      citations.expandAssistantCitationsForProvider(text),
    );
  };
  const plain = quote();
  const commented = quote({ comment: "Why not <both> & more?" });
  expand("nothing quoted");
  expand(plain);
  expand(`About ${plain} and ${commented}: and ${plain} again.`);
  expand(`${commented}${commented}`);
  expand(quote({ comment: "" }));
  expand(quote({ text: "  padded  ", prefix: "", suffix: "" }));
  expand(quote({ environmentId: "a b/c?d#e", threadId: "..", messageId: "ü😀" }));
  project(`${plain} and ${link("mention", "mention_1", "q")}`, [mention]);
  project(`\`${unbound}\` ${commented}`, []);
  project(`\`\`\`\n${plain}\n\`\`\``, []);
  project(quote({ text: "[x](t3-context://v1/mention/mention_1)" }), [mention]);
  const good = plain.slice("[Assistant quote](".length, -1);
  const [address, query] = good.split("?");
  for (const href of [
    good,
    `${good}&extra=1`,
    `${good}&text=again`,
    `${good}&comment=a&comment=b`,
    `${good}#`,
    `${good}#part`,
    `${good}\u0001`,
    `${good}&`,
    `${good}&&`,
    `${address}/more?${query}`,
    `${address.slice(0, address.lastIndexOf("/"))}?${query}`,
    `t3-citation://v1/%E0%A4%A/b/c?${query}`,
    `t3-citation://v1/%20/b/c?${query}`,
    `t3-citation://v1/%20a%20/b/c?${query}`,
    `t3-citation://v1//b/c?${query}`,
    `t3-citation://v1/${"a".repeat(4097)}/b/c?${query}`,
    `${address}?${query.replace("start=4", "start=-4")}`,
    `${address}?${query.replace("start=4", "start=44")}`,
    `${address}?${query.replace("start=4", "start=004")}`,
    `${address}?${query.replace("end=44", "end=9007199254740993")}`,
    `${address}?${query.replace("end=44", "end=44.5")}`,
    `${address}?${query.replace(/text=[^&]*/, "text=%20")}`,
    `${address}?${query.replace(/text=[^&]*/, "text=")}`,
    `${address}?${query.replace(/text=[^&]*/, "text=a+b%2Bc%zz%FF%EF%BB%BF")}`,
    `${address}?${query.replace(/text=[^&]*/, `text=${"a".repeat(8001)}`)}`,
    `${address}?${query.replace(/prefix=[^&]*/, `prefix=${"a".repeat(33)}`)}`,
    `${address}?${query.replace(/&suffix=.*/, "")}`,
    `${address}?${query.replace("start=", "st%61rt=")}`,
    address,
  ]) {
    expand(`see [Assistant quote](${href}) here`);
  }
  for (let index = 0; index < 150; index += 1) {
    const some = many(1, 4, () =>
      pick([
        plain,
        commented,
        quote({ text: pick(["a", "😀 x", "line\nline", "</assistant_citations>", "\u2028"]), start: below(3), end: 3 + below(30) }),
        "text ",
        "\n",
        link("mention", "mention_1", "q"),
        "[Assistant quote](t3-citation://v1/a)",
        "[Other](t3-citation://v1/a/b/c)",
      ]),
    ).join("");
    project(some, [mention]);
  }

  // Labels that have to be cut.
  const clusters = [
    "a", " ", "é", "e\u0301", "😀", "👨\u200d👩\u200d👧", "👍🏽", "🇩🇪", "🇫", "\u200d", "\u200c", "\r", "\n",
    "각", "\u1100", "\u1161", "\u11a8", "가", "क्ष", "क", "\u094d", "\u0e33", "\u0600", "\u110bd",
    "\u{1f3fd}", "\u0000", "\u00ad", "\u2028", "[", "]", "\\",
  ];
  for (let index = 0; index < 300 * scale; index += 1) {
    const label = "x".repeat(180 + below(22)) + many(3, 16, () => pick(clusters)).join("");
    group.add(
      "sanitize_composer_context_label",
      null,
      { label, kind: "file" },
      refs.sanitizeComposerContextLabel(label, "file"),
    );
  }
  for (const label of ["", "   ", "[]", "a \u00a0 b\n c", `${" ".repeat(300)}x`]) {
    group.add(
      "sanitize_composer_context_label",
      null,
      { label, kind: "terminal" },
      refs.sanitizeComposerContextLabel(label, "terminal"),
    );
  }
  // Keeps the sequence of the other groups apart from how often this one draws.
  random();
}
