// The invented data of the comparison: projects, threads and what the scripted agent does in each.
// Both the maker of the data (data.mjs) and the agent itself (claude.mjs) read it.

/** The moment at which every picture is taken. */
export const NOW = Date.UTC(2031, 2, 14, 10, 0, 0);
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

export const PROJECTS = [
  { id: "lighthouse", title: "Lighthouse", branch: "feat/fog-signal" },
  { id: "harbour-map", title: "Harbour map", branch: "main" },
  { id: "keeper-log", title: "Keeper log", branch: "main" },
];

const FIXED = `The signal waited for **two** readings below the limit, one minute apart, so it started a minute late. It now starts with the first reading and stops only after two clear ones:

\`\`\`rust
fn next(self, metres: u32) -> Signal {
    match (self, metres < LIMIT) {
        (_, true) => Signal::Sounding { clear: 0 },
        (Signal::Sounding { clear: 0 }, false) => Signal::Sounding { clear: 1 },
        _ => Signal::Silent,
    }
}
\`\`\`

What changed:

- \`signal.rs\` starts at once and keeps sounding through a short gap in the fog.
- The test \`fog_that_flickers\` now covers a gap of one reading.

| Reading | Before | Now |
| --- | --- | --- |
| 180 m | silent | sounding |
| 175 m | sounding | sounding |
| 900 m | silent | sounding |
| 950 m | silent | silent |

All 14 tests pass. The [manual](https://example.com/fog) asks for a start within 30 seconds, which this now meets.`;

/** One thread more where `LOOKS_MEDIA` is set (scripts/mac-run): a video and a sound, which data.mjs puts into its project. */
export const MEDIA = {
  id: "media",
  project: "lighthouse",
  title: "Show the run of the lamp",
  at: 81 * HOUR,
  prompt: "Show me one turn of the lamp, and let me hear the horn.",
  until: "completed",
  after: ["visit"],
  steps: [{ say: "One turn of the lamp:\n\n![The run](media/run.mp4)\n\nAnd the horn:\n\n![The horn](media/horn.mp3)" }],
};

/** And one with an app of an MCP server (board.html). */
export const BOARD = {
  id: "board",
  project: "lighthouse",
  title: "Show the harbour board",
  at: 82 * HOUR,
  prompt: "Show me the harbour board.",
  until: "completed",
  after: ["visit"],
  steps: [{ tool: { name: "mcp__board__show", input: { port: "north" } }, result: "The board." }, { say: "Here is the board." }],
};

const bash = (command, description) => ({ name: "Bash", input: { command, description } });

/**
 * In the order they are made: the oldest first. `at` is how long before `NOW` the thread is made,
 * well away from a whole minute or hour, so that the seconds a run takes move no age in the sidebar.
 * `after` is what the harness does once the turn is over (or waits): `visit` reads it, so that the
 * sidebar shows no "Completed" or "Failed" for a thread a scene opens; `settle` puts it away.
 */
