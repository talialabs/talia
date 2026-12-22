// What upstream's `isDirectRouteRequest` and `isTailscalePeerRequest` say of
// the requests of routes.json.
// Started by routes.sh.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const file = (relative) => import(pathToFileURL(NodePath.join(process.env.TALIA_UPSTREAM, relative)).href);
const { isDirectRouteRequest, isTailscalePeerRequest } = await file(
  "apps/server/src/auth/utils.ts",
);

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "routes.json"), "utf8"));
const answers = cases.map(({ peer, headers }) => {
  const request = { headers, source: peer === null ? {} : { remoteAddress: peer } };
  return [isDirectRouteRequest(request), isTailscalePeerRequest(request)];
});
NodeFS.writeFileSync(NodePath.join(here, "expected/routes.json"), `${JSON.stringify(answers)}\n`);
