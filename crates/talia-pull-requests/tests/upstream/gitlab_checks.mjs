// What a GitLab merge request's pipeline reads as: the checks of its page, of
// `pullRequests.checks` and of the list, and the fingerprint a watch reads.
// Projects and answers are invented.

import { answer, PATH, reference, request, serve } from "./gitlab.mjs";
import { writeExpected } from "./lib.mjs";

const GRAPHQL_FAILS = { fail: true };
const SIGNED_OUT = { signedOut: true };

const pipeline = (over = {}) => ({
  id: 900,
  project_id: 7,
  status: "running",
  source: "merge_request_event",
  web_url: "https://gitlab.com/acme/group/app/-/pipelines/900",
  ...over,
});

const job = (n, name, status, over = {}) => ({
  id: `gid://gitlab/Ci::Build/${n}`,
  name,
  status,
  allowFailure: false,
  retried: false,
  webPath: `/acme/group/app/-/jobs/${n}`,
  detailedStatus: { label: status.toLowerCase(), detailsPath: `/acme/group/app/-/jobs/${n}` },
  downstreamPipeline: null,
  ...over,
});
const stage = (name, status, jobs, more = false) => ({
  name,
  status,
  detailedStatus: { label: `${status.toLowerCase()} stage`, detailsPath: `/acme/group/app/-/pipelines/900#${name}` },
  jobs: { nodes: jobs, pageInfo: { hasNextPage: more } },
});
const stages = (nodes, { more = false, project = "gid://gitlab/Project/7", errors } = {}) => ({
  ...(errors === undefined ? {} : { errors }),
  data: {
    project: {
      mergeRequest: {
        headPipeline: {
          path: "/acme/group/app/-/pipelines/900",
          project: { id: project },
          stages: { nodes, pageInfo: { hasNextPage: more } },
        },
      },
    },
  },
});

const EVERY_STATE = stages([
  stage("build", "SUCCESS", [
    job(1, "compile", "SUCCESS"),
    job(2, "flaky", "FAILED", { retried: true }),
    job(3, "flaky", "RUNNING"),
  ]),
  stage("test", "FAILED", [
    job(4, "unit", "FAILED"),
    job(5, "allowed", "FAILED", { allowFailure: true }),
    job(6, "stopped", "CANCELED"),
    job(7, "stopped-allowed", "CANCELING", { allowFailure: true }),
    job(8, "by-hand", "MANUAL"),
    job(9, "left-out", "SKIPPED"),
    job(10, "queued", "CREATED"),
    job(11, "new-to-us", "WARPING"),
  ]),
  stage("outside", "SUCCESS", [
    job(12, "external", "SUCCESS", {
      id: "gid://gitlab/GenericCommitStatus/12",
      webPath: null,
      detailedStatus: { label: null, detailsPath: "https://ci.example.test/run/12" },
    }),
    job(13, "trigger", "SUCCESS", {
      id: "gid://gitlab/Ci::Bridge/13",
      downstreamPipeline: { status: "FAILED", path: "/acme/group/other/-/pipelines/5" },
    }),
    job(14, "nowhere", "SUCCESS", { webPath: null, detailedStatus: null }),
  ]),
  stage("many", "RUNNING", [job(15, "one", "SUCCESS")], true),
  stage("empty", "MANUAL", []),
]);

const BRIDGES = [
  { name: "deploy", allow_failure: false, downstream_pipeline: pipeline({ id: 5, status: "failed", web_url: "https://gitlab.com/acme/group/other/-/pipelines/5" }) },
  { name: "docs", allow_failure: true, downstream_pipeline: pipeline({ id: 6, status: "failed", web_url: null }) },
  { name: "not-started", allow_failure: false, downstream_pipeline: null },
];

