// A GitHub for the browser step of the pull requests page: it answers what the
// page's reads and writes ask with the replies recorded here, by the name of the
// request, whatever its variables. `asked` notes every request. `more` answers
// first, with a reply or `undefined`.

import { readFileSync } from "node:fs";
import http from "node:http";

const recorded = (file) => JSON.parse(readFileSync(new URL(`./expected/${file}.json`, import.meta.url), "utf8"));

/** The replies of one recorded case, by operation name or by REST path. */
const replies = (file, at = 0) => {
  const found = new Map();
  for (const { request, reply } of recorded(file)[at].exchanges) {
    const key = request.body?.operationName ?? `${request.method} ${request.path.split("?")[0]}`;
    if (!found.has(key)) found.set(key, reply.body);
  }
  return found;
};

export const PAGE = {
  row: "Change 7",
  title: "Add the thing",
  remark: "Remark IC_1",
  check: "lint it",
};

export async function servePage(socket, more = () => undefined) {
  const known = new Map([...replies("list"), ...replies("activity"), ...replies("detail"), ...replies("diff")]);
  const asked = [];
  // The files ticked so far, so that reading them again agrees with the writes.
  const ticked = new Set();
  const data = (value) => ({ data: { rateLimit: { cost: 1 }, ...value } });
  const answer = (method, path, body) => {
    const name = body?.operationName ?? `${method} ${path.split("?")[0]}`;
    asked.push(name);
    const own = more(name, body);
    if (own !== undefined) return own;
    if (name === "PullRequestFilesViewed") {
      return data({ repository: { pullRequest: { files: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [...ticked].map((file) => ({ path: file, viewerViewedState: "VIEWED" })) } } } });
    }
    if (name === "PullRequestStats") {
      const found = {};
      for (const key of Object.keys(body.variables)) {
        const alias = /^(_\d+_)number$/.exec(key)?.[1];
        if (alias !== undefined) found[`${alias}repository`] = { pullRequest: { additions: 12, deletions: 3 } };
      }
      return data(found);
    }
    if (name === "PullRequestsByHead") {
      const found = {};
      for (const key of Object.keys(body.variables)) {
        const alias = /^(_\d+_)head$/.exec(key)?.[1];
        if (alias !== undefined) found[`${alias}repository`] = { pullRequests: { nodes: [] } };
      }
      return data(found);
    }
    if (name === "ViewerPermissions") {
      return data({
        repository: {
          autoMergeAllowed: true,
          viewerPermission: "WRITE",
          pullRequest: { viewerCanUpdate: true, viewerDidAuthor: false, headRepository: { viewerPermission: "WRITE" } },
        },
      });
    }
    if (name === "PullRequestNodeId") return data({ repository: { pullRequest: { id: "PR_7" } } });
    if (name === "AddComment") return data({ addComment: null });
    if (name === "SetFileViewed") {
      if (body.variables._0_viewed) ticked.add(body.variables._0_path);
      else ticked.delete(body.variables._0_path);
      return data({ _0_markFileAsViewed: { clientMutationId: null } });
    }
    if (/\/(stacks|artifacts)$/.test(name)) return [];
    return known.get(name);
  };
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const text = Buffer.concat(chunks).toString();
      const body = answer(request.method, request.url, text === "" ? null : JSON.parse(text));
      response.writeHead(body === undefined ? 404 : 200, { "content-type": "application/json" });
      response.end(typeof body === "string" ? body : JSON.stringify(body ?? { message: "Not Found" }));
    });
  });
  await new Promise((done) => server.listen(socket, done));
  return {
    asked,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}
