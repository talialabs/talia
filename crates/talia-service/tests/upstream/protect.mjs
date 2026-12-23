// What upstream's `service protect` writes and runs as root, with talia's names:
//   . scripts/upstream-env.sh && node crates/talia-service/tests/upstream/protect.mjs
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const upstream = join(process.env.TALIA_UPSTREAM, "apps/server/src/cloud/serviceProtection.ts");
const { protectionPlan, renderPrivilegedScript } = await import(upstream);

const cases = [
  { uid: 1000, units: "/home/somebody/.config/systemd/user", remote: ["tailscaled.service", "ssh.service"] },
  { uid: 7, units: "/home/it's a/cfg/systemd/user", remote: [] },
].map(({ uid, units, remote }) => {
  const plan = protectionPlan({ uid, userUnitDir: units, remoteAccessUnits: remote });
  const plain = ({ path, contents, shared }) => [path, contents, shared === true];
  return {
    uid,
    units,
    remote,
    system: plan.system.map(plain),
    defaults: plain(plan.managerDefaults),
    user: plan.user.map(plain),
    apply: renderPrivilegedScript(plan, "apply"),
    undo: renderPrivilegedScript(plan, "undo"),
  };
});
const text = JSON.stringify(cases, null, 2)
  .replaceAll("90-t3code-protect.conf", "90-talia-protect.conf")
  .replaceAll("T3CODE_PROTECT", "TALIA_PROTECT")
  .replaceAll("t3code.service", "talia.service");
if (/t3/i.test(text)) throw new Error("a name of upstream is left");
writeFileSync(new URL("protect.json", import.meta.url), `${text}\n`);