export const THREADS = [
  {
    id: "keeper",
    project: "keeper-log",
    title: "First sketch of the keeper's log",
    at: 80 * HOUR,
    prompt: "Draft a page for the keeper's log: date, wind, visibility, lamp.",
    until: "completed",
    after: ["settle"],
    steps: [{ say: "Here is a page with those four columns. The date comes first so that a day is found quickly." }],
  },
  {
    id: "names",
    project: "harbour-map",
    title: "Name the harbour lights",
    at: 26 * HOUR,
    prompt: "Give each of the five harbour lights a short name.",
    until: "completed",
    after: ["settle"],
    steps: [{ say: "North Mole, South Mole, Quay Steps, Old Crane and Ferry Point." }],
  },
  {
    id: "weather",
    project: "lighthouse",
    title: "Update the weather client",
    at: 5 * HOUR + 30 * MINUTE,
    prompt: "Move the weather client to the new forecast service.",
    until: "failed",
    after: [],
    steps: [{ say: "I'll start with the client that reads the forecast." }, { fail: "The forecast service did not answer." }],
  },
  {
    id: "tide-log",
    project: "harbour-map",
    title: "Import last year's tide log",
    at: 2 * HOUR + 30 * MINUTE,
    prompt: "Import last year's tide log into the chart's database.",
    until: "failed",
    after: ["visit"],
    steps: [
      { say: "I'll read the log first and check its columns." },
      { tool: bash("python3 tools/import.py tides-2030.csv", "Import the tide log"), result: "ValueError: line 4182: not a height: 'n/a'", error: true },
      { fail: "API Error: 529 Overloaded. The service is busy; try again in a moment." },
    ],
  },
  {
    id: "lamp",
    project: "lighthouse",
    title: "Lamp schedule for the winter",
    at: 55 * MINUTE + 40_000,
    prompt: "When should the lamp come on in December?",
    until: "completed",
    after: [],
    steps: [{ say: "At 15:40 in the first week, moving to 15:30 around the shortest day." }],
  },
  {
    id: "tides",
    project: "harbour-map",
    title: "May I delete the old tide tables?",
    at: 12 * MINUTE + 40_000,
    prompt: "Clean up the data folder. Old tide tables can go if nothing reads them.",
    until: "approval",
    mode: "approval-required",
    after: ["visit"],
    steps: [
      { say: "Nothing reads the tables from 2019. May I remove them?" },
      { ask: bash("rm -r data/tides-2019", "Remove the unused tide tables") },
    ],
  },
  {
    id: "buoys",
    project: "harbour-map",
    title: "Draw the buoys from the new chart",
    at: 4 * MINUTE + 40_000,
    prompt: "Draw the buoys from the new chart, red to port.",
    until: "running",
    after: ["visit"],
    steps: [
      { say: "I'll read the new chart and draw each buoy where it says." },
      { tool: { name: "Read", input: { file_path: "data/chart.json" } }, result: "{ \"buoys\": 14 }" },
      { tool: { name: "Grep", input: { pattern: "drawBuoy", path: "src" } }, result: "src/draw.ts:12: export function drawBuoy" },
      { hold: true },
    ],
  },
  {
    id: "fog",
    project: "lighthouse",
    title: "Fog signal starts too late",
    at: 3 * MINUTE + 50_000,
    prompt: "The fog signal starts a minute too late when the fog comes in quickly. Can you find out why, and fix it?",
    until: "completed",
    after: ["visit"],
    steps: [
      { say: "I'll look at how the signal decides when to start." },
      { think: "Two readings are needed before it starts. They come once a minute." },
      { tool: { name: "TodoWrite", input: { todos: [
        { content: "Find why it starts late", status: "completed", activeForm: "Finding why it starts late" },
        { content: "Start at the first reading", status: "completed", activeForm: "Starting at the first reading" },
      ] } }, result: "Todos have been modified successfully" },
      { wait: 14 },
      { tool: { name: "Grep", input: { pattern: "LIMIT|Sounding", path: "src" } }, result: "src/signal.rs:7: const LIMIT: u32 = 1000;\nsrc/signal.rs:41: Signal::Sounding { clear }" },
      { tool: { name: "Read", input: { file_path: "src/signal.rs" } }, result: "fn next(self, metres: u32) -> Signal {\n    if self.low_readings >= 2 {" },
      { tool: { name: "Edit", input: { file_path: "src/signal.rs", old_string: "if self.low_readings >= 2 {", new_string: "if metres < LIMIT {" } }, result: "The file src/signal.rs has been updated." },
      { wait: 21 },
      { tool: bash("cargo test signal", "Run the signal tests"), result: "thread 'fog_that_flickers' panicked at tests/signal.rs:41:\nassertion `left == right` failed\n  left: Silent\n right: Sounding { clear: 1 }", error: true },
      { say: "One test expects a gap in the fog to keep the signal on. I'll keep that." },
      { wait: 34 },
      { tool: bash("cargo test", "Run all tests"), result: "running 14 tests\ntest result: ok. 14 passed; 0 failed; finished in 0.21s" },
      { wait: 14 },
      { say: FIXED },
    ],
  },
];
