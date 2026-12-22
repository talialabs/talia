// Writes tests/fixtures/usage.json: what upstream's usage probe makes of a
// profile and a scripted `agy` (tests/fixtures/agy-usage.sh). Each case says
// what is on disk and what `agy` answers; `seen` is what `agy` was given.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Layer = await bare("effect/Layer");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const Usage = await load("apps/server/src/provider/antigravityUsageLimits.ts");

const script = path.join(crate, "tests/fixtures/agy-usage.sh");
const LEGACY = "antigravity-oauth-token";
const UNIFIED = `${LEGACY}-unified`;
const MARKER = `${UNIFIED}-session`;

const login = (email) => JSON.stringify({ access_token: "a", ...(email ? { id_token_email: email } : {}) });
const bucket = (id, window, fraction, reset) => ({ id, window, remaining_fraction: fraction, reset_time: reset });
const usage = (groups, status = "SUCCESS") => JSON.stringify({ status, command: { name: "usage", data: { groups } } });
const two = usage([
  { name: "Claude and GPT models", buckets: [bucket("3p-weekly", "weekly", 0.25, "2027-01-02T03:04:05Z"), bucket("3p-5h", "5h", 1, "1970-01-01T00:00:00Z")] },
  { name: "Gemini Models", buckets: [bucket("gemini-weekly", "weekly", 0.9, "2027-01-03T00:00:00+02:00"), bucket("gemini-5h", "5h", 0.7, "2026-12-22T12:00:00.5Z")] },
]);
const odd = usage([
  { buckets: [bucket("zeta", "monthly", 0.5), { id: "gemini-pro-daily", name: "  Daily  ", remaining_fraction: -1 }] },
  { name: "Antigravity", buckets: [{ id: "alpha", remaining_fraction: 2, reset_time: "soon" }, { id: "nothing" }] },
  { name: "  Imagen  models ", buckets: [bucket("imagen-b", "5h", 0.125), bucket("imagen-a", "weekly", 0.333)] },
  { name: "", buckets: [bucket("3p-x", "5h", 0.1), bucket("gemini-flash-weekly", "weekly", 0.3)] },
  { name: "GPT", buckets: [bucket("o-5h", "5h", 0.2)] },
  { name: "empty" },
]);
const LOG = "I0101 00:00:00.000000 1 server_oauth.go:97] applyAuthResult: email=log@example.com, authMethod=consumer\n";

const agy = (more = {}) => ({ version: "1.6.1", stdout: two, stderr: "", code: 0, log: null, during: null, ...more });
const profile = (files = { [LEGACY]: login("file@example.com") }) => files;
const test = (name, more = {}) => ({ name, method: "oauth-personal", env: {}, files: profile(), agy: agy(), ...more });
const change = `printf ' ' >> "$AGY_PROFILE/antigravity-acp/${LEGACY}"`;

const cases = [
  test("the log names the account", { agy: agy({ log: LOG }) }),
  test("the login names the account"),
  test("nobody names the account", { files: profile({ [LEGACY]: login() }) }),
  test("a login that does not read", { files: profile({ [LEGACY]: "{" }) }),
  test("an address that is no text", { files: profile({ [LEGACY]: '{"id_token_email":5}' }) }),
  test("nobody is signed in", { files: profile({}) }),
  test("the selected login of two", { files: { [LEGACY]: login("old@example.com"), [UNIFIED]: login("new@example.com"), [MARKER]: "" } }),
  test("the two logins with the newer one switched off", { env: { AGY_UNIFIED_LOGIN: " OFF " }, files: { [LEGACY]: login("old@example.com"), [UNIFIED]: login("new@example.com"), [MARKER]: "" } }),
  test("a selection without its login", { files: { [LEGACY]: login("old@example.com"), [MARKER]: "" } }),
  test("an old release", { agy: agy({ version: "1.5.21" }) }),
  test("the first release with usage", { agy: agy({ version: "1.5.22" }) }),
  test("a release that does not know the word", { agy: agy({ version: "dev", stdout: "", stderr: 'error: unexpected argument "usage" found', code: 2 }) }),
  test("agy asks for a sign-in", { agy: agy({ stdout: "", stderr: "Error: Please SIGN in first.", code: 1 }) }),
  test("agy fails", { agy: agy({ stderr: "boom", code: 1 }) }),
  test("no success", { agy: agy({ stdout: usage([], "ERROR") }) }),
  test("no windows", { agy: agy({ stdout: usage([{ name: "Gemini" }]) }) }),
  test("no JSON", { agy: agy({ stdout: "Usage:" }) }),
  test("a null where a text belongs", { agy: agy({ stdout: usage([{ name: null, buckets: [] }]) }) }),
  test("odd windows", { agy: agy({ stdout: odd }) }),
  test("a number too large for one", { agy: agy({ stdout: two.replace('"remaining_fraction":0.25', '"remaining_fraction":1e999') }) }),
  test("a key said twice", { agy: agy({ stdout: two.replace('"remaining_fraction":0.25', '"remaining_fraction":0.25,"remaining_fraction":0.5') }) }),
  test("the login is replaced during every reading", { agy: agy({ during: change }) }),
  test("the login is replaced during one reading", { agy: agy({ during: `if [ ! -f "$AGY_FAKE/changed" ]; then ${change}; : > "$AGY_FAKE/changed"; fi` }) }),
  test("an API key", { method: "gemini-api-key" }),
  test("a business account", { method: "oauth-business", env: { SSH_CONNECTION: "10.0.0.1 1 10.0.0.2 22", GEMINI_HOME: "/nowhere", GOOGLE_CLOUD_PROJECT: "p", BROWSER: "firefox", gemini_api_key: "k", MISE_DATA_DIR: "/opt/mise" } }),
];

