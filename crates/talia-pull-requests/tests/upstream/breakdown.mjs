// How upstream sorts a pull request's lines into code, tests, mocks, generated
// files and prose (`changeBreakdown`): the kind of each of a list of paths,
// and the answers over GitHub's pages of files. Everything is invented.

import { file, writeExpected } from "./lib.mjs";
import { graphql, project, serve } from "./service.mjs";

const { classifyChangedFile } = await file("packages/shared/src/changedFileKind.ts");

const paths = [
  "src/main.rs", "README.md", "readme", "LICENSE", "docs/guide.MDX", "notes.txt", "requirements.txt",
  "dev-requirements.txt", "requirements-dev.txt", "constraints-ci.txt", "CMakeLists.txt", "robots.txt",
  "deps/requirements/base.txt", "a/b/CHANGELOG", "Cargo.lock", "Cargo.toml", "pnpm-lock.yaml", "go.sum",
  "src/zz_generated.deepcopy.go", "api.generated.ts", "routeTree.gen.ts", "lib/model.freezed.dart",
  "Form.designer.cs", "View.g.i.cs", "api.pb.go", "api.pb.gw.go", "Api.grpc.swift", "a.pbgrpc.dart",
  "x_pb2.py", "x_pb2_grpc.pyi", "x_pb.d.ts", "x.pb.h", "app.min.js", "app.css.map", "index.d.mts.map",
  "__generated__/a.ts", "src/Generated/a.ts", "convex/_generated/api.js", "generated.ts",
  "a.snap", "user.mock.ts", "db.fixtures.json", "MockClock.ts", "Mockup.ts", "mocks.ts", "fake_store.go",
  "stubs.py", "testdata/a.json", "src/__mocks__/fs.js", "Fixtures/a.txt",
  "app.test.ts", "app.spec.tsx", "login.e2e.ts", "x.eval.ts", "Button.stories.tsx", "types.test-d.ts",
  "flow.cy.js", "store_test.go", "store_tests.rs", "user_spec.rb", "test_app.py", "tests.py",
  "conftest.py", "vitest.setup.ts", "FooTest.java", "Latest.java", "FooSpec.scala", "UserTests.swift",
  "test.js", "spec.ts", "test.py", "e2e/run.sh", "src/Tests/a.cs", "__tests__/a.ts", "specs/readme.md",
  "contest.py", "protest.ts", "testing/a.ts", "attest/a.go", "src\\tests\\a.ts",
];
writeExpected("kinds", paths.map((path) => [path, classifyChangedFile(path)]));

const projects = [project("app", "Acme/App")];
const ref = { projectId: "app", repository: "Acme/App", number: 7 };
const changed = (path, additions, deletions) => ({ path, additions, deletions });
const page = (nodes, next = null) => ({
  repository: { pullRequest: { files: { pageInfo: { hasNextPage: next !== null, endCursor: next }, nodes } } },
});
const pages = (answers) => (request) => {
  const found = answers[request.body?.variables?.after ?? ""];
  return found === undefined ? { status: 404, body: { message: "Not Found" } } : graphql(found);
};
const endless = (request) => {
  const at = Number(request.body?.variables?.after ?? 0);
  return graphql(page([changed(`src/${at}.rs`, 1, 0)], String(at + 1)));
};

const cases = [
  ["one page of files", pages({ "": page([changed("src/a.rs", 3, 1), changed("src/a.test.ts", 5, 0), changed("README.md", 2, 2), changed("Cargo.lock", 40, 4), changed("", 9, 9)]) })],
  ["two pages", pages({ "": page([changed("src/a.rs", 3, 1)], "next"), next: page([changed("src/b.rs", 4, 0), changed("user.mock.ts", 1, 1)]) })],
  ["more files than are read", endless],
  ["a cursor that does not move", pages({ "": page([changed("src/a.rs", 1, 0)], "same"), same: page([changed("src/b.rs", 1, 0)], "same") })],
  ["a pull request that is not there", () => ({ body: { data: { rateLimit: { cost: 1 }, repository: { pullRequest: null } }, errors: [{ type: "NOT_FOUND", path: ["repository", "pullRequest"], message: "Could not resolve to a PullRequest with the number of 7." }] } })],
];

const recorded = [];
for (const [name, answer] of cases) {
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests.changeBreakdown(ref));
  recorded.push({ name, input: ref, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}
writeExpected("breakdown", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
