// Writes expected/pullwork.json: what the web app's own code writes into the composer for "Fix" and
// "Resolve" on a pull request, and which action a thread's pull request row offers, for made-up
// pull requests. Needs `. scripts/upstream-env.sh`, then `node pullwork.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
// The modules that are run where they lie have to have the web app's text.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "packages/client-runtime/src/sourceControlClients.ts",
  "packages/client-runtime/src/pullRequestActions.ts",
  "packages/client-runtime/src/composerEditor/inlineContextReferences.ts",
  "packages/shared/src/composerContextReferences.ts", "packages/shared/src/String.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const at = (path) => pathToFileURL(join(upstream, path)).href;

/** The top-level declarations of these names, cut out of a file of the web app. */
const cut = (source, names) =>
  names
    .map((name) => {
      const found = source.match(
        new RegExp(`^(?:export )?(?:async )?(?:function ${name}\\b[\\s\\S]*?\\n}\\n|(?:const|type|interface) ${name}\\b[^\\n]*;\\n)`, "m"),
      );
      if (found === null) throw new Error(`not found: ${name}`);
      return found[0].replace(/^(?!export)/, "export ");
    })
    .join("\n");

const dir = mkdtempSync(join(tmpdir(), "pullwork-"));
try {
  const logic = read("apps/web/src/components/pullRequest/pullRequestDetail.logic.ts");
  const records = read("apps/web/src/lib/composerContextRecords.ts");
  writeFileSync(
    join(dir, "logic.ts"),
    `import { sourceControlClients } from "${at("packages/client-runtime/src/sourceControlClients.ts")}";
import { canPerformPullRequestAction } from "${at("packages/client-runtime/src/pullRequestActions.ts")}";
import { graphemeCutIndex, trimCutPrefix } from "${at("packages/shared/src/String.ts")}";
import { stripInlineContextReferences } from "${at("packages/client-runtime/src/composerEditor/inlineContextReferences.ts")}";
const readableBody = () => null;
const inferReviewCommentFenceLanguage = () => "diff";
${cut(logic, [
      "isPullRequestConflicting", "classifyPullRequestChecks", "resolveThreadPanelPullRequestAction",
      "FINDING_LIMIT", "FINDING_BODY_MAX_LENGTH", "bounded", "boundedField", "terminologyForUrl",
      "reviewThreadText", "checkoutInstruction", "appendHandoff", "buildFixFindingsHandoff",
      "buildResolveConflictsPrompt", "pullRequestContextComment", "isPlainPullRequestContext",
    ])}`,
  );
  const logicModule = await import(pathToFileURL(join(dir, "logic.ts")).href);
  const { ensureInlineContextReferences } = await import(
    at("packages/client-runtime/src/composerEditor/inlineContextReferences.ts")
  );
  const { toKindScopedComposerContextId, sanitizeComposerContextLabel } = await import(
    at("packages/shared/src/composerContextReferences.ts")
  );
  const id = (comment) => toKindScopedComposerContextId("review-comment", comment.id);
  const label = (comment) => sanitizeComposerContextLabel(`#${comment.pullRequest.number}`, "review-comment");

  const urls = [
    "https://github.com/harbour/lighthouse/pull/12",
    "https://gitlab.com/harbour/lighthouse/-/merge_requests/12",
    "https://bitbucket.org/harbour/lighthouse/pull-requests/12",
    "https://git.example.invalid/a/b/c/-/merge_requests/12",
    "https://codeberg.org/harbour/lighthouse/pulls/12",
    "https://dev.azure.com/harbour/_git/lighthouse/pullrequest/12",
  ];
  const check = (name, status, description) => ({ name, status, description: description ?? null });
  const checkLists = [
    [],
    [check("build", "failure"), check("lint", "success")],
    [check("build", "cancelled", "Stopped  by\n someone"), check("e2e", "pending")],
    [check("a", "success"), check("b", "skipped"), check("c", "neutral")],
    [check("approve", "action-required")],
    Array.from({ length: 27 }, (_, n) => check(`shard ${n}`, "failure", `part ${n}`)),
  ];
  const titles = ["Keep the lamp lit", "  Two   spaces\nand a line ", "Ticks ` and [brackets]", "x".repeat(1200)];
  const chip = "[#12](t3-context://v1/review-comment/review-comment_pull-request-context_https_github.com_x)";
  const words = ["", "Look at this first.", "Line one   \n\nLine two  ", `${chip} `, "```\ncode\n```"];

  const prompts = [];
  for (const url of urls) {
    for (const [index, checks] of checkLists.entries()) {
      const input = {
        number: 12, title: titles[index % titles.length], url, headBranch: "lamp  wick",
        baseBranch: "main", state: "open", isDraft: index === 1, reviewThreads: [], comments: [],
        checks, commentsTruncated: false, inThisThread: true,
      };
      const fix = logicModule.buildFixFindingsHandoff(input);
      const resolve = logicModule.buildResolveConflictsPrompt(input);
      const comment = fix.reviewComments[0];
      prompts.push({
        input: { number: 12, title: input.title, url, head: input.headBranch, base: "main",
          draft: input.isDraft, checks },
        fix: fix.prompt,
        resolve,
        resolveNew: logicModule.buildResolveConflictsPrompt({ ...input, inThisThread: false }),
        record: {
          contextId: id(comment), label: label(comment), sectionId: comment.sectionId,
          sectionTitle: comment.sectionTitle, filePath: comment.filePath,
          rangeLabel: comment.rangeLabel, text: comment.text, pullRequest: comment.pullRequest,
        },
      });
    }
  }

  // What the composer holds after the hand-off, from what it held.
  const fix = logicModule.buildFixFindingsHandoff({
    number: 12, title: "Keep the lamp lit", url: urls[0], headBranch: "lamp", baseBranch: "main",
    state: "open", isDraft: false, reviewThreads: [], comments: [], checks: checkLists[1],
    commentsTruncated: false, inThisThread: true,
  });
  const resolve = { prompt: logicModule.buildResolveConflictsPrompt({
    number: 12, url: urls[0], headBranch: "lamp", baseBranch: "main", inThisThread: true,
  }) };
  const composer = [];
  for (const before of [...words, fix.prompt, `${resolve.prompt}  `, `Mine\n\n${resolve.prompt}`]) {
    for (const [kind, task] of [["fix", fix], ["resolve", resolve]]) {
      const next = logicModule.appendHandoff({ prompt: before, reviewComments: [] }, task);
      const after = ensureInlineContextReferences(
        next.prompt,
        next.reviewComments.map((comment) => ({
          kind: "review-comment", contextId: id(comment), label: label(comment),
        })),
      );
      composer.push({ before, kind, after });
    }
  }

  const subjects = [];
  for (const state of ["open", "closed", "merged"]) {
    for (const isDraft of [false, true]) {
      for (const mergeability of ["mergeable", "conflicting", "unknown"]) {
        for (const checks of checkLists.slice(0, 5)) {
          for (const actions of [["merge", "ready"], ["merge"], []]) {
            const detail = {
              state, isDraft, mergeability, checks,
              capabilities: { actions, mergeMethods: ["merge"] },
              viewerPermissions: { actions },
              mergeCapabilities: { merge: true },
            };
            subjects.push({ detail, action: logicModule.resolveThreadPanelPullRequestAction(detail) });
          }
        }
      }
    }
  }

  mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
  writeFileSync(
    join(import.meta.dirname, "expected/pullwork.json"),
    `${JSON.stringify({ prompts, composer, subjects })}\n`,
  );
  console.log(prompts.length, composer.length, subjects.length);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
