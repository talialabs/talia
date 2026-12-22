#!/usr/bin/env bash
# Writes expected-secret-check.json: what upstream's SecretCheck answers for a
# reference to a provider that is not there, by name of the provider. Run from
# anywhere: crates/talia-settings/tests/upstream/record-secret-check.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
node=$(command -v node)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
env -i PATH="$PATH" HOME="$tmp" TMPDIR="$tmp" "$node" --no-warnings --input-type=module - \
  > "$here/expected-secret-check.json" <<'JS'
import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { FetchHttpClient } from "effect/http";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as ProviderRegistry from "./src/provider/ProviderRegistry.ts";
import * as SecretCheck from "./src/secrets/SecretCheck.ts";

const references = [
  { provider: "personal", reference: "op://vault/item/field" },
  { provider: "Work_vault-2", reference: "anything" },
];
const layer = SecretCheck.layer.pipe(
  Layer.provide(
    Layer.mergeAll(
      SecretResolver.layer({ drivers: [], secretProviders: Effect.succeed({}) }),
      Layer.succeed(ProviderRegistry.ProviderRegistry, {}),
    ),
  ),
  Layer.provide(Layer.mergeAll(NodeServices.layer, FetchHttpClient.layer)),
);
const answers = await Effect.runPromise(
  Effect.gen(function* () {
    const check = yield* SecretCheck.SecretCheck;
    const answers = [];
    for (const reference of references) {
      answers.push({ reference, answer: yield* check.check(reference) });
    }
    return answers;
  }).pipe(Effect.provide(layer)),
);
console.log(JSON.stringify(answers, null, 1));
JS
