// What publishing asks Cursor Origin, whose account discovery names, where a
// repository is cloned from and what a repository's name is read out of:
// upstream's `createRepository`, `getRepositoryCloneUrls`, discovery and
// `parseOriginRepository` over its real `OriginCli`, with
// the program `origin` scripted and a server of this script's own in the place
// of api.cursor.com. Accounts, tokens and answers are invented.

import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as http from "node:http";
import https from "node:https";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

let answers = [];
let asked = [];
const server = http.createServer((request, response) => {
  let text = "";
  request.on("data", (chunk) => (text += chunk));
  request.on("end", () => {
    asked.push({ method: request.method, path: request.url, authorization: request.headers.authorization, ...(text ? { body: JSON.parse(text) } : {}) });
    const { status = 200, body, text: raw } = answers.shift();
    if (status === 0) return request.socket.destroy();
    response.writeHead(status, { "content-type": "application/json" });
    response.end(raw ?? JSON.stringify(body ?? {}));
  });
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
// Upstream's address is fixed, so what it sends there is sent here.
https.request = (url, options) => {
  if (url.origin !== "https://api.cursor.com") throw new Error(`asked ${url.origin}`);
  return http.request(new URL(url.pathname + url.search, `http://127.0.0.1:${server.address().port}`), { ...options, agent: undefined });
};
syncBuiltinESMExports();

const { file, pkg, writeExpected } = await import("./lib.mjs");
const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const Option = await pkg("effect/Option");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");

const origin = "packages/source-control-cursor-origin/src/server";
const Cli = await file(`${origin}/OriginCli.ts`);
const Provider = await file(`${origin}/OriginSourceControlProvider.ts`);
const Core = await file("packages/source-control-core/src/server/SourceControlProvider.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");

// Discovery looks for the program before it runs it, which is this script's part.
const bin = mkdtempSync(join(tmpdir(), "publish-origin-"));
writeFileSync(join(bin, "origin"), "", { mode: 0o755 });

const NAMESPACES = { namespaces: [{ namespace: { slug: "acme", type: "team" } }, { namespace: { slug: "octo", type: "user" } }] };
const made = (owner = "octo", over = {}) => ({ name: "made", fullName: `${owner}/made`, owner: { slug: owner }, cloneUrl: `https://origin.cursor.com/${owner}/made.git`, ...over });
const no = (status) => ({ status, body: { message: "no" } });
const ok = (body) => ({ body });
const TWICE = [ok(made()), ok(made())];

const on = (name, answers, over) => ({ name, repository: "octo/made", visibility: "private", tokens: ["one"], answers, ...over });
const CASES = [
  on("the account's own", TWICE),
  on("a name alone goes to the account's namespace", [ok(NAMESPACES), ...TWICE], { repository: "made" }),
  on("a team's, with letters to escape", TWICE, { repository: "acme co/made+1" }),
  on("no addresses in the answer", [ok({ name: "made" }), ok({ name: "made" })]),
  on("an owner and no full name", [ok(made()), ok({ name: "made", owner: { slug: "Octo" }, fullName: null, cloneUrl: null })]),
  on("public", [], { visibility: "public" }),
  on("too many parts", [], { repository: "https://origin.cursor.com/octo/made" }),
  on("a blank part", [], { repository: "octo/ " }),
  on("no namespace", [ok({ namespaces: [{ namespace: { slug: "acme", type: "team" } }] })], { repository: "made" }),
  on("a list that is none", [ok({ namespaces: null })], { repository: "made" }),
  on("the namespaces are refused", [no(403)], { repository: "made" }),
  on("signed out", [], { tokens: [null] }),
  on("an empty token", [], { tokens: [""] }),
  on("the token was replaced", [no(401), ...TWICE], { tokens: ["one", "two"] }),
  on("the token is refused twice", [no(401), no(401)], { tokens: ["one", "two"] }),
  on("the name is taken", [no(409)]),
  on("too many requests", [no(429)]),
  on("the server fails", [no(500)]),
  on("the connection is lost", [{ status: 0 }]),
  on("an answer that cannot be read", [{ text: "<html>" }]),
  on("private at the third try", [ok(made()), no(500), no(404), ok(made())]),
  on("never private", [ok(made()), no(500), no(500), no(500)]),
  on("too many requests before it is private", [ok(made()), no(429)]),
  on("signed out before it is private", [ok(made()), no(401), no(401)], { tokens: ["one", "two"] }),
];

const status = (over = {}) => JSON.stringify({ authenticated: true, tokenValid: true, account: { email: "octo@example.test" }, ...over });
const ACCOUNTS = [
  { name: "signed in", status: status(), tokens: ["one"], answers: [ok(NAMESPACES)] },
  { name: "signed in without a namespace", status: status(), tokens: ["one"], answers: [ok({})] },
  { name: "signed in and the API fails", status: status(), tokens: ["one"], answers: [no(500)] },
  { name: "a session that ended", status: status({ tokenValid: false }), tokens: [], answers: [] },
];

const look = (name, answers, over) => ({ name, repository: "octo/made", tokens: ["one"], answers, ...over });
const LOOKUPS = [
  look("found by its name", [ok(made())]),
  look("found by its page", [ok(made())], { repository: "https://cursor.com/codebase/octo/made/pull/4" }),
  look("no addresses in the answer", [ok({ name: "made" })]),
  look("the token was replaced", [no(401), ok(made())], { tokens: ["one", "two"] }),
  look("not an Origin repository", [], { repository: "https://github.com/octo/made" }),
  look("not found", [no(404)]),
  look("no access", [no(403)]),
  look("signed out", [], { tokens: [null] }),
  look("the token is refused twice", [no(401), no(401)], { tokens: ["one", "two"] }),
  look("too many requests", [no(429)]),
  look("the server fails", [no(500)]),
  look("an answer that cannot be read", [{ text: "<html>" }]),
];

// What a repository's name is read out of.
const NAMES = [
  "octo/made",
  " octo/made ",
  "\tOcto/Made\n",
  "octo/made.git",
  "octo/made.GIT/",
  "acme/made+1",
  "acme co/made",
  "",
  "   ",
  "made",
  "octo/made/more",
  "octo//made",
  "/made",
  "octo/",
  "octo/..",
  "./made",
  "octo/a%20b",
  "%2e%2e/made",
  "octo/a?b",
  "octo/a#b",
  "a@b/made",
  "octo\\made",
  "https://origin.cursor.com/octo/made.git",
  "https://ORIGIN.cursor.com/octo/made",
  "https://origin.cursor.com/octo/made.git?x=1#y",
  "https://user:secret@origin.cursor.com/octo/made.git",
  "https://origin.cursor.com:8443/octo/made",
  "ssh://git@origin.cursor.com/octo/made.git",
  "git@origin.cursor.com:octo/made.git",
  "origin.cursor.com:octo/made",
  "https://origin.cursor.com/octo",
  "https://origin.cursor.com/a/b/c",
  "https://origin.cursor.com/",
  "https://cursor.com/codebase/octo/made",
  "https://www.cursor.com/codebase/octo/made/",
  "https://CURSOR.com/codebase/octo/made?tab=1",
  "http://cursor.com/codebase/octo/made/pull/4",
  "https://cursor.com/codebase/octo/made/pulls",
  "https://cursor.com/codebase/octo/made/tree/main/src",
  "https://cursor.com/codebase/octo/made/blob/main/a.rs",
  "https://cursor.com/codebase/octo/made/commit/abc",
  "https://cursor.com/codebase/octo/made.git",
  "https://cursor.com/codebase/octo/made/settings",
  "https://cursor.com/codebase/octo/%2e%2e",
  "https://cursor.com/codebase/a%20b/made",
  "https://cursor.com/codebase/octo",
  "https://cursor.com/octo/made",
  "ftp://cursor.com/codebase/octo/made",
  "cursor.com/codebase/octo/made",
  "https://evil.cursor.com/codebase/octo/made",
  "https://cursor.com.evil.test/codebase/octo/made",
  "https://api.cursor.com/octo/made",
  "https://github.com/octo/made",
  "git@github.com:octo/made.git",
  "mailto:octo@cursor.com",
  "c:/repos/app",
];

/** Runs `effect` with `origin` handing out `tokens`, one a call. */
const running = async (test, effect) => {
  asked = [];
  answers = [...test.answers];
  const tokens = [...test.tokens];
  const programs = [];
  const run = (input) => {
    const args = input.args.join(" ");
    programs.push(args);
    const done = (stdout, exitCode = 0, stderr = "") =>
      Effect.succeed({ exitCode: Spawner.ExitCode(exitCode), stdout, stderr, stdoutTruncated: false, stderrTruncated: false });
    if (args === "--version") return done("origin 0.4.0\n");
    if (args === "auth status --json") return done(test.status);
    if (args !== "auth token") throw new Error(args);
    const token = tokens.shift();
    return token === null || token === undefined ? done("", 1, "Error: not authenticated\n") : done(`${token}\n`);
  };
  const runtime = ManagedRuntime.make(
    Layer.effectContext(Effect.context()).pipe(
      Layer.provideMerge(Cli.layer),
      Layer.provideMerge(TestHost.layer({ process: { run } })),
      Layer.provideMerge(NodeServices.layer),
      Layer.provideMerge(Layer.succeed(HostProcess.Environment, { PATH: bin })),
    ),
  );
  const result = await runtime.runPromise(effect);
  await runtime.dispose();
  if (answers.length) throw new Error(`${test.name}: ${answers.length} answers left`);
  return { result, asked, programs };
};

const publish = [];
for (const test of CASES) {
  const { result, asked, programs } = await running(
    test,
    Effect.flatMap(Provider.make, (provider) => {
      if (provider.publishHost) throw new Error("upstream names a host now");
      return provider.createRepository({ cwd: "/work/app", repository: test.repository.trim(), visibility: test.visibility });
    }).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: (error) => ({ refused: Core.userFacingSourceControlDetail(error.cause) ?? null, detail: error.detail }),
      }),
    ),
  );
  publish.push({ ...test, published: result, asked, programs });
  console.log(test.name, JSON.stringify(result), asked.map((one) => `${one.method} ${one.path} ${one.authorization}`).join(", "));
}
const lookups = [];
for (const test of LOOKUPS) {
  const { result, asked, programs } = await running(
    test,
    Effect.flatMap(Provider.make, (provider) => provider.getRepositoryCloneUrls({ cwd: "/work/app", repository: test.repository })).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: (error) => ({ refused: Core.userFacingSourceControlDetail(error.cause) ?? null }),
      }),
    ),
  );
  lookups.push({ ...test, found: result, asked, programs });
  console.log(test.name, JSON.stringify(result), asked.map((one) => `${one.method} ${one.path}`).join(", "));
}
const names = NAMES.map((input) => ({ input, name: Cli.parseOriginRepository(input) }));
for (const one of names) console.log(JSON.stringify(one.input), one.name);
const accounts = [];
for (const test of ACCOUNTS) {
  const { result, asked, programs } = await running(test, Effect.flatMap(Provider.makeDiscovery, (discovery) => discovery.probe("/work/app")));
  const said = Object.fromEntries(["account", "host", "detail"].map((key) => [key, Option.getOrNull(result.auth[key])]));
  accounts.push({ ...test, auth: { status: result.auth.status, ...said }, asked, programs });
  console.log(test.name, JSON.stringify(accounts.at(-1).auth), asked.length);
}
server.close();
rmSync(bin, { recursive: true });
writeExpected("publish_origin", { publish, accounts, lookups, names });
process.exit(0);
