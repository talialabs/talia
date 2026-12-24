// What each side sent on the shell stream in one run of 05-projects: the order, and what the two neighbours say.
import { readFileSync } from "node:fs";
const [dir, run] = process.argv.slice(2);
for (const side of ["upstream", "target"]) {
  const records = JSON.parse(readFileSync(`${dir}/05-projects.${side}.json`, "utf8"));
  const items = records.find((r) => r.kind === "stream" && r.label === "shell")?.value.items ?? [];
  const told = items.map((item) => {
    if (item.kind === "snapshot" && item.resolvedRepositoryIdentityRoots) {
      const p = item.snapshot.projects;
      return `lookup(seq=${item.snapshot.snapshotSequence},identity=${JSON.stringify(p.map((x) => x.repositoryIdentity))})`;
    }
    if (item.kind === "project.updated") return `updated(seq=${item.sequence},identity=${JSON.stringify(item.project.repositoryIdentity)})`;
    return item.kind;
  });
  const first = told.findIndex((t) => t.startsWith("lookup"));
  const updated = told.findIndex((t) => t.startsWith("updated"));
  const order = first < 0 || updated < 0 ? "?" : first < updated ? "LOOKUP-FIRST" : "UPDATED-FIRST";
  console.log(`ORDER run=${run} side=${side} first=${order} ${told.join(" ")}`);
}
