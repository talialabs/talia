// A stand-in for `cloudflared`: it says that it is connected and which name it leads to which
// service, as the metrics page of the real one does. Nothing comes through it; a scenario sends
// what a tunnel would hand on to the server itself.
//   cloudflared.mjs <host> <service> <arguments of cloudflared…>
import { createServer } from "node:http";

const [host, service, ...args] = process.argv.slice(2);
if (args[0] === "version" || args[0] === "--version") {
  console.log("cloudflared version 2026.12.2 (built 2026-12-02T00:00:00Z)");
  process.exit(0);
}
const answers = {
  "/ready": { status: 200, readyConnections: 4, connectorId: "00000000-0000-4000-8000-000000000000" },
  "/config": {
    version: 1,
    config: { ingress: [{ hostname: host, service }, { service: "http_status:404" }], "warp-routing": { enabled: false } },
  },
};
const server = createServer((request, response) => {
  const answer = answers[request.url];
  response.writeHead(answer ? 200 : 404, { "content-type": "application/json" });
  response.end(JSON.stringify(answer ?? {}));
});
const say = (line) => console.error(`${new Date().toISOString().replace(/\.\d+/, "")} INF ${line}`);
server.listen(0, "127.0.0.1", () => {
  say(`Starting metrics server on 127.0.0.1:${server.address().port}/metrics`);
  for (let index = 0; index < 4; index += 1) {
    say(`Registered tunnel connection connIndex=${index} connection=c${index} event=0 ip=198.51.100.1 location=xxx01 protocol=quic`);
  }
  say('Updated to new configuration config="{}" version=1');
});
for (const signal of ["SIGTERM", "SIGINT"]) process.on(signal, () => process.exit(0));
