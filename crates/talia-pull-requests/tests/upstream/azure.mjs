// What upstream runs and answers for a project on Azure DevOps: the pages
// (`PullRequestService` over the Azure provider), and the branch's pull
// request, one by name and a checkout (`AzureDevOpsSourceControlProvider`).
// Projects, accounts and answers are invented (after upstream's own tests); a
// script answers every `az` and `git`.

import * as NodeFS from "node:fs";
import * as NodeZlib from "node:zlib";

import { Effect, Layer, ManagedRuntime, Option, RateLimit, tickStore } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const NodeServices = await pkg("@effect/platform-node/NodeServices");

const server = "apps/server/src";
const Service = await file(`${server}/pullRequest/PullRequestService.ts`);
const Registry = await file(`${server}/pullRequest/PullRequestProviderRegistry.ts`);
const ReadCache = await file(`${server}/pullRequest/PullRequestReadCache.ts`);
const Viewed = await file(`${server}/persistence/PullRequestFilesViewed.ts`);
const Settings = await file(`${server}/serverSettings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const SourceControl = await file(`${server}/sourceControl/SourceControlProviderRegistry.ts`);
const Contracts = await file("packages/contracts/src/settings.ts");
const azure = "packages/source-control-azure-devops/src/server";
const Provider = await file(`${azure}/AzureDevOpsPullRequestProvider.ts`);
const PullCli = await file(`${azure}/AzureDevOpsPullRequestCli.ts`);
const Cli = await file(`${azure}/AzureDevOpsCli.ts`);
const SourceProvider = await file(`${azure}/AzureDevOpsSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const REMOTE = "https://dev.azure.com/acme/platform/_git/web";
const sha = (digit) => digit.repeat(40);
const person = (name, shown = `${name[0].toUpperCase()}${name.slice(1)} Person`) => ({
  displayName: shown,
  uniqueName: `${name}@acme.dev`,
  imageUrl: `https://dev.azure.com/acme/_api/_common/identityImage?id=${name}`,
});
const row = (id, over = {}) => ({
  pullRequestId: id,
  title: `Change ${id}`,
  description: `What change ${id} does.`,
  status: "active",
  isDraft: false,
  mergeStatus: "succeeded",
  createdBy: person("bilal"),
  reviewers: [],
  sourceRefName: `refs/heads/feature/${id}`,
  targetRefName: "refs/heads/main",
  creationDate: `2026-07-0${id % 9}T10:00:00.1234567+00:00`,
  url: `https://dev.azure.com/acme/_apis/git/repositories/web/pullRequests/${id}`,
  repository: { name: "web", project: { name: "platform" } },
  lastMergeSourceCommit: { commitId: sha("b") },
  forkSource: null,
  ...over,
});
const PULLS = {
  4: row(4, {
    reviewers: [person("octo"), person("zed", "Zed")],
    labels: [{ name: "release", active: true }, { name: "  " }],
  }),
  3: row(3, {
    isDraft: true,
    mergeStatus: "conflicts",
    createdBy: { displayName: "Build Service" },
    autoCompleteSetBy: person("octo"),
    completionOptions: { mergeStrategy: "squash" },
    _links: { web: { href: "https://dev.azure.com/acme/platform/_git/web/pullrequest/3" } },
  }),
  5: row(5, {
    status: "completed",
    closedDate: "2026-07-09T11:00:00+00:00",
    mergeStatus: "queued",
    repository: { name: "web", project: { name: "platform" }, webUrl: "https://dev.azure.com/acme/platform/_git/web/" },
  }),
  6: row(6, { status: "abandoned", closedDate: "2026-07-08T11:00:00+00:00", description: null, createdBy: null, forkSource: { name: "refs/heads/x" } }),
};
/** A row Azure sends without a source branch is left out. */
const BROKEN = { pullRequestId: 8, title: "No branches" };
const LISTED = [PULLS[4], BROKEN, PULLS[3], PULLS[5], PULLS[6]];

const policy = (over = {}, configuration = {}) => ({
  status: "approved",
  context: { buildId: 91, buildDefinitionName: "ci" },
  ...over,
  configuration: {
    url: "https://dev.azure.com/acme/platform-id/_apis/policy/configurations/1",
    isBlocking: true,
    isEnabled: true,
    isDeleted: false,
    type: { id: "0609b952-1397-4640-95ec-e00a01b2c241", displayName: "Build" },
    settings: {},
    ...configuration,
  },
});
const POLICIES = [
  policy(),
  policy({ status: "queued", context: { buildId: 92, isExpired: true } }, { settings: { displayName: "Nightly" } }),
  policy({ status: "queued", context: null }, { isBlocking: false, settings: { manualQueueOnly: true, defaultDisplayName: "Manual" } }),
  policy({ status: "rejected", context: null }, { type: { id: "CBDC66DA-9728-4AF8-AADA-9A5A32E4A226", displayName: "Status" }, settings: { statusName: "sonar" } }),
  policy({ status: "running" }, { settings: null }),
  policy({ status: "notApplicable" }, { isBlocking: null }),
  policy({ status: "something new" }),
  policy({ status: "approved" }, { type: { id: "fa4e907d-c16b-4a4c-9dfa-4906e5d171dd", displayName: "Minimum number of reviewers" } }),
  policy({ status: "approved" }, { isEnabled: false }),
];
const LABELS = { value: [{ name: "release" }, { name: "from-labels" }, "nonsense"] };
const ITERATIONS = {
  value: [
    { id: 2, sourceRefCommit: { commitId: sha("b") }, commonRefCommit: { commitId: sha("a") } },
    { id: 1, sourceRefCommit: { commitId: sha("c") }, commonRefCommit: { commitId: sha("a") } },
    { id: 9 },
  ],
};
const TEXTS = {
  [`src/a.ts@${sha("a")}`]: "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n",
  [`src/a.ts@${sha("b")}`]: "one\ntwo\nTHREE\nfour\nfive\nsix\nseven\neight\nnine\nten\neleven",
  [`src/new # file.ts@${sha("b")}`]: "created\r\nhere\r\n",
  [`src/gone.ts@${sha("a")}`]: "was here\n",
  [`src/old.ts@${sha("a")}`]: "kept\nchanged\nkept\n",
  [`src/renamed.ts@${sha("b")}`]: "kept\nchanged now\nkept\n",
};
const id = (digit) => digit.repeat(40);
const entry = (path, changeType, objectId, originalObjectId, over = {}) => ({
  changeType,
  item: { path: `/${path}`, objectId, originalObjectId, gitObjectType: "blob", ...over.item },
  ...over.entry,
});
const CHANGES = [
  entry("src/a.ts", "edit", id("1"), id("2")),
  entry("src/new # file.ts", "add", id("3"), undefined),
  { changeType: "delete", item: { originalObjectId: id("4"), gitObjectType: "blob" }, originalPath: "/src/gone.ts" },
  entry("src/renamed.ts", "rename, edit", id("5"), id("6"), { entry: { sourceServerItem: "/src/old.ts" } }),
  entry("src/moved.ts", "rename", id("7"), id("7"), { entry: { originalPath: "/src/stayed.ts" } }),
  entry("image.png", "edit", id("8"), id("9")),
  entry("lost.ts", "edit", id("e"), id("f")),
  entry("src", "edit", id("d"), id("d"), { item: { isFolder: true } }),
];
/** The blobs one `az` run brings; the rest is read file by file. */
const BLOBS = [
  [id("1"), TEXTS[`src/a.ts@${sha("b")}`]],
  [id("2"), TEXTS[`src/a.ts@${sha("a")}`]],
  [id("3"), TEXTS[`src/new # file.ts@${sha("b")}`]],
  [id("8"), "\u0000PNG"],
  [id("9"), "\u0000PNG old"],
];
const THREADS = {
  value: [
    {
      id: 12,
      comments: [
        { id: 2, content: "Second.", author: person("octo"), publishedDate: "2026-07-02T10:00:00Z", commentType: "text" },
        { id: 1, content: "First.", author: person("bilal"), publishedDate: "2026-07-01T10:00:00Z" },
        { id: 3, content: "Zed voted 10", author: person("zed"), publishedDate: "2026-07-03T10:00:00Z", commentType: "system" },
        { id: 4, content: "  ", publishedDate: "2026-07-03T10:00:00Z" },
        { id: 5, content: "gone", isDeleted: true, publishedDate: "2026-07-03T10:00:00Z" },
      ],
    },
    { id: 13, threadContext: { filePath: "/src/a.ts" }, comments: [{ content: "On the line.", publishedDate: "2026-07-01T11:00:00Z" }] },
    { id: 14, isDeleted: true, comments: [{ id: 1, content: "Deleted thread.", publishedDate: "2026-07-01T11:00:00Z" }] },
  ],
};

/** A zip as Azure streams one, with every entry deflated. */
const zipOf = (entries) => {
  const parts = [];
  const directory = [];
  let offset = 0;
  for (const [name, text] of entries) {
    const data = Buffer.from(text);
    const body = NodeZlib.deflateRawSync(data);
    const nameBytes = Buffer.from(name);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(8, 8);
    local.writeUInt16LE(nameBytes.length, 26);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(8, 10);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBytes.length, 28);
    central.writeUInt32LE(offset, 42);
    parts.push(local, nameBytes, body);
    directory.push(central, nameBytes);
    offset += 30 + nameBytes.length + body.length;
  }
  const central = Buffer.concat(directory);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(central.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, central, end]);
};
export const ZIP = zipOf(BLOBS);