const page = (name, glab) => ({ name, method: "detail", input: reference, glab });
const DETAILS = [
  page("one check a job, in every state", { head: pipeline(), stages: EVERY_STATE }),
  page("a branch's pipeline, of which GitLab shows no stages", { head: pipeline({ status: "success", source: "push" }), stages: stages([]), bridges: [] }),
  page("stages that are not all there", { head: pipeline({ status: "failed" }), stages: stages([stage("build", "SUCCESS", [job(1, "compile", "SUCCESS")])], { more: true }), bridges: BRIDGES }),
  page("stages with errors", { head: pipeline(), stages: stages([stage("build", "SUCCESS", [job(1, "compile", "SUCCESS")])], { errors: [{ message: "no" }] }), bridges: BRIDGES }),
  page("a stage read GitLab does not answer", { head: pipeline({ status: "success" }), stages: GRAPHQL_FAILS, bridges: BRIDGES }),
  page("a fork's pipeline", { head: pipeline({ project_id: 99, status: "manual" }), stages: GRAPHQL_FAILS, bridges: BRIDGES }),
  page("a full page of started pipelines", { head: pipeline(), stages: GRAPHQL_FAILS, bridges: Array.from({ length: 100 }, () => BRIDGES[0]) }),
  page("started pipelines GitLab does not answer", { head: pipeline({ status: "canceled" }), stages: GRAPHQL_FAILS, bridges: { fail: true } }),
  page("a pipeline without its project", { head: pipeline({ project_id: null, status: "skipped" }) }),
  page("no pipeline", { head: null }),
  page("signed out at the stages", { head: pipeline(), stages: SIGNED_OUT }),
  page("signed out at the started pipelines", { head: pipeline(), stages: GRAPHQL_FAILS, bridges: SIGNED_OUT }),
];

const CHECKS = [
  { name: "the checks alone", method: "checks", input: reference, glab: { head: pipeline(), stages: EVERY_STATE } },
  { name: "the checks of a merged one", method: "checks", input: reference, glab: { head: pipeline({ status: "success" }), stages: GRAPHQL_FAILS, bridges: [], over: { state: "merged" } } },
  { name: "the checks of one that is not there", method: "checks", input: reference, glab: { missing: true } },
  { name: "the checks, signed out", method: "checks", input: reference, glab: { signedOut: true } },
];

const bridge = (name, status, downstream) => ({ name, status, downstreamPipeline: downstream });
const print = (over = {}) => ({
  data: {
    project: {
      mergeRequest: {
        state: "opened",
        mergeStatusEnum: "CAN_BE_MERGED",
        detailedMergeStatus: "CI_STILL_RUNNING",
        conflicts: false,
        diffHeadSha: "b".repeat(40),
        userPermissions: { updateMergeRequest: true },
        headPipeline: {
          id: "gid://gitlab/Ci::Pipeline/900",
          status: "RUNNING",
          succeeded: { count: 3 },
          failed: { count: 0 },
          stopped: { count: 1 },
          jobs: {
            pageInfo: { hasNextPage: false },
            nodes: [bridge("zeta", "SUCCESS", { id: "gid://gitlab/Ci::Pipeline/2", status: "FAILED" }), null, bridge("alpha", "CREATED", null)],
          },
        },
        userNotesCount: 4,
        notes: {
          nodes: [
            { lastEditedAt: "2026-01-02T00:00:00Z", lastEditedBy: { username: "a" }, resolved: false },
            { lastEditedAt: "2026-01-05T00:00:00Z", lastEditedBy: { username: "a" }, resolved: true },
            { lastEditedAt: "2026-01-06T00:00:00Z", lastEditedBy: null, resolved: false },
            { lastEditedAt: "2026-01-03T00:00:00Z", lastEditedBy: { username: "b" }, resolved: null },
            null,
          ],
        },
        ...over,
      },
    },
  },
});
const counted = (failed, hasNextPage) => ({
  id: "gid://gitlab/Ci::Pipeline/900",
  status: "RUNNING",
  succeeded: null,
  failed: { count: failed },
  stopped: null,
  jobs: { pageInfo: { hasNextPage }, nodes: [] },
});
const watched = (name, fingerprint) => ({ name, method: "watchFingerprint", input: reference, glab: { fingerprint } });
const PRINTS = [
  watched("a running pipeline", print()),
  watched("no pipeline and no comment count", print({ headPipeline: null, userNotesCount: null, notes: { nodes: [] } })),
  watched("not yet known to merge", print({ mergeStatusEnum: "CHECKING" })),
  watched("not yet known to merge, to who cannot update it", print({ mergeStatusEnum: "UNCHECKED", userPermissions: { updateMergeRequest: false } })),
  watched("not yet known to merge, with conflicts", print({ mergeStatusEnum: null, detailedMergeStatus: null, conflicts: true, diffHeadSha: null })),
  watched("more jobs than GitLab counts", print({ headPipeline: counted(1001, false) })),
  watched("as many jobs as GitLab counts", print({ headPipeline: counted(1000, false) })),
  watched("more started pipelines than one page", print({ headPipeline: counted(0, true) })),
  watched("no merge request", { data: { project: { mergeRequest: null } } }),
  watched("no project", { data: { project: null } }),
  watched("an answer of another shape", print({ userPermissions: undefined })),
  watched("a failed read", GRAPHQL_FAILS),
];

