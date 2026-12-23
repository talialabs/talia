// Writes expected/copy-reference.json: what the web app's `thread.copyReference` copies, and under
// which title the palette lists it, for invented cases, from its own `copyThreadReference.ts` with
// the parts of the browser stubbed. Needs `. scripts/upstream-env.sh`, then `node copy-reference.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });
const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const found = readdirSync(store).find((name) => /^typescript@6\./.test(name));
const ts = createRequire(import.meta.url)(join(store, found, "node_modules/typescript"));

const load = (path, imports) => {
  const code = ts.transpileModule(read(path), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const module = { exports: {} };
  new Function("require", "module", "exports", code)(
    (name) => imports[name] ?? {},
    module,
    module.exports,
  );
  return module.exports;
};

const msg = (first, ...values) =>
  typeof first === "string"
    ? first
    : first.reduce((out, part, at) => {
        const value = values[at - 1];
        const text = typeof value === "object" && value !== null ? Object.values(value)[0] : value;
        return out + (text ?? "") + part;
      });
const gt = {
  msg,
  mSource: (text) => text,
  select: (values, choices) => choices[Object.values(values)[0]] ?? choices.other,
  getMessages: async () => (text) => text,
};
const path = load("packages/shared/src/path.ts", {});
const reference = load("packages/client-runtime/src/threadReference.ts", {
  "@t3tools/shared/composerContextReferences": {
    threadContextRecord: (_, title) => ({ title }),
  },
  "@t3tools/shared/threadLinks": { hostedThreadLink: (ref) => ref.link },
  "./threadPullRequests.ts": { resolveThreadCurrentPullRequestLink: (links) => links[0] ?? null },
  "gt-i18n": gt,
});
const copy = load("apps/web/src/lib/copyThreadReference.ts", {
  "@t3tools/client-runtime/environment": { scopeThreadRef: (_, id) => ({ link: `link:${id}` }) },
  "@t3tools/client-runtime/media-actions": load("packages/client-runtime/src/mediaActions.ts", {
    "@t3tools/shared/path": path,
  }),
  "@t3tools/client-runtime/source-control-clients": {
    sourceControlClients: {
      findByChangeRequestUrl: (url) =>
        url.includes("/-/merge_requests/")
          ? { changeRequest: { singular: "merge request" } }
          : undefined,
      get: () => ({ changeRequest: { singular: "pull request" } }),
    },
  },
  "@t3tools/client-runtime/thread-reference": reference,
  "@t3tools/shared/fileLinks": {
    resolvePathLinkTarget: (file, root) => (root === "" ? file : `${root}/${file}`),
  },
  "../components/pullRequest/changeRequestTerm": load(
    "apps/web/src/components/pullRequest/changeRequestTerm.ts",
    {},
  ),
  "gt-react": gt,
});

const HUB = "https://github.com/keeper/lamp/pull/12";
const LAB = "https://gitlab.com/keeper/lamp/-/merge_requests/4";
const surfaces = [
  { kind: "none" },
  { kind: "files", root: "/home/keeper/lamp" },
  { kind: "files", root: "C:\\Users\\keeper\\lamp" },
  { kind: "files", root: "" },
  { kind: "file", path: "src/beam.rs", root: "/home/keeper/lamp" },
  { kind: "file", path: "src/beam.rs", root: "C:\\Users\\keeper\\lamp" },
  { kind: "pull", url: HUB },
  { kind: "pull", url: LAB },
  { kind: "pull", url: "" },
  { kind: "issue", url: "https://github.com/keeper/lamp/issues/3" },
  { kind: "issue", url: "" },
  { kind: "browser", url: "http://localhost:5173/lamp" },
  { kind: "browser", url: "" },
  { kind: "commit", sha: "4f2a9c1e" },
  { kind: "side", id: "side" },
  { kind: "other" },
];
const links = [null, HUB, LAB];

const surfaceOf = (one) =>
  ({
    files: { kind: "files" },
    file: { kind: "file", relativePath: one.path },
    pull: { kind: "pull-request" },
    issue: { kind: "issue" },
    browser: { kind: "preview" },
    commit: { kind: "diff" },
    side: { kind: "thread", threadId: one.id },
    other: { kind: "terminal" },
  })[one.kind] ?? null;
const row = (target) => target && [target.paletteTitle, target.value, target.paletteSearchTerms];
const cases = [];
for (const surface of surfaces) {
  for (const pull of links) {
    const thread = {
      threadRef: { link: "link:open" },
      title: "Fix the lamp",
      pullRequests: pull === null ? [] : [{ url: pull }],
    };
    const target = copy.resolveActiveReferenceCopyTarget({
      activeSurface: surfaceOf(surface),
      browserUrl: surface.url,
      pullRequestUrl: surface.url,
      issueUrl: surface.url,
      workspaceRoot: surface.root,
      diffSelection: surface.sha ? { kind: "commit", sha: surface.sha } : null,
      panelEnvironmentId: "here",
      thread,
    });
    // The second row the palette has: the thread's own link, where the first copies something else.
    const own = copy.resolveActiveReferenceCopyTarget({
      activeSurface: null,
      thread: { threadRef: thread.threadRef, title: thread.title },
    });
    cases.push({
      surface,
      pull,
      rows: [row(target), own.value === target?.value ? null : row(own)],
    });
  }
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/copy-reference.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);
