// What publishing asks GitCafe, and whose account discovery names: upstream's
// `createRepository` over its real `GitCafeApi` with a stand-in for git.cafe,
// and upstream's discovery with `cafe` scripted. Accounts, tokens and answers
// are invented; nothing leaves the machine.

import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Fiber = await pkg("effect/Fiber");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const Option = await pkg("effect/Option");
const TestClock = await pkg("effect/testing/TestClock");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");

const gitcafe = "packages/source-control-gitcafe/src/server";
const Api = await file(`${gitcafe}/GitCafeApi.ts`);
const Credentials = await file(`${gitcafe}/GitCafeCredentials.ts`);
const Forge = await file(`${gitcafe}/GitCafeSourceControlProvider.ts`);
const Core = await file("packages/source-control-core/src/server/SourceControlProvider.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const Contracts = await file("packages/contracts/src/settings.ts");

const admission = (state, over = {}) => ({ repoId: "repo-new", state, owner: "acme", name: "new", ...over });
const created = (state, over) => ({ status: 201, body: admission(state, over) });
const read = (state, over) => ({ body: admission(state, over) });
const no = (status, body = { title: "No" }) => ({ status, body });

const on = (name, answers, over) => ({ name, repository: "acme/new", visibility: "private", remote: null, answers, ...over });
const CASES = [
  on("a private one", [created("complete")]),
  on("a public one", [created("complete")], { visibility: "public" }),
  on("under the names the host gives", [created("complete", { owner: "Acme", name: "New" })]),
  on("admitted after two looks", [created("admitting"), read("admitting"), read("complete")]),
  on("blocked at once", [created("blocked")]),
  on("blocked after a look", [created("admitting"), read("blocked")]),
  on("never admitted", [created("admitting")], { forever: read("admitting"), looks: true }),
  on("a look that fails", [created("admitting"), no(500)]),
  on("named by its address", [created("complete")], { repository: "https://git.cafe/acme/new.git" }),
  on("named by its SSH address", [created("complete")], { repository: "ssh@staging.git.cafe:acme/new.git" }),
  on("beside a staging remote", [created("complete")], { remote: "https://staging.git.cafe/acme/web.git" }),
  on("beside a remote of another host", [created("complete")], { remote: "git@example.test:acme/web.git" }),
  on("a name alone", [], { repository: "new" }),
  on("an address of another host", [], { repository: "https://example.test/acme/new" }),
  on("the name is taken", [no(409, { title: "Conflict", detail: "acme/new exists." })]),
  on("no right to make it", [no(403)]),
  on("a refused token", [no(401)]),
  on("too many requests", [no(429)]),
  on("the server fails", [no(500)]),
  on("an answer that cannot be read", [{ status: 201, body: "<html>" }]),
  on("a connection that is lost", [{ lost: true }]),
];

const git = (remote) => ({
  resolvePrimaryRemoteName: () => (remote ? Effect.succeed("origin") : Effect.die("none")),
  readConfigValue: () => Effect.succeed(remote),
});
// `resolveTarget` lets a checkout without a remote through, but not a defect.
const noRemote = { resolvePrimaryRemoteName: () => Effect.fail("no remote"), readConfigValue: () => Effect.succeed(null) };

const publish = [];
for (const test of CASES) {
  const asked = [];
  const answers = [...test.answers];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) =>
      Effect.suspend(() => {
        const reply = answers.shift() ?? test.forever;
        const sent = request.body._tag === "Uint8Array" ? JSON.parse(new TextDecoder().decode(request.body.body)) : undefined;
        // The key is a random one each time.
        if (sent?.requestKey) sent.requestKey = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(sent.requestKey) ? "<uuid>" : sent.requestKey;
        const body = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body ?? {});
        asked.push({ method: request.method, url: url.href, authorization: request.headers.authorization, ...(sent ? { sent } : {}), reply: reply.lost ? { status: 0, body: "" } : { status: reply.status ?? 200, body } });
        if (reply.lost) return Effect.fail(new Error("lost"));
        return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(body, { status: reply.status ?? 200 })));
      }),
    ),
  );
  const host = TestHost.layer({ git: test.remote ? git(test.remote) : noRemote });
  const api = Api.layer.pipe(
    Layer.provide(Credentials.layer),
    Layer.provide(http),
    Layer.provideMerge(host),
    Layer.provide(Layer.succeed(HostProcess.Environment, { CAFE_TOKEN: "test-token", ...(test.remote?.includes("staging") || test.repository.includes("staging") ? { CAFE_HOST: "staging.git.cafe" } : {}) })),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/server")),
    Layer.provide(NodeServices.layer),
  );
  const runtime = ManagedRuntime.make(api.pipe(Layer.provideMerge(NodeServices.layer), Layer.provideMerge(NodeCrypto.layerSecureRandom), Layer.provideMerge(TestClock.layer())));
  const outcome = await runtime.runPromise(
    Effect.gen(function* () {
      const provider = yield* Forge.make;
      const fiber = yield* Effect.forkChild(
        provider.createRepository({ cwd: "/work/app", repository: test.repository.trim(), visibility: test.visibility }).pipe(
          Effect.match({
            onSuccess: (urls) => ({ ok: urls }),
            onFailure: (error) => ({ refused: Core.userFacingSourceControlDetail(error.cause) ?? null, detail: error.detail }),
          }),
        ),
      );
      // The waits between two looks at an admission pass here.
      for (let step = 0; step < 70; step++) yield* TestClock.adjust("500 millis");
      return yield* Fiber.join(fiber);
    }),
  );
  await runtime.dispose();
  if (answers.length) throw new Error(`${test.name}: ${answers.length} answers left`);
  const { answers: _answers, forever: _forever, looks, ...rest } = test;
  // Of an admission that never ends, only the first two requests are kept.
  publish.push({ ...rest, published: outcome, asked: looks ? asked.slice(0, 2) : asked, ...(looks ? { requests: asked.length } : {}) });
  console.log(test.name, JSON.stringify(outcome), asked.map((one) => `${one.method} ${new URL(one.url).pathname}`).slice(0, 4).join(", "), asked.length);
}

