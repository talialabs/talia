// Writes tests/fixtures/limits.json: what upstream reads of OpenCode Go's usage
// limits from a made-up home folder and a made-up usage address. No key here is
// real, and nothing leaves the machine.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Layer = await bare("effect/Layer");
const HttpClient = await bare("effect/http/HttpClient");
const HttpClientResponse = await bare("effect/http/HttpClientResponse");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const { readOpenCodeGoUsageLimits } = await load(
  "packages/provider-opencode/src/server/usageLimits.ts",
);

const api = (key) => JSON.stringify({ "opencode-go": { type: "api", key } });
const stored = (key, metadata) =>
  JSON.stringify({ type: "key", key, ...(metadata === undefined ? {} : { metadata }) });
const row = (id, integration, value, active = 1, created = 1) => ({
  id,
  integration,
  value,
  active,
  created,
});
const window = (percent, resetsAt = "2026-02-03T04:05:06.000Z") => ({ percent, resetsAt });
const usage = (rolling = window(1), weekly = window(2), monthly = window(3)) =>
  JSON.stringify({ usage: { rolling, weekly, monthly } });
const ok = { status: 200, body: usage() };
const status = (code) => ({ status: code, body: "{}" });
const auth = ".local/share/opencode/auth.json";
const db = ".local/share/opencode/opencode.db";
const filed = (key) => ({ [auth]: api(key) });

const cases = [
  { name: "nothing on the machine" },
  { name: "a key in auth.json", files: filed("file-key"), responses: { "file-key": ok } },
  {
    name: "a sign-in of another kind leaves the key of the environment",
    files: { [auth]: JSON.stringify({ "opencode-go": { type: "oauth", access: "a" } }) },
    env: { OPENCODE_API_KEY: " env-key " },
    responses: { "env-key": ok },
  },
  {
    name: "the key of the file goes over the one of the environment",
    files: filed("file-key"),
    env: { OPENCODE_API_KEY: "env-key" },
    responses: { "file-key": ok },
  },
  {
    name: "a blank key in the file is no key",
    files: filed("  "),
    env: { OPENCODE_API_KEY: "env-key" },
  },
  {
    name: "auth.json with a byte order mark",
    files: { [auth]: `\uFEFF${api("file-key")}` },
    responses: { "file-key": ok },
  },
  { name: "inline auth with a byte order mark", env: { OPENCODE_AUTH_CONTENT: `\uFEFF${api("k")}` } },
  { name: "auth.json is not JSON", files: { [auth]: "{" }, env: { OPENCODE_API_KEY: "env-key" } },
  { name: "auth.json is a list", files: { [auth]: "[]" }, env: { OPENCODE_API_KEY: "env-key" } },
  { name: "auth.json is a folder", files: { [`${auth}/x`]: "" } },
  { name: "inline auth that is not JSON", env: { OPENCODE_AUTH_CONTENT: "nope" } },
  {
    name: "inline auth hides the file and the database",
    files: filed("file-key"),
    databases: { [db]: [row("a", "opencode", stored("db-key"))] },
    env: { OPENCODE_AUTH_CONTENT: api("inline-key") },
    responses: { "inline-key": ok },
  },
  {
    name: "keys are tried in turn while refused",
    files: filed("file-key"),
    databases: {
      [db]: [
        row("a", "opencode", stored("console-key")),
        row("b", "opencode-go", stored("go-key")),
      ],
    },
    responses: { "console-key": status(401), "go-key": status(403), "file-key": ok },
  },
  {
    name: "the same key is asked once",
    files: filed("one-key"),
    databases: { [db]: [row("a", "opencode", stored(" one-key "))] },
    responses: { "one-key": status(401) },
  },
  {
    name: "another refusal ends the tries",
    files: filed("file-key"),
    databases: { [db]: [row("a", "opencode", stored("console-key"))] },
    responses: { "console-key": status(500), "file-key": ok },
  },
  {
    name: "the chosen account of several",
    databases: {
      [db]: [
        row("a", "opencode", stored("older"), 1, 1),
        row("b", "opencode", stored("newer"), 1, 2),
        row("c", "opencode", stored("unflagged"), null, 9),
        row("d", "opencode", stored("off"), 0, 10),
      ],
    },
    responses: { newer: ok },
  },
  {
    name: "a row without the flag counts",
    databases: { [db]: [row("a", "opencode", stored("unflagged"), null)] },
    responses: { unflagged: ok },
  },
  {
    name: "a key of the Console",
    databases: {
      [db]: [
        row("a", "opencode", stored("console-key", { server: "https://opencode.ai/console//" })),
        row("b", "opencode-go", stored("go-key", null)),
      ],
    },
    responses: { "console-key": status(401), "go-key": ok },
  },
  {
    name: "a key of somebody else's server",
    files: filed("file-key"),
    databases: {
      [db]: [
        row("a", "opencode", stored("theirs", { server: "https://example.com/console" })),
        row("b", "opencode-go", stored("broken", { server: "not a url" })),
      ],
    },
    responses: { "file-key": ok },
  },
  {
    name: "a stored sign-in that is no key",
    databases: { [db]: [row("a", "opencode", JSON.stringify({ type: "api", key: "no" }))] },
  },
  {
    name: "a database without the table",
    files: { ...filed("file-key"), [db]: "not a database" },
    responses: { "file-key": ok },
  },
  {
    name: "a data folder of its own",
    files: { "data/opencode/auth.json": api("xdg-key") },
    env: { XDG_DATA_HOME: "{home}/data" },
    responses: { "xdg-key": ok },
  },
  {
    name: "a database of another name",
    databases: { ".local/share/opencode/other.db": [row("a", "opencode", stored("other-key"))] },
    env: { OPENCODE_DB: "other.db" },
    responses: { "other-key": ok },
  },
  {
    name: "a database somewhere else",
    databases: { "elsewhere/x.db": [row("a", "opencode", stored("far-key"))] },
    env: { OPENCODE_DB: "{home}/elsewhere/x.db" },
    responses: { "far-key": ok },
  },
  {
    name: "a database that is only in memory",
    databases: { [db]: [row("a", "opencode", stored("db-key"))] },
    env: { OPENCODE_DB: ":memory:" },
  },
  { name: "no Go subscription", files: filed("k"), responses: { k: status(403) } },
  { name: "a key that is refused", files: filed("k"), responses: { k: status(401) } },
  { name: "a server that fails", files: filed("k"), responses: { k: status(502) } },
  {
    name: "an answer that is not the usage",
    files: filed("k"),
    responses: { k: { status: 200, body: "<html>" } },
  },
  {
    name: "an answer that misses a window",
    files: filed("k"),
    responses: { k: { status: 200, body: JSON.stringify({ usage: { rolling: window(1) } }) } },
  },
  {
    name: "a percentage that is text",
    files: filed("k"),
    responses: { k: { status: 200, body: usage(window("5")) } },
  },
  {
    name: "a reset that is no time",
    files: filed("k"),
    responses: { k: { status: 200, body: usage(window(1, "soon")) } },
  },
  {
    name: "percentages and times of other shapes",
    files: filed("k"),
    responses: {
      k: {
        status: 201,
        body: usage(
          window(140.5, "2026-02-03T04:05:06+02:00"),
          window(-3, "2026-02-03T04:05:06"),
          window(33.25, "2026-02-03"),
        ),
      },
    },
  },
];

