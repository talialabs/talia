// What the scenarios here share: the two repositories of a move, what a
// checkout holds, what went between the servers, and names for what differs from
// run to run.
import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync, readdirSync, readlinkSync } from "node:fs";
import path from "node:path";

/** Where both projects say they come from, so each side finds the other's. */
export const ORIGIN = "https://github.com/talia-test/project.git";

/** `git` in a sandbox's own environment. */
export const gitIn = (side, cwd, ...args) =>
  execFileSync("git", args, { cwd, env: side.sandbox.env, encoding: "utf8" });

/** Both projects are clones of one repository: the sandboxes make the same first commit. */
export function connect(side, cwd = side.sandbox.project) {
  gitIn(side, cwd, "remote", "add", "origin", ORIGIN);
  gitIn(side, cwd, "update-ref", "refs/remotes/origin/main", "HEAD");
}

/** Every file below `root` but `.git`, with its text, or what a link points to. */
export function files(root) {
  const found = {};
  const walk = (folder) => {
    for (const entry of readdirSync(path.join(root, folder), { withFileTypes: true })) {
      if (entry.name === ".git") continue;
      const name = folder ? `${folder}/${entry.name}` : entry.name;
      const full = path.join(root, name);
      if (entry.isDirectory()) walk(name);
      else if (entry.isSymbolicLink()) found[name] = { link: readlinkSync(full) };
      else {
        const executable = (lstatSync(full).mode & 0o111) !== 0;
        const text = readFileSync(full, "utf8");
        found[name] = executable ? { text, executable } : text;
      }
    }
  };
  walk("");
  return Object.fromEntries(Object.entries(found).sort(([a], [b]) => a.localeCompare(b)));
}

/** What a checkout holds, as git sees it. */
export function checkout(side, cwd) {
  const git = (...args) => gitIn(side, cwd, ...args).replace(/\n$/, "");
  return {
    branch: git("rev-parse", "--abbrev-ref", "HEAD"),
    status: git("status", "--porcelain=v1", "--untracked-files=all"),
    staged: git("diff", "--cached", "--name-status"),
    unstaged: git("diff", "--name-status"),
    log: git("log", "--format=%H %an <%ae> %s", "-n", "4"),
    files: files(cwd),
  };
}

/** The refs and worktrees of a repository. */
export function repository(side, cwd) {
  const git = (...args) => gitIn(side, cwd, ...args).replace(/\n$/, "");
  return {
    // The checkpoints of the turns are another feature's, and their names differ by run.
    refs: git("for-each-ref", "--format=%(refname) %(objectname)")
      .split("\n")
      .filter((line) => !line.startsWith("refs/t3/orchestration-v2/checkpoints/")),
    worktrees: git("worktree", "list", "--porcelain"),
  };
}

/** The data of an answer, JSON or server-sent events. */
const answerOf = (text) => {
  const data = text
    .split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.slice(5).trim())
    .join("");
  try {
    return JSON.parse(data || text);
  } catch {
    return text;
  }
};

const HEADERS = ["t3-mode-limit", "t3-sender-thread"];

/** The tool calls and uploads a proxy saw, in order. */
export function between(exchanges) {
  const seen = [];
  for (const exchange of exchanges) {
    const route = exchange.path.split("?")[0];
    if (route.startsWith("/api/attachments/upload/")) {
      seen.push({
        upload: {
          method: exchange.method,
          contentType: exchange.headers["content-type"],
          // The token in the address is all that lets it in.
          signedIn: "authorization" in exchange.headers || "cookie" in exchange.headers,
          status: exchange.status,
          answer: exchange.answer,
        },
      });
      continue;
    }
    if (route !== "/mcp" || exchange.method !== "POST") continue;
    let body;
    try {
      body = JSON.parse(exchange.body);
    } catch {
      continue;
    }
    if (body.method !== "tools/call") continue;
    const result = answerOf(exchange.answer)?.result;
    const text = result?.content?.find((part) => part.type === "text")?.text;
    let answer = result?.structuredContent;
    if (answer === undefined && text !== undefined) {
      try {
        answer = JSON.parse(text);
      } catch {
        answer = text;
      }
    }
    const headers = Object.fromEntries(HEADERS.flatMap((name) => (name in exchange.headers ? [[name, exchange.headers[name]]] : [])));
    seen.push({
      call: body.params.name,
      headers,
      arguments: body.params.arguments,
      refused: result?.isError === true,
      answer,
    });
  }
  return seen;
}

/**
 * Names for what differs from run to run, given in the order first met.
 * `known` are replaced first, longest first.
 */
export function namer(known) {
  const names = new Map();
  const counts = new Map();
  const nameOf = (value, kind) => {
    if (!names.has(value)) {
      const next = (counts.get(kind) ?? 0) + 1;
      counts.set(kind, next);
      names.set(value, `<${kind} ${next}>`);
    }
    return names.get(value);
  };
  const UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
  const normal = (text) => {
    for (const [value, name] of [...known].sort((a, b) => b[0].length - a[0].length)) {
      if (value) text = text.replaceAll(value, name);
    }
    return text
      .replaceAll(/\/api\/attachments\/upload\/[\w.-]+/g, "/api/attachments/upload/<token>")
      .replaceAll(/127\.0\.0\.1:\d+/g, "<address>")
      .replaceAll(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<time>")
      .replaceAll(/\b[0-9a-f]{40}\b/g, (sha) => nameOf(sha, "commit"))
      .replaceAll(new RegExp(UUID, "g"), (id) => nameOf(id, "id"))
      // Ids stand beside "%3A" in other ids, where no word boundary is.
      .replaceAll(/(?<![0-9a-f])[0-9a-f]{32}(?![0-9a-f])/g, (id) => nameOf(id, "hex"))
      // The end of a worktree's folder, and of a folder without a project.
      .replaceAll(/(?<![0-9a-f])[0-9a-f]{16}(?![0-9a-f])/g, (id) => nameOf(id, "folder"))
      .replaceAll(/\d{4}-\d\d-\d\d-([a-z-]+)-[0-9a-f]{8}(?![0-9a-f])/g, "<date>-$1-<folder>")
      // A second checkout of one name ends in the move's first eight characters.
      .replaceAll(/(worktrees\/project\/[\w-]+?)-[0-9a-f]{8}(?![0-9a-f])/g, "$1-<move>")
      .replaceAll(/\b[0-9a-f]{12}(?=\.bundle)/g, "<snapshot>")
      .replaceAll(/\b(?:left|right)-(?:thread|project|message|command)-\d+/g, (id) => nameOf(id, "own"));
  };
  const walk = (value, key) => {
    if (typeof value === "string") return normal(value);
    if (Array.isArray(value)) return value.map((item) => walk(item));
    if (value === null || typeof value !== "object") {
      if (typeof value === "number" && (key === "sizeBytes" || key === "expiresAt")) return "<number>";
      if (typeof value === "number" && /sequence/i.test(key ?? "")) return "<sequence>";
      return value;
    }
    return Object.fromEntries(Object.entries(value).map(([name, item]) => [normal(name), walk(item, name)]));
  };
  return walk;
}