const after = (args, name) => {
  const joined = args.find((arg) => arg.startsWith(`${name}=`));
  if (joined !== undefined) return joined.slice(name.length + 1);
  const at = args.indexOf(name);
  return at === -1 ? undefined : args[at + 1];
};
const json = (value) => ({ stdout: JSON.stringify(value) });
const notFound = { exitCode: 1, stderr: "ERROR: TF401180: The requested pull request was not found." };

/** What Azure DevOps holds, by the `az` command that asks. */
const answer = (args) => {
  const [first, second, third, fourth] = args;
  if (first === "account") return { stdout: JSON.stringify({ name: "octo@acme.dev", type: "user" }) };
  if (first === "repos" && second === "pr" && third === "list") {
    const status = after(args, "--status");
    const creator = after(args, "--creator");
    const reviewer = after(args, "--reviewer");
    const source = after(args, "--source-branch");
    const skip = Number(after(args, "--skip") ?? 0);
    const top = Number(after(args, "--top"));
    const rows = LISTED.filter((each) => {
      if (status !== "all" && each.status !== undefined && each.status !== status) return false;
      if (creator !== undefined && each.createdBy?.uniqueName !== creator) return false;
      if (reviewer !== undefined && !(each.reviewers ?? []).some((one) => one.uniqueName === reviewer)) return false;
      if (source !== undefined && each.sourceRefName !== `refs/heads/${decodeURIComponent(source)}`) return false;
      return true;
    });
    return json(rows.slice(skip, skip + top));
  }
  if (first === "repos" && second === "pr" && third === "show") {
    const found = PULLS[after(args, "--id")];
    return found === undefined ? notFound : json(found);
  }
  if (first === "repos" && second === "pr" && third === "policy" && fourth === "list") {
    return json(Number(after(args, "--skip")) === 0 ? POLICIES : []);
  }
  if (first === "repos" && second === "pr" && third === "update") {
    const found = PULLS[after(args, "--id")];
    return found === undefined ? notFound : json(found);
  }
  if (first === "repos" && second === "pr" && third === "reviewer") return json([]);
  if (first === "repos" && second === "pr" && third === "create") return json(PULLS[4]);
  if (first === "repos" && second === "show") return json({ name: "web", webUrl: REMOTE, remoteUrl: REMOTE, sshUrl: "git@ssh.dev.azure.com:v3/acme/platform/web", defaultBranch: "refs/heads/main" });
  if (first === "devops" && second === "invoke") {
    const resource = after(args, "--resource");
    if (resource === "pullRequestThreads") return json(THREADS);
    if (resource === "pullRequestLabels") return json(LABELS);
    if (resource === "pullRequestIterations") return json(ITERATIONS);
    if (resource === "pullRequestIterationChanges") {
      const skip = Number(args.find((arg) => arg.startsWith("$skip="))?.slice(6));
      return skip === 0
        ? json({ changeEntries: CHANGES.slice(0, 4), nextSkip: 4 })
        : json({ changeEntries: CHANGES.slice(4), nextSkip: 0 });
    }
    if (resource === "items") {
      const path = decodeURIComponent(args.find((arg) => arg.startsWith("path=")).slice(5)).slice(1);
      const at = args.find((arg) => arg.startsWith("versionDescriptor.version=")).slice(26);
      if (path === "image.png") return json({ content: "iVBORw0K", contentMetadata: { isBinary: true } });
      const text = TEXTS[`${path}@${at}`];
      return text === undefined ? { exitCode: 1, stderr: "ERROR: TF401174: The item could not be found." } : json({ content: text, contentMetadata: {} });
    }
    if (resource === "blobs") return { stdout: "", zip: ZIP };
  }
  return { exitCode: 1, stderr: `ERROR: not recorded: ${args.join(" ")}` };
};

