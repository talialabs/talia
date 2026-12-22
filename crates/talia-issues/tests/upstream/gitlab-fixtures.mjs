// What the invented GitLab answers `glab api`. No real project or person.

const HOST = "https://gitlab.com";

const user = (id, username, over = {}) => ({ id, username, name: `${username} Name`, avatar_url: `${HOST}/a/${username}.png`, ...over });
const ada = user(1, "ada");
const bob = user(2, "bob", { name: " ", avatar_url: null });

const issue = (iid, over = {}) => ({
  iid,
  title: `Issue ${iid}`,
  web_url: `${HOST}/acme/group/app/-/issues/${iid}`,
  description: `Body ${iid}.`,
  author: ada,
  state: "opened",
  created_at: "2026-03-01T10:00:00.000Z",
  updated_at: `2026-03-0${iid % 9}T10:00:00.000Z`,
  closed_at: null,
  assignees: [bob],
  labels: [{ name: "bug", color: "#eb5757", description: " Broken " }, "UI", " "],
  user_notes_count: 3,
  ...over,
});

const closed = issue(8, { state: "closed", closed_at: "2026-03-08T12:00:00.000Z", author: null, assignees: null, labels: null, user_notes_count: null });

const note = (id, body, over = {}) => ({ id, body, author: bob, created_at: `2026-03-02T10:00:${String(id % 60).padStart(2, "0")}.000Z`, system: false, ...over });
const system = (id, body) => note(id, body, { system: true, author: ada });

const comments = [note(102, "Second"), note(101, "First", { author: null }), { id: "broken" }];

const activity = [
  system(201, "closed"),
  system(202, "reopened"),
  system(203, "assigned to @ada and @bob"),
  system(204, "unassigned @ada"),
  system(205, "mentioned in merge request !4"),
  system(206, "mentioned in issue other#9"),
  system(207, "mentioned in issue far/away#12"),
  system(208, "mentioned in commit abc"),
  system(209, "<p>changed title from <code class=\"idiff\">Old</code> to <code class=\"idiff\">New &amp; <span>better</span> &lt;one&gt;</code></p>"),
  system(210, "changed title from **Say {-the old-} thing** to **Say {+the new+} thing**"),
  system(211, "changed title somehow"),
  system(212, "added 1 commit"),
];

const award = (id, name, who) => ({ id, name, user: { username: who } });
const awards = [award(1, "thumbsup", "ada"), award(2, "thumbsup", "octo"), award(3, "tada", "bob"), award(4, "unicorn", "bob"), award(5, "heart", " ")];

const mergeRequest = (iid, over = {}) => ({
  iid,
  title: `Merge ${iid}`,
  web_url: `${HOST}/acme/group/app/-/merge_requests/${iid}`,
  state: "opened",
  draft: false,
  references: { full: `acme/group/app!${iid}` },
  ...over,
});

const noteAwards = {
  data: {
    currentUser: { username: "octo" },
    project: {
      mergeRequest: {
        notes: {
          pageInfo: { hasNextPage: true, endCursor: "awards-2" },
          nodes: [
            { id: "gid://gitlab/Note/101", awardEmoji: { nodes: [{ name: "rocket", user: { username: "octo" } }, { name: "eyes", user: { username: "ada" } }] } },
            { id: "gid://gitlab/Note/102", awardEmoji: { nodes: [] } },
            null,
          ],
        },
      },
    },
  },
};

const big = { big: true };

const ok = (body) => ({ body });
const paged = (body, next) => ({ body, next });
const fail = (stderr) => ({ stderr, code: 1 });

