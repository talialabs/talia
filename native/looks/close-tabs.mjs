// Closes every browser tab of a thread on the server of a session, and says how many there were:
//   node native/looks/close-tabs.mjs <file with the session> <thread>
import { readFileSync } from "node:fs";

import { connect } from "./data.mjs";

const [file, threadId] = process.argv.slice(2);
if (!threadId) throw new Error("close-tabs.mjs <file with the session> <thread>");
const { origin, token } = JSON.parse(readFileSync(file, "utf8"));
const rpc = await connect(origin, token);
const count = async () => (await rpc.call("preview.list", { threadId })).sessions.length;
const before = await count();
await rpc.call("preview.close", { threadId });
const after = await count();
rpc.close();
console.log(`        ${threadId}: ${before} browser tabs, ${after} after they were closed`);
process.exit(after ? 1 : 0);
