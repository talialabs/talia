// A Bitbucket for the walk: one repository with one open pull request, which
// keeps what is commented, approved and merged. The names are invented.

import { createServer } from "node:http";

export const BITBUCKET = {
  remote: "git@bitbucket.org:acme/web.git",
  token: "walk-token",
  row: "Widen the gate",
  body: "The gate is too narrow for the cart.",
  remark: "Is the hinge strong enough?",
  said: "A remark from the walk",
};

const REPO = "/2.0/repositories/acme/web";
const PULL = `${REPO}/pullrequests/4`;

const user = (nickname) => ({
  nickname,
  display_name: `${nickname} Person`,
  account_id: `id-${nickname}`,
  uuid: `{uuid-${nickname}}`,
});
const branch = (name, digit) => ({
  branch: { name },
  commit: { hash: digit.repeat(40) },
  repository: { full_name: "acme/web" },
});
const remark = (id, raw, nickname) => ({
  id,
  content: { raw },
  user: user(nickname),
  created_on: `2026-01-01T12:00:0${id}.000000+00:00`,
  deleted: false,
  pending: false,
  links: { html: { href: `https://bitbucket.org/acme/web/pull-requests/4#comment-${id}` } },
});

/** Listens on a port of this machine. `writes` has a line per change asked for. */
export async function serveBitbucket() {
  const writes = [];
  const comments = [remark(1, BITBUCKET.remark, "reviewer")];
  let state = "OPEN";
  let approved = false;

  const pull = () => ({
    id: 4,
    title: BITBUCKET.row,
    description: BITBUCKET.body,
    state,
    draft: false,
    author: user("author"),
    source: branch("feature/gate", "b"),
    destination: branch("main", "a"),
    created_on: "2026-01-01T00:00:00.000000+00:00",
    updated_on: "2026-01-02T00:00:00.000000+00:00",
    closed_on: state === "OPEN" ? null : "2026-01-03T00:00:00.000000+00:00",
    reviewers: [],
    participants: approved
      ? [{ user: user("walker"), role: "PARTICIPANT", approved: true, state: "approved" }]
      : [],
    links: { html: { href: "https://bitbucket.org/acme/web/pull-requests/4" } },
  });

  const read = (path, query) => {
    if (path === "/2.0/user") return user("walker");
    if (path === "/2.0/user/workspaces/acme/permissions/repositories") return { values: [{ permission: "write" }] };
    if (path === REPO) return { full_name: "acme/web", mainbranch: { name: "main" } };
    if (path === `${REPO}/pullrequests`) {
      const states = query.getAll("state");
      return { values: states.length === 0 || states.includes(state) ? [pull()] : [] };
    }
    if (path === PULL) return pull();
    if (path === `${PULL}/comments`) return { values: comments };
    if (path === `${PULL}/diff`) {
      return "diff --git a/gate.txt b/gate.txt\nindex 1111111..2222222 100644\n--- a/gate.txt\n+++ b/gate.txt\n@@ -1 +1 @@\n-narrow\n+wide\n";
    }
    if (path === `${PULL}/diffstat`) {
      return { values: [{ status: "modified", lines_added: 1, lines_removed: 1, new: { path: "gate.txt" }, old: { path: "gate.txt" } }] };
    }
    if ([`${PULL}/commits`, `${PULL}/statuses`, `${PULL}/conflicts`].includes(path)) return { values: [] };
    return undefined;
  };

  const write = (method, path, sent) => {
    if (method !== "POST") return undefined;
    if (path === `${PULL}/comments`) {
      comments.push(remark(comments.length + 1, sent.content.raw, "walker"));
      return comments.at(-1);
    }
    if (path === `${PULL}/approve`) {
      approved = true;
      return {};
    }
    if (path === `${PULL}/merge`) {
      state = "MERGED";
      return pull();
    }
    return undefined;
  };

  const server = createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const url = new URL(request.url, "http://bitbucket.invalid");
      let found;
      if (request.headers.authorization !== `Bearer ${BITBUCKET.token}`) {
        response.writeHead(401).end();
        return;
      }
      if (request.method === "GET") {
        found = read(url.pathname, url.searchParams);
      } else {
        const sent = Buffer.concat(chunks).toString();
        writes.push(`${request.method} ${url.pathname.slice(PULL.length)}`);
        found = write(request.method, url.pathname, sent === "" ? {} : JSON.parse(sent));
      }
      const text = typeof found === "string";
      response.writeHead(found === undefined ? 404 : 200, { "content-type": text ? "text/plain" : "application/json" });
      response.end(text ? found : JSON.stringify(found ?? { type: "error", error: { message: "Not found" } }));
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}/2.0`,
    writes,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}