/** `args` as `glab` got them; the answer before it is written out. */
export function glab(args, stdin) {
  const [, path] = args;
  const method = args.includes("--method") ? args[args.indexOf("--method") + 1] : "GET";
  const [route, search = ""] = path.split("?");
  const params = new URLSearchParams(search);
  const body = stdin ? JSON.parse(stdin) : undefined;

  if (path === "user") return ok({ username: "octo" });
  if (path === "graphql") {
    if (body.variables.iid === "9") return fail("GraphQL: Field 'awardEmoji' doesn't exist on type 'Note'");
    return ok(noteAwards);
  }
  if (route === "users") {
    return ok(params.get("username") === "alan" ? [user(5, "alan")] : []);
  }

  const match = /^projects\/([^/]+)\/(.*)$/.exec(route);
  if (match === null) return fail("404 Not Found (HTTP 404)");
  const project = decodeURIComponent(match[1]);
  const rest = match[2];

  if (rest === "issues" && method === "GET") {
    if (params.has("iids[]")) {
      const asked = params.getAll("iids[]");
      if (params.get("scope") === "all") {
        if (asked.includes("90") && asked.length > 1) return big;
        if (asked.includes("90")) return big;
        return ok([...asked.map((iid) => issue(Number(iid))), issue(55)]);
      }
      switch (asked[0]) {
        case "404":
          return ok([]);
        case "401":
          return fail("GET https://gitlab.com/api/v4: 401 {message: 401 Unauthorized}. Try glab auth login");
        case "429":
          return fail("GET https://gitlab.com/api/v4: HTTP 429 Too Many Requests");
        case "500":
          return ok("<html>broken</html>");
        case "8":
          return ok([closed]);
        default:
          return ok([issue(Number(asked[0]), Number(asked[0]) === 9 ? { user_notes_count: 0, description: null } : {})]);
      }
    }
    switch (params.get("search")) {
      case "explode":
        return fail("something went wrong");
      case "limit":
        return fail("API rate limit exceeded");
      case "signed out":
        return fail("oauth2: invalid_grant");
      case "gone":
        return fail("404 Project Not Found (HTTP 404)");
      case "half":
        return ok([{ iid: 1 }, issue(3)]);
    }
    if (project === "team/tool") return ok([issue(2, { web_url: "https://gitlab.example.com/team/tool/-/issues/2", assignees: [user(3, "Octo")] })]);
    if (params.get("state") === "closed") return ok([closed, issue(6, { state: "closed", assignees: [user(4, "OCTO")] })]);
    return ok([issue(7), closed, { title: "no number" }]);
  }
  if (rest === "issues" && method === "POST") return ok(issue(10, { title: body.title }));
  if (rest === "templates/issues") return ok([{ key: "Bug report", name: "Bug report" }, { key: "feature", name: " " }, { key: " " }]);
  if (rest.startsWith("templates/issues/")) {
    const name = decodeURIComponent(rest.slice("templates/issues/".length));
    return ok(name === "feature" ? { content: null } : { name, content: "## Steps\n" });
  }
  if (rest === "labels") return ok([{ name: "bug", color: "#eb5757", description: "" }, { name: "UI" }, { color: "#000" }]);
  if (rest === "members/all") return ok([ada, bob, { username: "ghost" }]);

  const of = /^issues\/(\d+)(?:\/(.*))?$/.exec(rest);
  if (of === null) return fail("404 Not Found (HTTP 404)");
  const [, iid, part] = of;
  const page = Number(params.get("page") ?? "1");
  const none = iid === "9";
  switch (part) {
    case undefined:
      return ok({});
    case "notes":
      if (method === "POST") return ok({ id: 300 });
      if (params.get("activity_filter") === "only_activity") {
        if (none) return paged([], null);
        return page === 1 ? paged(activity.slice(0, 6), 2) : paged(activity.slice(6), null);
      }
      if (none) return ok([]);
      return page === 1 ? paged(comments, 2) : paged([note(90, "Older")], null);
    case "resource_label_events":
      return paged(
        none
          ? []
          : [
              { id: 1, action: "add", created_at: "2026-03-02T10:00:30.000Z", user: ada, label: { name: "bug" } },
              { id: 2, action: "remove", created_at: "2026-03-02T09:00:00.000Z", user: null, label: null },
              { id: 3, action: "other", created_at: "2026-03-02T09:00:00.000Z" },
            ],
        null,
      );
    case "resource_state_events":
      return ok(none ? [] : [{ id: 7, state: "closed", created_at: "2026-03-02T11:00:00.000Z", user: bob }, { id: 8, state: "merged", created_at: "2026-03-02T11:00:00.000Z" }]);
    case "closed_by":
      return ok(none ? [] : [mergeRequest(4, { state: "merged" })]);
    case "related_merge_requests":
      return ok(none ? [] : [mergeRequest(4), mergeRequest(5, { draft: undefined, work_in_progress: true, state: "closed" }), mergeRequest(6, { references: null })]);
    case "award_emoji":
      if (method !== "GET") return ok({});
      return page === 1 ? ok(none ? [] : awards) : ok([]);
    default:
      if (part.startsWith("award_emoji/") || part.endsWith("/award_emoji") || part.includes("/award_emoji/")) {
        return ok(method === "GET" ? (page === 1 ? [award(9, "heart", "ada")] : []) : {});
      }
      return fail("404 Not Found (HTTP 404)");
  }
}
