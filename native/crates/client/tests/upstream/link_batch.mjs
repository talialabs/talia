// Writes expected/link_batch.json: which machines the `refurnish` fork links in one go with codes the
// client makes itself, and which can be linked back (`linkBatch.ts`).
// Needs what refurnish.mjs needs; then `node link_batch.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withPackages } from "./refurnish.mjs";

const link = (to, status) => ({
  environmentId: to,
  label: to,
  urls: [`https://${to}.example.ts.net`],
  access: "approval-required",
  expiresAt: "2027-01-20T12:00:00.000Z",
  lastError: null,
  status,
});
const lists = (to) => ["loading", "failed", [], [link("other", "reachable")], ...["reachable", "unreachable", "expired"].map((one) => [link(to, one)])];
const each = (names) =>
  names.reduce((all, name) => all.flatMap((one) => [true, false].map((on) => ({ ...one, [name]: on }))), [{}]);
const machine = (id, { reachable, ...on }) => ({
  environmentId: id,
  label: id,
  urls: reachable ? [`https://${id}.example.test`] : [],
  ...on,
});
const linksOf = (list, to) => (Array.isArray(list) ? list.some((one) => one.environmentId === to && one.status !== "expired") : false);

await withPackages(async (dir) => {
  const batch = await import(pathToFileURL(join(dir, "packages/client-runtime/src/linkBatch.ts")).href);
  const there = lists("there").flatMap((links) =>
    each(["connected", "writable", "reachable"]).map((on) => {
      const one = machine("there", on);
      const state = Array.isArray(links) ? "loaded" : links;
      const given = { ...one, linked: linksOf(links, "there") };
      const [{ blocked }] = batch.linkBatchCandidates([given], new Set(one.writable ? ["there"] : []), state);
      return { links, machine: one, blocked: blocked === null ? null : batch.linkBatchBlockLabel(blocked, (words) => words) };
    }),
  );
  const back = lists("here").flatMap((links) =>
    each(["connected", "writable", "offersLinks"]).flatMap((target) =>
      each(["connected", "writable", "reachable"]).map((source) => {
        const one = { target: machine("there", { ...target, reachable: true }), source: machine("here", source), links };
        const offer = batch.linkBackOffer({
          target: { ...one.target, links: Array.isArray(links) ? links : null },
          source: one.source,
        });
        return { ...one, offered: offer.kind === "offered" };
      }),
    ),
  );
  const lines = (all) => all.map((one) => JSON.stringify(one)).join(",\n");
  writeFileSync(
    new URL("expected/link_batch.json", import.meta.url),
    `{"there":[\n${lines(there)}\n],"back":[\n${lines(back)}\n]}\n`,
  );
  console.log(`${there.length} and ${back.length} cases`);
});