const results = [];
for (const entry of cases) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "go-"));
  const put = (relative) => {
    const file = path.join(home, relative);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    return file;
  };
  for (const [relative, contents] of Object.entries(entry.files ?? {})) {
    fs.writeFileSync(put(relative), contents);
  }
  for (const [relative, rows] of Object.entries(entry.databases ?? {})) {
    const database = new DatabaseSync(put(relative));
    database.exec(
      "CREATE TABLE credential (id TEXT, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER)",
    );
    const insert = database.prepare("INSERT INTO credential VALUES (?, ?, ?, ?, ?)");
    for (const r of rows) insert.run(r.id, r.integration, r.value, r.active, r.created);
    database.close();
  }
  const environment = { HOME: home };
  for (const [name, value] of Object.entries(entry.env ?? {})) {
    environment[name] = value.replace("{home}", home);
  }
  const asked = [];
  const client = HttpClient.make((request) => {
    if (request.url !== "https://opencode.ai/zen/go/v1/usage") throw new Error(request.url);
    const key = request.headers.authorization.replace(/^Bearer /, "");
    asked.push(key);
    const answer = entry.responses?.[key];
    if (!answer) throw new Error(`${entry.name}: no answer for ${key}`);
    return Effect.succeed(
      HttpClientResponse.fromWeb(request, new Response(answer.body, { status: answer.status })),
    );
  });
  const limits = await Effect.runPromise(
    readOpenCodeGoUsageLimits({ enabled: true, serverUrl: "", environment }).pipe(
      Effect.provideService(HttpClient.HttpClient, client),
      Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  );
  delete limits.checkedAt;
  results.push({ ...entry, expected: limits, asked });
  fs.rmSync(home, { recursive: true, force: true });
}
fs.writeFileSync(`${crate}tests/fixtures/limits.json`, `${JSON.stringify(results, null, 2)}\n`);
process.exit(0);