// What the server's own environment must not change.
const base = { SSH_CONNECTION: "", XDG_CONFIG_HOME: "", XDG_DATA_HOME: "", MISE_CONFIG_DIR: "", MISE_DATA_DIR: "", AGY_UNIFIED_LOGIN: "" };
const WATCHED = ["HOME", "USERPROFILE", "SSH_CONNECTION", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "AGY_ACP_FORCE_FILE_STORAGE", "AGY_CLI_DISABLE_AUTO_UPDATE", "GEMINI_HOME", "GEMINI_API_KEY", "gemini_api_key", "GOOGLE_CLOUD_PROJECT", "BROWSER", "PYTHONUNBUFFERED", "MISE_CONFIG_DIR", "MISE_DATA_DIR"];

const read = (file) => (fs.existsSync(file) ? fs.readFileSync(file, "utf8") : null);
function seen(fake, user) {
  if (read(`${fake}/seen-args`) === null) return null;
  const env = new Map(read(`${fake}/seen-env`).split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]));
  const home = env.get("HOME");
  const place = (text) => text.replaceAll(home, "<home>").replaceAll(user, "<user>");
  return {
    args: read(`${fake}/seen-args`).trim().split("\n").map(place),
    cwd: place(read(`${fake}/seen-cwd`).trim()),
    env: Object.fromEntries(WATCHED.filter((name) => env.has(name)).map((name) => [name, place(env.get(name))])),
    // Without the permissions of the mark that selects a login, which holds nothing.
    files: read(`${fake}/seen-files`).trim().split("\n").map((line) => (line.endsWith(MARKER) ? line.slice(line.indexOf(" ") + 1) : line)),
    login: read(`${fake}/seen-login`),
  };
}

const out = [];
for (const item of cases) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "usage-"));
  const [user, fake, directory] = ["user", "fake", "profile"].map((name) => path.join(root, name));
  for (const folder of [user, fake, path.join(directory, "antigravity-acp")]) fs.mkdirSync(folder, { recursive: true });
  for (const [name, text] of Object.entries(item.files)) fs.writeFileSync(path.join(directory, "antigravity-acp", name), text);
  for (const key of ["stdout", "stderr", "code"]) fs.writeFileSync(path.join(fake, key), String(item.agy[key]));
  for (const key of ["log", "during"]) if (item.agy[key] !== null) fs.writeFileSync(path.join(fake, key), item.agy[key]);

  const answer = await Effect.runPromise(
    Effect.gen(function* () {
      const probe = yield* Usage.makeAntigravityUsageProbe({
        profileDirectory: directory,
        authMethod: item.method,
        environment: { PATH: process.env.PATH, HOME: user, AGY_FAKE: fake, AGY_PROFILE: directory, ...base, ...item.env },
        executable: Effect.succeed({ executablePath: script, version: item.agy.version === "dev" ? null : item.agy.version }),
      });
      const limits = yield* probe.probe;
      const email = yield* probe.accountEmail;
      return { limits, email };
    }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))),
  );
  const { checkedAt: _checkedAt, cliEmail, ...limits } = answer.limits;
  out.push({ ...item, expected: { limits, ...("cliEmail" in answer.limits ? { cliEmail: cliEmail ?? null } : {}), email: answer.email ?? null, seen: seen(fake, user) } });
  fs.rmSync(root, { recursive: true, force: true });
}
fs.writeFileSync(path.join(crate, "tests/fixtures/usage.json"), `${JSON.stringify(out, null, 1)}\n`);