/** Temporary files differ from run to run. */
const steady = (args) => args.map((arg) => arg.replace(/^((?:--[a-z]+=)?@?)\/.*\/t3-azure-[a-z]+-[^/]+\//, "$1<tmp>/"));

const project = (over = {}) => ({
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "dev.azure.com/acme/platform/_git/web",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: REMOTE },
    provider: "azure-devops",
    owner: "acme",
    name: "web",
    displayName: "acme/platform/_git/web",
  },
  scripts: [],
  ...over,
});

const output = (reply) => ({
  exitCode: reply.exitCode ?? 0,
  stdout: reply.stdout ?? "",
  stderr: reply.stderr ?? "",
  stdoutTruncated: false,
  stderrTruncated: false,
});

const { VcsProcessExitError, VcsProcessSpawnError } = await file("packages/contracts/src/vcs.ts");
const PlatformError = await pkg("effect/PlatformError");

/**
 * The host of one Azure DevOps. `change(args)` stands in for some of its
 * answers; `missing` is a machine without `az`.
 */
const host = ({ change, missing, git = {} } = {}) => {
  let asked = [];
  const run = (input) =>
    Effect.suspend(() => {
      if (input.command === "git") {
        return Effect.succeed(output({ stdout: `origin\t${REMOTE} (fetch)\norigin\t${REMOTE} (push)\n` }));
      }
      const context = { operation: input.operation, command: input.command, cwd: input.cwd, argumentCount: input.args.length };
      if (missing) {
        return Effect.fail(
          new VcsProcessSpawnError({
            ...context,
            cause: PlatformError.systemError({ _tag: "NotFound", module: "ChildProcess", method: "spawn", pathOrDescriptor: "az", syscall: "spawn" }),
          }),
        );
      }
      const args = [...input.args];
      const reply = change?.(args) ?? answer(args);
      const out = after(args, "--out-file");
      if (reply.zip !== undefined && out !== undefined) NodeFS.writeFileSync(out, reply.zip);
      asked.push({
        args: steady(args),
        stdin: input.stdin ?? null,
        reply: {
          ...(reply.exitCode === undefined ? {} : { exitCode: reply.exitCode }),
          stdout: reply.stdout ?? "",
          stderr: reply.stderr ?? "",
          ...(reply.zip === undefined ? {} : { zip: reply.zip.toString("base64") }),
        },
      });
      if ((reply.exitCode ?? 0) !== 0 && !input.allowNonZeroExit) {
        const kind = input.classifyFailure?.(reply.stderr) ?? "command-failed";
        return Effect.fail(
          VcsProcessExitError.fromProcessExit(context, { exitCode: reply.exitCode, stderr: reply.stderr, stderrTruncated: false }, kind),
        );
      }
      return Effect.succeed(output(reply));
    });
  return {
    layer: TestHost.layer({ process: { run }, git }),
    taken: () => {
      const now = asked;
      asked = [];
      return now;
    },
  };
};

