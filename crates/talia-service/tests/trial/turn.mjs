// Makes a thread and sends a message whose turn waits for ever. The first
// thread, `t1`, also makes the project:
// node turn.mjs <port> <the test session's secret> <project folder> <thread>
// With one more argument it types that into a terminal of the thread instead.
const [port, secret, folder, thread, typed] = process.argv.slice(2);
const socket = new WebSocket(`ws://127.0.0.1:${port}/ws?orchestrationProtocol=2&wsTicket=${encodeURIComponent(secret)}`);
const fail = (why) => {
  console.error(why);
  process.exit(1);
};
setTimeout(() => fail("no answer in 30 seconds"), 30_000);
socket.onerror = () => fail("no socket");

const by = { createdBy: "user", creationSource: "web" };
const terminal = { threadId: thread, terminalId: "default" };
const calls = typed ? [
  ["terminal.open", { ...terminal, cwd: folder }],
  ["terminal.write", { ...terminal, data: `${typed}\r` }],
] : [
  thread === "t1" && ["projects.mutate", { type: "project.create", commandId: "c1", projectId: "p", title: "A project", workspaceRoot: folder }],
  ["orchestration.dispatchCommand", {
    type: "thread.create", ...by, commandId: `${thread}-c2`, threadId: thread, projectId: "p", title: "A thread",
    modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
    runtimeMode: "full-access", interactionMode: "default", branch: null, worktreePath: null,
  }],
  ["orchestration.dispatchCommand", {
    type: "message.dispatch", ...by, commandId: `${thread}-c3`, threadId: thread, messageId: `${thread}-m`, text: "Now wait",
    attachments: [], dispatchMode: { type: "start_immediately" },
  }],
].filter(Boolean);
let next = 0;
const send = () => {
  if (next === calls.length) process.exit(0);
  const [tag, payload] = calls[next];
  next += 1;
  socket.send(JSON.stringify({ _tag: "Request", id: String(next), tag, payload, headers: [] }));
};
socket.onopen = send;
socket.onmessage = ({ data }) => {
  const message = JSON.parse(data);
  if (message._tag !== "Exit" || message.requestId !== String(next)) return;
  if (message.exit._tag !== "Success") fail(data);
  send();
};
