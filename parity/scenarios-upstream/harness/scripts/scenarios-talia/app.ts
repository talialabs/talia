// The app command of talia.e2e.config.ts: `app.ts <home> <port>`. e2e stops it with a signal.
import { prepare, serve, serverFromEnvironment } from "./server.ts";

const [home, port] = process.argv.slice(2);
if (!home || !port) throw new Error("usage: app.ts <home> <port>");

await prepare(home, process.cwd());
const child = serve({
  server: serverFromEnvironment(process.env),
  checkout: process.cwd(),
  home,
  port,
  stdout: "inherit",
});

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
  process.on(signal, () => {
    child.kill("SIGTERM");
    // A server that does not stop is killed before e2e gives up on us.
    setTimeout(() => child.kill("SIGKILL"), 4_000).unref();
  });
}
child.on("exit", (code) => process.exit(code ?? 1));