const outcome = (effect) =>
  effect.pipe(
    Effect.match({
      onSuccess: (ok) => ({ ok: ok === undefined ? null : JSON.parse(JSON.stringify(ok)) }),
      onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
    }),
  );

const pages = (options) => {
  const scripted = host(options);
  const cli = Cli.layer.pipe(Layer.provide(scripted.layer), Layer.provide(NodeServices.layer));
  const pullCli = PullCli.layer.pipe(Layer.provide(cli), Layer.provide(NodeServices.layer));
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const provider = yield* Provider.make;
      return Service.layer.pipe(
        Layer.provide(Layer.succeed(Registry.PullRequestProviderRegistry, Registry.fromProviders([provider]))),
      );
    }),
  );
  const runtime = ManagedRuntime.make(
    service.pipe(
      Layer.provide(pullCli),
      Layer.provide(NodeCrypto.layerDigest),
      Layer.provide(RateLimit.layer),
      Layer.provide(
        Layer.mock(Settings.ServerSettingsService)({
          getSettings: Effect.succeed(Contracts.DEFAULT_SERVER_SETTINGS),
          subscribeChanges: PubSub.unbounded().pipe(Effect.flatMap(PubSub.subscribe)),
        }),
      ),
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: () => Effect.succeed([project()]),
          getShell: () => Effect.succeed(Option.some(project())),
          topologyRevision: Effect.succeed(0),
        }),
      ),
      Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
      Layer.provide(
        Layer.mock(SourceControl.SourceControlProviderRegistry)({
          get: () => Effect.succeed({}),
          resolveHandle: () => Effect.die("no remote is unrecognized"),
        }),
      ),
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)(options?.viewed ?? { list: () => Effect.succeed([]) })),
      Layer.provide(
        Layer.succeed(ReadCache.PullRequestReadCache, {
          get: (_key, lookup) => lookup,
          invalidate: () => Effect.void,
        }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  return {
    call: (method, input, options) =>
      runtime.runPromise(
        Effect.gen(function* () {
          const pullRequests = yield* Service.PullRequestService;
          return yield* outcome(pullRequests[method](input, options));
        }),
      ),
    taken: scripted.taken,
    dispose: () => runtime.dispose(),
  };
};

const reference = { provider: "azure-devops", host: "dev.azure.com", projectId: "app", repository: "web", number: 4 };
const at = (number) => ({ ...reference, number });
const fresh = { bypassCache: true };
const file_ = { ...reference, changeType: "change", oldPath: "src/a.ts", newPath: "src/a.ts" };
const CASES = [
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "the merged ones", method: "list", input: { state: "merged" } },
  { name: "the closed ones", method: "list", input: { state: "closed" } },
  { name: "all of them", method: "list", input: { state: "all" } },
  { name: "two of them", method: "list", input: { state: "all", limit: 2 } },
  { name: "the next two", method: "list", input: { state: "all", limit: 2, cursors: { "dev.azure.com dev.azure.com/acme/platform/_git/web": "2026-07-03T10:00:00.1234567+00:00|2|3" } } },
  { name: "mine", method: "list", input: { state: "all", involvement: "authored" } },
  { name: "to review", method: "list", input: { state: "all", involvement: "reviewing" } },
  { name: "a search and filters", method: "list", input: { state: "open", query: "more", filters: { author: "bilal@acme.dev", draft: "hide", review: "approved", checks: "passing" } } },
  { name: "one pull request", method: "detail", input: reference },
  { name: "a draft with conflicts", method: "detail", input: at(3) },
  { name: "a merged one", method: "detail", input: at(5) },
  { name: "an abandoned one", method: "detail", input: at(6) },
  { name: "by its repository's path", method: "detail", input: { ...reference, repository: "acme/platform/_git/web" } },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  { name: "its changes from the third file", method: "diff", input: { ...reference, cursor: "2:2" } },
  { name: "an iteration that is gone", method: "diff", input: { ...reference, cursor: "7:0" } },
  { name: "both sides of a file", method: "diffFileContents", input: file_ },
  { name: "its checks", method: "checks", input: reference },
  { name: "its preview", method: "preview", input: at(5) },
  ...[3, 4, 5, 6].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: at(number), options: fresh })),
  { name: "one that is not there", method: "detail", input: at(9) },
];
const failing = (stderr, on = () => true) => (args) => (on(args) ? { exitCode: 1, stderr } : undefined);
const resource = (name) => (args) => after(args, "--resource") === name;
const policies = (args) => args[2] === "policy";
const FAILING = [
  { name: "no az, the list", method: "list", input: { state: "open" }, missing: true },
  { name: "no az, one", method: "detail", input: reference, missing: true },
  { name: "not signed in, the list", method: "list", input: { state: "open" }, change: failing("ERROR: Please run 'az login' to access your accounts.") },
  { name: "not signed in, one", method: "detail", input: reference, change: failing("ERROR: run `az devops login` first") },
  { name: "too many requests", method: "detail", input: reference, change: failing("ERROR: TF400733: throttled") },
  { name: "a failed list", method: "list", input: { state: "open" }, change: failing("ERROR: boom", (args) => args[2] === "list") },
  { name: "an unreadable list", method: "list", input: { state: "open" }, change: (args) => (args[2] === "list" ? { stdout: "{" } : undefined) },
  { name: "a token account", method: "list", input: { state: "open" }, change: failing("ERROR: no account", (args) => args[0] === "account") },
  { name: "policies refused", method: "detail", input: reference, change: failing("ERROR: boom", policies) },
  { name: "policies refused, the summary", method: "summary", input: reference, options: fresh, change: failing("ERROR: boom", policies) },
  { name: "policies refused, the checks", method: "checks", input: reference, change: failing("ERROR: boom", policies) },
  { name: "one bad policy", method: "checks", input: reference, change: (args) => (policies(args) ? json([policy(), { status: 4 }]) : undefined) },
  { name: "labels refused", method: "detail", input: reference, change: failing("ERROR: boom", resource("pullRequestLabels")) },
  { name: "iterations refused", method: "detail", input: reference, change: failing("ERROR: boom", resource("pullRequestIterations")) },
  { name: "changes refused", method: "detail", input: reference, change: failing("ERROR: boom", resource("pullRequestIterationChanges")) },
  { name: "threads refused", method: "activity", input: reference, change: failing("ERROR: boom", resource("pullRequestThreads")) },
  { name: "no iterations for the changes", method: "diff", input: reference, change: failing("ERROR: boom", resource("pullRequestIterations")) },
  { name: "blobs refused", method: "diff", input: reference, change: failing("ERROR: boom", resource("blobs")) },
  { name: "an unreadable archive", method: "diff", input: reference, change: (args) => (after(args, "--resource") === "blobs" ? { stdout: "", zip: Buffer.from("not a zip") } : undefined) },
];

