// One request to the app that run.mjs started, and its answer:
//   node ask.mjs <folder> <method> ['<JSON>']
// `buttons` is no method of the app's: it lists what can be pressed or typed in, one a line, as key, role, words and middle.
import { connect } from "node:net";
import { resolve } from "node:path";

const [folder, method, given = "{}"] = process.argv.slice(2);
if (!method) throw new Error("ask.mjs <folder> <method> ['<JSON>']");
const params = JSON.parse(given);
if (params.path) params.path = resolve(params.path);
process.chdir(folder); // the path of a socket may have 107 letters, that of a folder more
let text = "";
const socket = connect("socket", () => socket.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: method === "buttons" ? "tree" : method, params })}\n`));
socket.on("error", ({ message }) => {
  console.error(`the app is not there (${message}): is it started, and does run.log say "ready"?`);
  process.exitCode = 1;
});
socket.on("data", (bytes) => {
  text += bytes;
  if (!text.endsWith("\n")) return;
  const { result, error } = JSON.parse(text);
  if (method === "buttons" && result) {
    const roles = ["button", "textbox", "switch", "checkbox", "menuitem", "option", "tab", "link", "radio", "slider"];
    for (const { key, role, label, rect: [x, y, w, h] } of (result.tree ?? result).elements)
      if (roles.includes(role) && (key || label)) console.log([key ?? "-", role, label ?? "", `${Math.round(x + w / 2)},${Math.round(y + h / 2)}`].join("  "));
  } else console.log(JSON.stringify(result ?? error));
  process.exitCode = error ? 1 : 0;
  socket.end();
});
