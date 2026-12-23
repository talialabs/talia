// The sessions OpenCode 2 is asked for a title, a branch name or a commit
// message in. Each asks to read a file, and answers once that is refused.

const SAID = {
  generateThreadTitle: { title: "A title by OpenCode 2", needsRefinement: false },
  generateBranchName: { branch: "a-branch-by-opencode" },
  generateCommitMessage: { subject: "A commit by OpenCode 2", body: "" },
  generatePrContent: { title: "A pull request by OpenCode 2", body: "" },
};

const sessions = new Map();
const refused = new Map();
let sequence = 0;

/** Answers a request about such a session; `false` for any other. */
export function textRoute(method, path, raw, response, listeners) {
  const body = raw ? JSON.parse(raw, (_, value) => value ?? undefined) : {};
  const json = (value) => response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(value));
  const none = () => response.writeHead(204).end();
  const tell = (sessionID, type, data) => {
    sequence += 1;
    const event = {
      id: `evt_text${String(sequence).padStart(4, "0")}`,
      created: Date.now(),
      type,
      data: { sessionID, ...data },
      durable: { aggregateID: sessionID, seq: sequence, version: 1 },
    };
    for (const listener of listeners) listener.write(`data: ${JSON.stringify(event)}\n\n`);
  };

  if (method === "POST" && path === "/api/session" && body.title?.startsWith("T3 Code ")) {
    const id = `ses_text${sessions.size + 1}`;
    sessions.set(id, body.title.slice("T3 Code ".length));
    const now = Date.now();
    json({
      data: {
        id,
        projectID: "global",
        title: body.title,
        model: body.model,
        cost: 0,
        tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
        time: { created: now, updated: now },
        location: body.location,
      },
    });
    return true;
  }
  const [, id, rest = ""] = /^\/api\/session\/(ses_text\d+)(\/.*)?$/.exec(path) ?? [];
  if (!sessions.has(id)) return false;
  if (method === "POST" && rest === "/prompt") {
    const request = `per_${id}`;
    const answer = new Promise((resolve) => refused.set(request, resolve));
    json({
      data: { id: "msg_text", sessionID: id, time: { created: Date.now() }, type: "user", payload: { text: body.text }, delivery: "steer" },
    });
    setTimeout(() => tell(id, "permission.asked", { id: request, action: "read", resources: ["README.md"] }), 30);
    answer.then((decision) => {
      const text = decision === "reject" ? JSON.stringify(SAID[sessions.get(id)]) : "I read it.";
      tell(id, "session.text.ended", { assistantMessageID: "msg_reply", ordinal: 0, text });
      tell(id, "session.execution.succeeded", {});
    });
  } else if (method === "POST" && rest.startsWith("/permission/")) {
    refused.get(rest.split("/")[2])?.(body.decision);
    none();
  } else {
    none();
  }
  return true;
}
