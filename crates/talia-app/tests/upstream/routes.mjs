// What upstream's `isDirectRouteRequest` says of the requests of routes.json.
// Started by routes.sh.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const file = (relative) => import(pathToFileURL(NodePath.join(process.env.TALIA_UPSTREAM, relative)).href);
const { isDirectRouteRequest } = await file("apps/server/src/auth/utils.ts");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "routes.json"), "utf8"));
const direct = cases.map(({ peer, headers }) =>
  isDirectRouteRequest({ headers, source: peer === null ? {} : { remoteAddress: peer } }),
);
NodeFS.writeFileSync(NodePath.join(here, "expected/routes.json"), `${JSON.stringify(direct)}\n`);