// Discovery: whose login `cafe` says, and the token it is asked with.
const bin = mkdtempSync(join(tmpdir(), "publish-gitcafe-"));
writeFileSync(join(bin, "cafe"), "");
chmodSync(join(bin, "cafe"), 0o755);
const signedIn = JSON.stringify({ schemaVersion: 1, data: { host: "https://git.cafe", username: "octo" } });
const failure = (code, message, status) => JSON.stringify({ schemaVersion: 1, error: { code, message, status } });
const ACCOUNTS = [
  { name: "signed in", saved: null, stdout: signedIn },
  { name: "with a saved token", saved: "saved-token", stdout: signedIn },
  { name: "with a saved token of spaces", saved: "   ", stdout: signedIn },
  { name: "signed out", saved: null, code: 4, stderr: failure("AUTHENTICATION_REQUIRED", "Sign in first.", null) },
  { name: "a refused saved token", saved: "saved-token", code: 4, stderr: failure("HTTP_ERROR", "Bad token.", 401) },
];
const accounts = [];
for (const test of ACCOUNTS) {
  const ran = [];
  const process = {
    run: (input) => {
      const args = input.args.join(" ");
      ran.push({ args, token: input.env?.CAFE_TOKEN ?? null });
      const done = (stdout, exitCode = 0, stderr = "") => Effect.succeed({ exitCode, stdout, stderr, stdoutTruncated: false, stderrTruncated: false });
      if (args === "--version") return done("cafe 1.2.3\n");
      return done(test.stdout ?? "", test.code ?? 0, test.stderr ?? "");
    },
  };
  const settings = {
    ...Contracts.DEFAULT_SERVER_SETTINGS,
    ...(test.saved === null ? {} : { sourceControlHosts: { gitcafe: { token: test.saved } } }),
  };
  const host = TestHost.layer({ process, settings });
  const credentials = Credentials.layer.pipe(
    Layer.provideMerge(host),
    Layer.provide(Layer.succeed(HostProcess.Environment, { PATH: bin })),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/server")),
    Layer.provide(NodeServices.layer),
  );
  const runtime = ManagedRuntime.make(credentials.pipe(Layer.provideMerge(NodeServices.layer), Layer.provideMerge(Layer.succeed(HostProcess.Environment, { PATH: bin }))));
  const result = await runtime.runPromise(Effect.flatMap(Forge.makeDiscovery, (discovery) => discovery.probe("/server")));
  await runtime.dispose();
  const said = Object.fromEntries(["account", "host", "detail"].map((key) => [key, Option.getOrNull(result.auth[key])]));
  accounts.push({ ...test, auth: { status: result.auth.status, ...said }, ran });
  console.log(test.name, JSON.stringify(accounts.at(-1).auth), JSON.stringify(ran));
}
rmSync(bin, { recursive: true });

writeExpected("gitcafe_publish", { publish, accounts });
process.exit(0);
