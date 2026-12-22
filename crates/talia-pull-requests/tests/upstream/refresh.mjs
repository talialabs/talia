// What upstream tells readers to read again after a reader asks, after a write
// and after a turn (`subscribeRefreshEvents`): the last event after each step,
// with its `streamId` left out. Everything is invented.

import { Effect, Option } from "./harness.mjs";
import { pkg, writeExpected } from "./lib.mjs";
import { project, serve } from "./service.mjs";

const Stream = await pkg("effect/Stream");

const projects = [project("app", "Acme/App"), project("tool", "Acme/Tool"), project("copy", "Acme/App")];
const answer = () => ({ status: 201, body: {} });
const service = serve(answer, projects);

const ref = (projectId, repository, number, host) => ({ projectId, ...(host ? { host } : {}), repository, number });
const steps = [
  ["invalidate", { reference: ref("app", "Acme/App", 7) }],
  ["invalidate", { reference: ref("copy", "acme/app", 7, "github.com") }],
  ["invalidate", { reference: ref("app", "Other/Repo", 3, "github.com") }],
  ["invalidate", { reference: ref("gone", "Acme/App", 1) }],
  ["comment", { ...ref("app", "Acme/App", 7), body: "Looks right." }],
  ["turn", "app"],
  ["turn", "tool"],
  // Last: it forgets the index of repositories, which the next listing makes again.
  ["invalidate", {}],
];

// The index of which project is on which repository is what a listing of all of
// them leaves behind; a running server has one as soon as the list was shown.
await service.call((pullRequests) => pullRequests.list({ state: "open", involvement: "all", limit: 20 }));

const recorded = [];
for (const [step, input] of steps) {
  await service.call((pullRequests) =>
    step === "invalidate"
      ? pullRequests.invalidate(input, { notifyReaders: true })
      : step === "turn"
        ? pullRequests.refreshAfterTurn(input)
        : pullRequests.comment(input),
  );
  const { ok } = await service.call((pullRequests) =>
    pullRequests.subscribeRefreshEvents.pipe(Stream.runHead, Effect.map(Option.getOrNull)),
  );
  const { streamId, ...event } = ok;
  recorded.push({ step, input, event });
}
writeExpected("refresh", recorded);
await service.dispose();