// What changes a pull request, each against a server of its own.
const act = (name, action, more = {}, over = {}) => ({ name, method: "runAction", input: { ...reference, action, ...more }, ...over });
const update = (name, more, over = {}) => ({ name, method: "update", input: { ...reference, ...more }, ...over });
const ask = (name, names, requested, over = {}) => ({ name, method: "requestReviewers", input: { ...reference, reviewers: names.map((id) => ({ id, kind: "user" })), requested }, ...over });
const writing = (args) => args[2] === "update" || args[2] === "reviewer";
const WRITES = [
  act("merge", "merge"),
  act("squash", "merge", { mergeMethod: "squash" }),
  act("merge by a merge commit", "merge", { mergeMethod: "merge" }),
  act("rebase", "merge", { mergeMethod: "rebase" }),
  act("merge at the head read", "merge", { expectedHeadSha: sha("b") }),
  act("merge at a head that moved", "merge", { expectedHeadSha: sha("c") }),
  act("ready", "ready", { number: 3 }),
  act("back to draft", "draft"),
  act("abandon", "close"),
  act("reactivate", "reopen", { number: 6 }),
  act("complete when it can", "enable-auto-merge"),
  act("squash when it can", "enable-auto-merge", { mergeMethod: "squash" }),
  act("not when it can", "disable-auto-merge"),
  act("update the branch", "update-branch"),
  act("revert", "revert"),
  act("a stack", "merge", { stackNumber: 1 }),
  act("by rebase of the branch", "merge", { updateMethod: "rebase" }),
  act("merge refused", "merge", {}, { change: failing("ERROR: TF401181: The pull request cannot be edited.", writing) }),
  act("merge of one that is not there", "merge", { number: 9 }),
  act("merge with no az", "merge", {}, { missing: true }),
  update("a title", { title: "Better" }),
  update("a body", { body: "First line.\n\nSecond." }),
  update("an empty body", { body: "" }),
  update("both", { title: "-- leading dashes", body: "- a list" }),
  update("both from stdin", { title: "@title", body: "@body" }),
  update("one from stdin", { title: "Plain", body: "@body" }),
  update("nothing", {}),
  update("maintainer edits", { maintainerCanModify: true }),
  update("a refused title", { title: "No" }, { change: failing("ERROR: run `az login` first", writing) }),
  ask("ask two", ["bilal@acme.dev", "Zed Person"], true),
  ask("ask no longer", ["octo@acme.dev"], false),
  ask("a name that is an option", ["--help"], true),
  ask("asking refused", ["bilal@acme.dev"], true, { change: failing("ERROR: TF400733: throttled", writing) }),
  { name: "a comment", method: "comment", input: { ...reference, body: "Hello." } },
  { name: "a review", method: "submitReview", input: { ...reference, verdict: "approve", body: "", comments: [] } },
  { name: "labels", method: "setLabels", input: { ...reference, labels: ["release"], applied: true } },
];

