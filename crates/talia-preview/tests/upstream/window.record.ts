// What upstream's frame window decides over runs of sends and answers, on links
// that are quick, slow, silent and uneven.
import { writeFileSync } from "node:fs";
import * as path from "node:path";
import { load } from "./resolve.ts";

const { makePreviewFrameWindow } = await load("apps/server/src/preview/PreviewFrameWindow.ts");

let seed = 7;
const random = (below: number) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};

const runs = [];
for (let run = 0; run < 24; run++) {
  const window = makePreviewFrameWindow();
  const steps: Array<[string, number, unknown]> = [];
  let now = 0;
  // How long this run's link usually takes, and how often it says nothing for long.
  const delay = [2, 20, 40, 300][run % 4]!;
  for (let step = 0; step < 90; step++) {
    now += random(20) === 0 ? 2500 : random(delay);
    const choice = random(10);
    if (choice < 4) {
      const send = window.canSend(now);
      steps.push(["canSend", now, send]);
      if (send) {
        if (window.idle()) {
          window.sent(now, true);
          steps.push(["sentProbe", now, null]);
        }
        window.sent(now, false);
        steps.push(["sent", now, null]);
      }
    } else {
      steps.push(["acked", now, window.acked(now) ?? null]);
    }
    steps.push(["state", now, [window.idle(), window.fast()]]);
  }
  runs.push(steps);
}
writeFileSync(path.join(process.argv[2]!, "window.json"), JSON.stringify(runs) + "\n");
