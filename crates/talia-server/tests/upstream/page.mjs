// What upstream answers a browser with while it starts, into page.expected.json.
//
//   node page.mjs <rejectRequestsUntilServing's file> <output>
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { pathToFileURL } from "node:url";

const [guard, output] = process.argv.slice(2);
const { rejectRequestsUntilServing } = await import(pathToFileURL(guard).href);

const steps = [
  null,
  { current: 1, total: 9, long: false },
  { current: 3, total: 9, long: true },
  { current: 6, total: 7, long: false },
  { current: 41, total: 41, long: true },
];
let migration = null;
const server = rejectRequestsUntilServing(createServer(), () => migration);
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const url = `http://127.0.0.1:${server.address().port}/`;
const recorded = [];
for (migration of steps) {
  const response = await fetch(url, { headers: { accept: "text/html" } });
  recorded.push({ migration, page: await response.text() });
}
server.close();
writeFileSync(output, `${JSON.stringify(recorded, null, 2)}\n`);