const STATUSES = ["SUCCESS", "FAILED", "CANCELED", "CANCELING", "SKIPPED", "MANUAL", "CREATED", "PENDING", "RUNNING", "PREPARING", "SCHEDULED", "WAITING_FOR_RESOURCE", "WAITING_FOR_CALLBACK", null];
const LIST = [{ name: "a list of every state", method: "list", input: { state: "open" }, glab: { statuses: STATUSES } }];

const answering = (glab) => (args, stdin) => {
  if (glab.signedOut) return SIGNED_OUT;
  const path = args.find((each, at) => at > 0 && each.startsWith("projects/")) ?? "";
  if (glab.statuses !== undefined && path.startsWith(`${PATH}/merge_requests?`)) {
    return glab.statuses.map((_, at) => request(at + 1));
  }
  if (/\/pipelines\/900\/bridges\?/.test(path)) return glab.bridges;
  if (/merge_requests\/\d+(\?|$)/.test(path)) {
    return glab.missing ? { fail: true } : request(4, { head_pipeline: glab.head, ...glab.over });
  }
  if (stdin !== undefined) {
    const { query } = JSON.parse(stdin);
    if (query.includes("stages(first")) return glab.stages;
    if (query.includes("userNotesCount")) return glab.fingerprint;
    if (glab.statuses !== undefined && query.includes("headPipeline")) {
      const nodes = glab.statuses.map((status, at) => ({ iid: String(at + 1), headPipeline: status === null ? null : { status } }));
      return { data: { project: { mergeRequests: { nodes } } } };
    }
  }
  return answer(args, stdin);
};

const kept = (method, said) => {
  if (said.ok === undefined || said.ok === null) return said;
  if (method === "detail" || method === "checks") return { ok: { state: said.ok.state, checks: said.ok.checks } };
  if (method === "list") {
    return { ok: said.ok.entries.map((entry) => ({ number: entry.number, checksState: entry.checksState ?? null })) };
  }
  return said;
};

const recorded = [];
for (const test of [...DETAILS, ...CHECKS, ...PRINTS, ...LIST]) {
  // A server of its own: nothing is answered from an earlier case.
  const upstream = serve(answering(test.glab));
  const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input));
  const asked = upstream.taken();
  await upstream.dispose();
  // What `glab` was asked and said, which talia is asked and told again.
  delete test.glab;
  recorded.push({
    ...test,
    answer: kept(test.method, said),
    asked,
  });
  console.log(test.name, JSON.stringify(said.error ?? "ok").slice(0, 200));
}
writeExpected("gitlab_checks", recorded);
