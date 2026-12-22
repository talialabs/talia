// The state folders and changes record-keybindings.mjs runs upstream on. A
// case is the files before the start and then steps:
//   {method, payload}  a call of server.upsertKeybinding/removeKeybinding
//   {write: text}      keybindings.json changed beside the server (null: removed)

const CONFIG = "keybindings.json";
const MIGRATIONS = "keybindings-migrations";

const file = (entries) => ({ [CONFIG]: `${JSON.stringify(entries, null, 2)}\n` });
const rule = (key, command, when) =>
  when === undefined ? { key, command } : { key, command, when };
const scripts = (count) =>
  Array.from({ length: count }, (_, index) => rule(`ctrl+alt+f${index}`, `script.s${index}.run`));
const upsert = (payload) => ({ method: "server.upsertKeybinding", payload });
const remove = (payload) => ({ method: "server.removeKeybinding", payload });
const write = (entries) => ({
  write: typeof entries === "string" || entries === null ? entries : JSON.stringify(entries),
});

/** `defaults` is DEFAULT_KEYBINDINGS, `digest` the one a client would send. */
export const cases = ({ defaults, digest }) => {
  const fromDefaults = (command, key) =>
    defaults.find((entry) => entry.command === command && entry.key === key);
  const compact = { overridesOnly: true, keybindingsDefaultsDigest: digest };
  const formerThreads = [
    rule("ctrl+tab", "thread.recent.next", "isDesktop"),
    rule("Ctrl+Shift+Tab", "thread.recent.previous", " isDesktop "),
  ];
  const formerSends = [
    fromDefaults("composer.sendBackground", "mod+alt+enter"),
    fromDefaults("thread.steerQueuedMessage", "mod+shift+enter"),
  ];
  const formerPeriods = [
    rule("mod+shift+3", "usage.period.month", "usagePageOpen"),
    rule("mod+shift+4", "usage.period.quarter", "usagePageOpen"),
  ];
  const refused = (command, key) => ({ ...fromDefaults(command, key), when: "false" });
  // Leaves sidebar.toggle and thread.next without a rule of their own.
  const takenKeys = [
    rule("mod+b", "script.build.run"),
    rule("mod+shift+]", "script.a.run"),
    rule("ctrl+tab", "script.b.run", "isDesktop"),
  ];
  const lenient = `\uFEFF// my shortcuts
[
  { "key": "mod+shift+y", "command": "terminal.toggle", "note": "keep me", "9": 1.0, },
  /* the next one is from a newer build */
  { "key": "mod+shift+u", "command": "chat.find", "when": "terminalFocus||!(a && b)" },
]
`;

  return [
    { name: "empty-array", files: file([]) },
    {
      name: "own-and-conflicting",
      files: file([
        rule("mod+shift+y", "terminal.toggle"),
        rule("mod+b", "script.build.run"),
        rule("MOD + f", "chat.new", "!terminalFocus&&!previewFocus"),
        rule("mod++", "script.plus.run"),
        rule("mod+space", "script.space.run"),
      ]),
    },
    { name: "comments-and-unknown-fields", files: { [CONFIG]: lenient } },
    {
      name: "invalid-entries",
      files: file([
        1,
        "x",
        null,
        [],
        {},
        rule("", "chat.new"),
        { key: "mod+a" },
        rule("mod+a", "nope"),
        rule("mod+a", "script.UPPER.run"),
        rule("mod+++a", "chat.new"),
        rule("mod+a", "chat.new", "a &&"),
        rule("mod+a", "chat.new", "(a"),
        rule("mod+a", "chat.new", ""),
        { key: 5, command: "chat.new" },
        rule("k".repeat(65), "chat.new"),
        rule("  mod+Esc  ", "chat.new"),
        rule("shift+a+b", "chat.new"),
      ]),
    },
    { name: "not-an-array", files: { [CONFIG]: "{}" } },
    { name: "not-json", files: { [CONFIG]: "nonsense" } },
    { name: "empty-file", files: { [CONFIG]: "" } },
    { name: "former-thread-keys", files: file(formerThreads) },
    { name: "former-send-keys", files: file(formerSends) },
    { name: "former-period-keys", files: file(formerPeriods) },
    {
      name: "refused-late-defaults",
      files: file([
        ...formerSends,
        refused("composer.sendBackground", "mod+enter"),
        ...formerPeriods,
        refused("usage.period.month", "mod+alt+3"),
      ]),
    },
    {
      name: "late-already-recorded",
      files: {
        ...file([...formerThreads, ...formerSends, ...formerPeriods]),
        [MIGRATIONS]: [
          "thread.next:ctrl+tab",
          "thread.previous:ctrl+shift+tab",
          "composer.sendBackground:mod+enter",
          "thread.steerQueuedMessage:ctrl+enter",
          "usage.period.month:mod+alt+3",
          "usage.period.quarter:mod+alt+4",
          "",
        ].join("\n"),
      },
    },
    {
      name: "room-for-few",
      files: file([...scripts(250), ...formerPeriods]),
    },
    { name: "no-room", files: file([...scripts(254), ...formerPeriods]) },
    { name: "too-many", files: file(scripts(300)) },
    {
      name: "upserts",
      files: {},
      steps: [
        upsert(rule("mod+shift+y", "terminal.toggle")),
        upsert(rule("mod+shift+y", "terminal.toggle")),
        upsert({
          ...rule("cmd+shift+k", "terminal.toggle"),
          replace: rule("Mod+Shift+Y", "terminal.toggle"),
        }),
        upsert(rule("  mod+9  ", "script.lint.run", " a&&b ")),
        upsert({
          ...rule("mod+8", "script.lint.run", "c"),
          replace: rule("mod+9", "script.lint.run", "(a && b)"),
          ...compact,
        }),
        upsert(rule("mod+++a", "chat.new")),
        upsert(rule("mod+b", "chat.new")),
        upsert({ ...rule("mod+alt+b", "chat.new"), ...compact }),
        upsert({ ...rule("mod+alt+n", "chat.new"), overridesOnly: true }),
        upsert({
          ...rule("mod+alt+m", "chat.new"),
          overridesOnly: true,
          keybindingsDefaultsDigest: "0000000000000000",
        }),
        upsert(rule("mod+a", "nope")),
        upsert({ key: "mod+a" }),
        remove(rule("mod+alt+m", "chat.new")),
        remove({ ...rule("cmd+shift+k", "terminal.toggle"), ...compact }),
        remove(rule("mod+nothing", "chat.new")),
      ],
    },
    {
      name: "upsert-keeps-the-other-defaults",
      files: file(takenKeys),
      steps: [
        upsert(rule("mod+shift+b", "sidebar.toggle")),
        upsert({
          ...rule("ctrl+shift+n", "thread.next"),
          replace: rule("ctrl+tab", "thread.next", "isDesktop"),
        }),
      ],
    },
    {
      name: "upsert-of-a-default-itself",
      files: file(takenKeys),
      steps: [upsert({ ...rule("ctrl+tab", "thread.next", "isDesktop"), ...compact })],
    },
    {
      name: "upsert-without-room",
      files: {},
      steps: [
        write(scripts(255)),
        upsert(rule("mod+shift+b", "sidebar.toggle")),
        upsert(rule("mod+shift+b", "script.new.run")),
        write(scripts(256)),
        upsert(rule("mod+shift+b", "script.s3.run")),
      ],
    },
    {
      name: "compact-answers-that-cannot-be",
      files: file([...defaults].reverse()),
      steps: [upsert({ ...rule("mod+shift+y", "terminal.toggle"), ...compact })],
    },
    {
      name: "edits-beside-the-server",
      files: {},
      steps: [
        write([rule("mod+shift+y", "terminal.toggle")]),
        write(' [ { "key": "mod+shift+y", "command": "terminal.toggle" } ] // the same\n'),
        write("nonsense"),
        upsert(rule("mod+k", "chat.new")),
        remove(rule("mod+k", "chat.new")),
        write("{}"),
        upsert(rule("mod+k", "chat.new")),
        write([rule("", "chat.new"), rule("mod+a", "chat.new")]),
        upsert(rule("mod+k", "chat.new")),
        write(null),
        remove(rule("mod+k", "chat.new")),
      ],
    },
  ];
};