const recorded = [];
const record = (test, said, asked) => {
  recorded.push({ name: test.name, method: test.method, input: test.input, answer: said, asked, ...(test.missing ? { missing: true } : {}) });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : `ok (${asked.length})`);
};

const upstream = pages();
for (const test of CASES) {
  record(test, await upstream.call(test.method, test.input, test.options), upstream.taken());
}
await upstream.dispose();
for (const test of FAILING) {
  const broken = pages({ change: test.change, missing: test.missing });
  record(test, await broken.call(test.method, test.input, test.options), broken.taken());
  await broken.dispose();
}

const writes = [];
for (const test of WRITES) {
  const own = pages({ change: test.change, missing: test.missing });
  const said = await own.call(test.method, test.input);
  writes.push({ name: test.name, method: test.method, input: test.input, answer: said, asked: own.taken(), ...(test.missing ? { missing: true } : {}) });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : `ok (${writes.at(-1).asked.length})`);
  await own.dispose();
}

// The branch's pull request, one by name, and a checkout.
const branches = [];
const checkoutGit = (ran, held) => {
  const note = (method, input, result) =>
    Effect.sync(() => {
      const { cwd: _cwd, operation: _operation, ...rest } = typeof input === "object" ? input : { input };
      ran.push([method, rest]);
      return result;
    });
  return {
    fetchRemoteBranch: (input) => note("fetchRemoteBranch", input),
    fetchRemoteTrackingBranch: (input) => note("fetchRemoteTrackingBranch", input),
    switchRef: (input) => note("switchRef", input, { refName: input.refName }),
    listLocalBranchNames: () => note("listLocalBranchNames", {}, held),
  };
};
const context = { remoteName: "origin", remoteUrl: REMOTE };
const BODY = "/tmp/t3-azure-body-x/body.md";
const ASKED_OF_A_BRANCH = [
  { name: "the open one of a branch", method: "listChangeRequests", input: { headSelector: "feature/4", state: "open", limit: 100 } },
  { name: "any of a branch", method: "listChangeRequests", input: { headSelector: "feature/5", state: "all", limit: 100 } },
  { name: "a merged branch has none open", method: "listChangeRequests", input: { headSelector: "feature/5", state: "open" } },
  { name: "a number", method: "getChangeRequest", input: { reference: "#4" } },
  { name: "an address", method: "getChangeRequest", input: { reference: "https://dev.azure.com/acme/platform/_git/web/pullrequest/5?_a=files" } },
  { name: "a missing number", method: "getChangeRequest", input: { reference: "9" } },
  { name: "not a number", method: "getChangeRequest", input: { reference: "--help" } },
  { name: "check out a branch of the repository", method: "checkoutChangeRequest", input: { reference: "4" }, held: ["main"] },
  { name: "check out one already held", method: "checkoutChangeRequest", input: { reference: "4" }, held: ["main", "feature/4"] },
  { name: "check out a fork's", method: "checkoutChangeRequest", input: { reference: "6" }, held: ["main"] },
  { name: "the default branch", method: "getDefaultBranch", input: {} },
  { name: "open one", method: "createChangeRequest", input: { baseRefName: "main", headSelector: "feature/9", title: "Add it", bodyFile: BODY } },
  { name: "open a draft of an owner's branch", method: "createChangeRequest", input: { baseRefName: "main", headSelector: "octo:feature/9", title: "-- Add it", bodyFile: BODY, draft: true } },
  { name: "open with names that read as files", method: "createChangeRequest", input: { baseRefName: "@base", headSelector: "@head", title: "@title", bodyFile: BODY } },
  { name: "opening refused", method: "createChangeRequest", input: { baseRefName: "main", headSelector: "feature/9", title: "Add it", bodyFile: BODY }, change: failing("ERROR: TF401179: An active pull request for the source and target branch already exists.") },
];
for (const test of ASKED_OF_A_BRANCH) {
  const ran = [];
  const scripted = host({ git: checkoutGit(ran, test.held ?? []), change: test.change });
  const cli = Cli.layer.pipe(Layer.provide(scripted.layer), Layer.provide(NodeServices.layer));
  const runtime = ManagedRuntime.make(Layer.mergeAll(cli, scripted.layer, NodeServices.layer));
  const said = await runtime.runPromise(
    Effect.gen(function* () {
      const provider = yield* SourceProvider.make;
      return yield* outcome(provider[test.method]({ cwd: "/work/app", context, ...test.input }));
    }),
  );
  await runtime.dispose();
  const { change: _change, ...told } = test;
  branches.push({ ...told, answer: said, asked: scripted.taken(), git: ran });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : "ok");
}

