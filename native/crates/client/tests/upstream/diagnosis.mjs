// Writes expected/diagnosis.json: where upstream's own code says that a connection failed, and what
// it calls that, for made-up answers of the service and of a machine.
// Needs `. scripts/upstream-env.sh`, then `node diagnosis.mjs`.
// Its modules are imported from the checkout, where nothing is written.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);

await file("packages/shared/src/testing/i18n.ts");
const { presentConnectionDiagnosis } = await file("packages/client-runtime/src/connection/diagnosis.ts");
const errors = await file("packages/client-runtime/src/connection/errors.ts");
const model = await file("packages/client-runtime/src/connection/model.ts");
const relay = await file("packages/contracts/src/relay.ts");

const host = "Workshop";
const headline = (lastFailure, via = "relay") => {
  const state = { ...model.AVAILABLE_CONNECTION_STATE, network: "online", phase: "backoff", attempt: 2, lastFailure };
  return presentConnectionDiagnosis({ hostLabel: host, state, via }).headline;
};
const told = (failure, via) => ({
  hop: failure.hop ?? null,
  cause: failure.failureCause ?? null,
  httpStatus: failure.httpStatus ?? null,
  headline: headline(failure, via),
});

const traceId = "trace-1";
const auth = (reason, more) => ({ _tag: "RelayAuthInvalidError", code: "auth_invalid", reason, traceId, ...more });
const connect = (reason) => ({
  _tag: "RelayEnvironmentConnectNotAuthorizedError",
  code: "environment_connect_not_authorized",
  ...(reason ? { reason } : {}),
  traceId,
});
const endpoint = (reason, more) => ({
  _tag: "RelayEnvironmentEndpointUnavailableError",
  code: "environment_endpoint_unavailable",
  reason,
  traceId,
  ...more,
});
const SERVICE = [
  ...relay.RelayAuthInvalidReason.literals.map((one) => auth(one)),
  ...relay.RelayDpopFailureReason.literals.map((one) => auth("invalid_dpop", { dpopFailureReason: one })),
  connect(),
  ...relay.RelayEnvironmentConnectNotAuthorizedReason.literals.map(connect),
  ...relay.RelayEnvironmentEndpointUnavailableReason.literals.map((one) => endpoint(one)),
  ...relay.RelayEnvironmentEndpointFailure.literals.map((endpointFailure) =>
    endpoint("endpoint_request_failed", { endpointFailure, endpointStatus: 530 }),
  ),
  { _tag: "RelayEnvironmentEndpointTimedOutError", code: "environment_endpoint_timed_out", traceId },
  ...relay.RelayInternalErrorReason.literals.map((reason) => ({
    _tag: "RelayInternalError",
    code: "internal_error",
    reason,
    traceId,
  })),
];
const service = SERVICE.map((body) => ({
  body,
  ...told(errors.mapManagedRelayError({ _tag: "ManagedRelayRequestFailedError", relayError: body })),
}));
const statuses = [404, 429, 500, 502, 504].map((status) => ({
  status,
  ...told(errors.mapManagedRelayError({ _tag: "ManagedRelayRequestFailedError", status, message: "" })),
}));

const invalid = (reason, more) => ({ _tag: "EnvironmentAuthInvalidError", code: "x", reason, traceId, ...more });
const MACHINE = [
  invalid("missing_credential"),
  invalid("invalid_credential"),
  invalid("invalid_credential", { credentialFailureReason: "session_expired" }),
  invalid("invalid_credential", { credentialFailureReason: "session_revoked" }),
  ...relay.RelayDpopFailureReason.literals.map((one) => invalid("invalid_credential", { dpopFailureReason: one })),
  ...[
    "EnvironmentScopeRequiredError",
    "EnvironmentOperationForbiddenError",
    "EnvironmentRequestInvalidError",
    "EnvironmentResourceNotFoundError",
    "EnvironmentConnectApprovalPendingError",
    "EnvironmentInternalError",
  ].map((_tag) => ({ _tag, code: "x", traceId })),
];
const machine = MACHINE.map((body) => ({ body, ...told(errors.mapRemoteDpopEnvironmentError(body)) }));

const message = "made up";
const remote = (_tag, method) => told(errors.mapRemoteEnvironmentError({ _tag, message }, method), method);
const unanswered = {
  service: told(errors.mapManagedRelayError({ _tag: "ManagedRelayRequestFailedError", message })),
  serviceInTime: told(errors.mapManagedRelayError({ _tag: "ManagedRelayRequestTimeoutError", message })),
  tunnel: remote("RemoteEnvironmentAuthFetchError", "relay"),
  tunnelInTime: remote("RemoteEnvironmentAuthTimeoutError", "relay"),
  machine: remote("RemoteEnvironmentAuthFetchError", "direct"),
  machineInTime: remote("RemoteEnvironmentAuthTimeoutError", "direct"),
};

// Every place with every kind of failure, and with every cause.
const TRANSIENT = ["network", "timeout", "transport", "endpoint-unavailable", "relay-unavailable", "remote-unavailable"];
const BLOCKED = ["authentication", "configuration", "permission", "unsupported"];
const headlines = [];
const add = (hop, cause, reason, via) => {
  const failure = {
    _tag: BLOCKED.includes(reason) ? "ConnectionBlockedError" : "ConnectionTransientError",
    reason,
    detail: "",
    ...(hop ? { hop } : {}),
    ...(cause === "outdated" ? { serverUpdateRequired: true } : cause ? { failureCause: cause } : {}),
  };
  headlines.push({ hop, cause, reason, via, headline: headline(failure, via) });
};
for (const hop of [null, ...model.ConnectionHop.literals]) {
  for (const reason of [...TRANSIENT, ...BLOCKED]) {
    for (const via of ["relay", "direct"]) add(hop, null, reason, via);
  }
}
for (const hop of model.ConnectionHop.literals) {
  for (const cause of model.ConnectionFailureCause.literals) add(hop, cause, "endpoint-unavailable", "relay");
}
add("server", "outdated", "unsupported", "relay");
add("server", "outdated", "unsupported", "direct");

// The title over the message field is written in the component itself.
const banners = readFileSync(join(upstream, "apps/web/src/components/chat/useSystemComposerBanners.tsx"), "utf8");
const [, awaits] = banners.match(/awaitingApproval\s*\? gt`\$\{\{ environment: [\w.]+ \}\}( [^`$]+)`/);

const answers = { host, awaiting: `${host}${awaits}`, service, statuses, machine, unanswered, headlines };
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/diagnosis.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
