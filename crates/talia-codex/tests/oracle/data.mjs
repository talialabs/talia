// Writes the tables talia-codex embeds: data/capabilities.json, which every
// session of this driver shows, and data/managed_failures.json, the texts
// upstream shows for the failures ChatGPT's service names.
import * as fs from "node:fs";
import { adapters, crate, exposing, load } from "./upstream.mjs";

const managed = "apps/server/src/provider/CodexManagedErrors.ts";
exposing(managed, ["failures", "usageLimitCodes"]);

const write = (name, value) =>
  fs.writeFileSync(`${crate}data/${name}.json`, `${JSON.stringify(value, null, 2)}\n`);

const { CodexProviderCapabilities } = await load(`${adapters}/CodexAdapterSupport.ts`);
write("capabilities", CodexProviderCapabilities);

const { failures, usageLimitCodes } = await load(managed);
write(
  "managed_failures",
  Object.fromEntries(
    Object.entries(failures).map(([code, { message }]) => [
      code,
      { message, usageLimit: usageLimitCodes.has(code) },
    ]),
  ),
);