// Files ticked as viewed, which the server keeps for this host.
const scope = { provider: "azure-devops", host: "dev.azure.com", repository: "dev.azure.com/acme/platform/_git/web", number: 4, viewer: "octo@acme.dev" };
const mark = (path, revision) => ({ ...scope, path, revision });
const MARKS = [mark("src/a.ts", id("1")), mark("src/renamed.ts", id("6")), mark("src/gone.ts", ""), mark("lost.ts", null), mark("not-in-it.ts", id("9"))];
const seen = { method: "filesViewed", input: reference };
const tick = (files) => ({ method: "setFilesViewed", input: { ...reference, files } });
const unshown = (path) => ({ path, viewed: true });
const VIEWED = [
  { name: "ticked and unticked", steps: [tick([unshown("src/a.ts"), { path: "src/renamed.ts", viewed: true, revision: "abc1234" }, unshown("src/gone.ts"), unshown("not-in-it.ts")]), seen, tick([{ path: "src/a.ts", viewed: false }]), seen] },
  { name: "the head moved", marks: MARKS, steps: [seen] },
  { name: "the changes cannot be read", marks: MARKS, change: failing("ERROR: boom", resource("pullRequestIterationChanges")), steps: [seen, tick([unshown("new.ts")]), seen] },
  { name: "the reader cannot be told", change: failing("ERROR: Please run 'az login' to access your accounts.", (args) => args[0] === "account" || args.includes("--creator")), steps: [seen, tick([unshown("src/a.ts")])] },
];
const viewed = [];
for (const { change, marks = [], ...test } of VIEWED) {
  const rows = structuredClone(marks);
  const reader = pages({ change, viewed: tickStore(rows) });
  const steps = [];
  for (const step of test.steps) {
    const answered = await reader.call(step.method, step.input);
    if (answered.error) delete answered.error.cause;
    steps.push({ ...step, answer: answered });
    console.log(test.name, step.method, JSON.stringify(answered).slice(0, 300));
  }
  await reader.dispose();
  viewed.push({ name: test.name, marks, steps, rows, asked: reader.taken() });
}

writeExpected("azure", { pages: recorded, writes, branches, viewed });
