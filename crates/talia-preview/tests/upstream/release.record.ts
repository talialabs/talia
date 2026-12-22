// The archives upstream's `PreviewBrowser.ts` pins and what it says while one
// is not installed. `tests/it/install.rs` holds talia to them.
import { readFileSync, writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const source = "apps/server/src/preview/PreviewBrowser.ts";
const Browser = await load(source);

// The table is not exported, so it is read from the source.
const text = readFileSync(path.join(process.env.TALIA_UPSTREAM!, source), "utf8");
const pinned = /"?([a-z0-9-]+)"?: \{\s*bytes: ([\d_]+),\s*sha256: "([0-9a-f]{64})",/g;
const releases = Object.fromEntries(
  [...text.matchAll(pinned)].map((match) => [
    match[1],
    { bytes: Number(match[2]!.replaceAll("_", "")), sha256: match[3] },
  ]),
);

const failed = (detail: string) => new Browser.PreviewBrowserInstallError({ detail }).message;
const installing = (downloadedBytes: number, unpacking: boolean) =>
  new Browser.PreviewBrowserInstallingError({
    downloadedBytes,
    totalBytes: releases.linux64.bytes,
    unpacking,
  }).message;

writeFileSync(
  path.join(process.argv[2]!, "release.json"),
  `${JSON.stringify(
    {
      version: Browser.VERSION,
      releases,
      downloadFailed: failed(
        "The download from storage.googleapis.com failed. Check this machine's network access.",
      ),
      badSize: failed("The download size did not match the pinned release."),
      tooLarge: failed("The download was larger than the pinned release."),
      badHash: failed("The download failed its size or SHA-256 check. Nothing was installed."),
      unsafeEntry: failed("The archive contains an unexpected or unsafe entry."),
      noProgram: failed("The archive does not contain chrome-headless-shell."),
      started: installing(0, false),
      halfway: installing(65_500_000, false),
      unpacking: installing(releases.linux64.bytes, true),
    },
    null,
    2,
  )}\n`,
);
