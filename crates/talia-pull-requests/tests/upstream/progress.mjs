// What upstream's parser makes of the lines of `git clone --progress`, and how
// it says what Git LFS has downloaded (`project/gitCloneProgress.ts`).
import { file, writeExpected } from "./lib.mjs";

const { parseGitCloneProgressLine, gitLfsDownloadProgressLine } = await file("apps/server/src/project/gitCloneProgress.ts");

const lines = [
  "remote: Enumerating objects: 1234, done.",
  "remote: Counting objects:  45% (556/1234)",
  "remote: Counting objects: 100% (1234/1234), done.",
  "remote: Compressing objects: 100% (30/30), done.",
  "remote: Total 1234 (delta 5), reused 1000 (delta 2), pack-reused 0",
  "Receiving objects:   0% (1/1234)",
  "Receiving objects:  45% (556/1234), 1.20 MiB | 1.10 MiB/s",
  "Receiving objects: 100% (1234/1234), 2.00 MiB | 1.10 MiB/s, done.",
  "Receiving objects: 100% (3/3), done.",
  "Resolving deltas:  99% (10/11)",
  "Resolving deltas: 100% (11/11), done.",
  "Updating files:  12% (12/100)",
  "Checking out files: 100% (7/7), done.",
  "Filtering content:  50% (1/2), 10.00 MiB | 5.00 MiB/s",
  "  Receiving objects:  10% (1/10)  ",
  "Receiving objects:  10% (1/10) and more",
  "Receiving objects: 250% (25/10)",
  "Receiving objects: 99999999999999999999999% (1/1)",
  "Receiving objects: 10% (1/10), done.   ",
  "Receiving objects: done.",
  "Receiving objects:",
  "Cloning into 'app'...",
  "fatal: repository 'x' does not exist",
  "remote: Repository not found.",
  "warning: You appear to have cloned an empty repository.",
  "Unpacking objects: 100% (3/3), done.",
  "",
];

writeExpected("progress", {
  lines: lines.map((line) => [line, parseGitCloneProgressLine(line)]),
  lfs: [1, 1_048_576, 104_857_600, 1_073_741_823, 1_073_741_824, 5_368_709_120].map((bytes) => [
    bytes,
    gitLfsDownloadProgressLine(bytes, bytes % 2 === 0 ? 40 : null),
  ]),
});
