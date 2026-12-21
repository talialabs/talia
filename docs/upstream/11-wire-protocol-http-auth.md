> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks a range whose content changed.

# Wire protocol, HTTP surface and auth
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; corrected against e6cb4d2b65 on 2026-12-21
- Scope:
  - `apps/server/src/ws.ts`: ~1212–2155 and ~2617–5283
  - `apps/server/src/server.ts`: ~965–1135 and ~1397–1512
  - `apps/server/src/http.ts`: full
  - `apps/server/src/auth/*`: see Coverage
  - `packages/contracts/src/rpc.ts`: ~1–139, ~445–867, ~2324–3061
  - `packages/contracts/src/{auth,environment,baseSchemas}.ts`
  - `packages/client-runtime/src/rpc/*`
  - `packages/shared/src/{socketFrameParts,dpop}.ts`
  - the vendored Effect rpc and schema sources under `.repos/effect`
  - the installed effect 4.2.0 `src/rpc/{RpcMessage,RpcClient,RpcServer,RpcSerialization}.ts`, compared with the then-vendored 4.1.6 (see [Checked against the running code](#checked-against-the-running-code))
  - the full file list is in [Coverage](#coverage)
- Pass: first pass (ws.ts and the compact wire formats were later read in full; see note 12)

This note is for anyone building a Rust server that the unmodified upstream TypeScript clients (React web, Electron desktop, mobile) can talk to. Claims marked **inferred** were not verified against code. Everything else was read in the source. File:line references point at the pin.

## Changed since 5c94125b
The envelope, flow control, heartbeat, frame parts, upgrade and server options are the same. `OutputProtocol.ts`, `socketHeartbeat.ts`, `rpcInitialItems.ts` and `eventStreamResponse.ts` are unchanged. `socketFrameParts.ts` was only optimized: old and new `splitSocketFrame` gave identical output on 20,004 inputs. What differs:
- **RPCs:** 281 (was 275). Added `homeWidgets.applyEdits`, `homeWidgets.delete`, `homeWidgets.subscribe` (stream), `issues.summaries`, `pullRequests.artifacts`, `secrets.storePasted`, `sourceControl.publishHost`. Removed `agentSessions.importWithProgress` (stream). New command type `thread.group.set`.
- **Changed payloads:** `threadHandoff.options` success gains optional `scratch`; `threadHandoff.cancel` gains `handoffId`; `mcpGateway.servers` takes `McpGatewayServersInput`; `mcpGateway.signOut` takes `McpGatewaySignOutInput`; `subscribeServerConfig` gains `knownConfigDigest`.
- **Config stream:** new first event `snapshotUnchanged` (see Connect sequence).
- **Capabilities:** added `agentMcpServerUpdates`, `gitLabIssueSummaries`, `runScopedThreadWait`, `scheduledTaskGateScripts`, `scheduledTaskSendMode`, `sessionKeyPairing`, `textGeneratorUpdates`, `threadGroups`, `threadHandoffBlocked`, `voiceM4a`, `voicePcm16`, `windowsDrivePaths`, `worktreeLaunchWithoutBaseRef`; removed `agentSessionImportProgress`.
- **Upload limit per connection:** on a direct route the server raises `environment.capabilities.fileAttachments.maxUploadBytes` in that socket's config, and adds `tailscalePeer:true` for a tailnet peer. A route is direct (`isDirectRouteRequest`, `auth/utils.ts`) without a `cf-ray` header, and then: a forwarded request only from a tailnet or shared-space address, an unforwarded one only from a private network.
- **HTTP:** `POST /api/preview/open`; upload 413; OTLP proxy, compression, conditional requests and CORS (see HTTP routes and Serving the web app).
- **Auth:** stricter token and proof parsing, session-row expiry, `credentialFailureReason`, proof use on renewal, key-bound pairing codes (see Auth).
- **Client:** loads its cached config in parallel; shares pings across the sockets of one client (it may ping early after 1 s idle); waits min(interval, 5 s) for the reply; adds `outcomeUnknown` to `EnvironmentRpcUnavailableError`. None of this changes what the server must send.

## Summary
- **One socket carries everything.** All RPC traffic goes over a single WebSocket at `GET /ws?orchestrationProtocol=2`. Each text frame holds one JSON object: an Effect `RpcMessage` envelope, encoded with `RpcSerialization.layerJson` (server `apps/server/src/ws.ts:5159`, client `packages/client-runtime/src/rpc/session.ts:700`). It is not JSON-RPC and not NDJSON. A JSON array in a frame is a batch.
- **The group is large.** `WsRpcGroup` has 281 RPCs: 258 under `WS_METHODS` and 23 under `ORCHESTRATION_V2_WS_METHODS`. 35 of them are streams. Every method has required scopes (`RPC_REQUIRED_SCOPES`), and some scopes depend on the payload. Booting and chatting needs about 10 of them.
- **Streams have custom flow control on top of Effect's Ack model.** The server keeps a window of 8 chunks or 64 KiB. Clients negotiate an `ackWindow` of 1 to 4. The server sends a heartbeat Pong every 20 s. Frames over 48 KiB are split when `frameParts=1`. A Rust port must copy all of this exactly.
- **Auth uses home-grown HMAC tokens, not JWTs.** A token is `base64url(JSON claims).base64url(HMAC-SHA256)` signed with a 32-byte server secret. It can arrive as a cookie, a Bearer token or a DPoP token (ES256 proof JWT). Pairing codes are exchanged at `/oauth/token` (RFC 8693) or `/api/auth/browser-session`. The WebSocket upgrade uses short-lived tickets.
- **Types can be generated mechanically, with exceptions.** `tools/contracts-export` does it by walking Effect's canonical JSON codec AST (that tool is in the first attempt's checkout, not this branch); `OpenRpc.fromRpcGroup` runs but its output is not enough (see "Type generation feasibility"). Custom compact wires (`Schema.declare` ParsedJson, the client-only compact shell wire), trimming transforms and forward-compatible unions still need hand-written Rust.

## Framing

### Route and upgrade
`GET /ws` is registered with `HttpRouter.add` in the `layer` of `apps/server/src/ws.ts`.

The upgrade needs `?orchestrationProtocol=2`. Without it the server replies HTTP 426, `content-type: application/json`, with:
```json
{"code":"orchestration_protocol_incompatible","message":"Update this client to one that supports orchestration protocol 2.","orchestrationProtocolVersion":2}
```
- The check is `url.searchParams.get("orchestrationProtocol") === "2"` (`hasCompatibleOrchestrationProtocol`, ws.ts:1389-1394). Only the first value counts, and it must be exactly `2` after URL decoding.
- The header `x-t3-orchestration-protocol` does **not** satisfy it. The header belongs to the HTTP API (`packages/contracts/src/environmentHttp.ts`); `/ws` never reads it. A request with the header and no query parameter gets the 426.
- The check runs before authentication.

There is no subprotocol, and all frames are text.

Query parameters on the upgrade:
- `orchestrationProtocol=2` (required)
- `clientCapabilities=settingsSecretReferences,httpUsageLimitSources`. This changes how settings are redacted (`readSettingsClient`).
- `frameParts=1`: turns on frame splitting (see below).
- `ackWindow=N`: batched acks (see below).
- `wsTicket=...`: a WebSocket ticket (see Auth).
- `dpop=...`: a DPoP proof, because browsers cannot set headers on an upgrade.
- Analytics: `clientSurface`, `clientAppVersion`, `clientDeviceType`, `clientOs`, `clientWebDeployment`, `clientBrowser`, `connectionMethod`, `clientOsMajorVersion`, `clientDeviceModel`, `clientOwner`, `clientDevice` (the device value is a hash).

### Client-to-server envelopes
Source: `.repos/effect/packages/effect/src/rpc/RpcMessage.ts`.
```json
{"_tag":"Request","id":0,"tag":"subscribeServerConfig","payload":{"workspaceSnapshotsOnDemand":true,"discoveryDeltas":true,"checkStampDeltas":true},"headers":[]}
{"_tag":"Ack","requestId":0}
{"_tag":"Interrupt","requestId":3,"interruptors":[]}
{"_tag":"Ping"}
{"_tag":"Eof"}
```
- Request also has the optional fields `traceId`, `spanId`, `sampled` and `discard:true`.
- `headers` is an array of `[key, value]` pairs.
- The server ignores `interruptors` on Interrupt.
- Request also has `isNotification:true`. It and `discard` are tested with `=== true`; any other value is ignored.
- Request ids are numbers from a global module counter (`requestIdCounter++` in `RpcClient.ts`), starting at 0. T3 does not pass `generateRequestId`.
- The server accepts string or number ids. Any other id type gets `{"_tag":"Defect","defect":"Invalid request id: <String(id)>"}`, and the connection stays usable.

### Server-to-client envelopes
```json
{"_tag":"Chunk","requestId":0,"values":[{"version":1,"type":"snapshot","config":{}}]}
{"_tag":"Exit","requestId":1,"exit":{"_tag":"Success","value":{"serverTime":"2026-01-01T00:00:00.000Z"}}}
{"_tag":"Exit","requestId":0,"exit":{"_tag":"Success","value":null}}
{"_tag":"Exit","requestId":2,"exit":{"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"EnvironmentAuthorizationError","message":"The authenticated token is missing required scope: orchestration:operate.","requiredScope":"orchestration:operate","requiredPermission":"orchestration:operate"}}]}}
{"_tag":"Defect","defect":"..."}
{"_tag":"Pong"}
```
Rules:
- `Chunk.values` is never empty.
- The cause array can hold three kinds of entry:
  - `{"_tag":"Fail","error":E}`
  - `{"_tag":"Die","defect":D}`
  - `{"_tag":"Interrupt","fiberId":number|null}`
- A Void success encodes as `"value":null`, because Void and Undefined become `null` under `toCodecJson`.
- A stream's exit success schema is Void, so a stream ends with `{"_tag":"Exit","requestId":id,"exit":{"_tag":"Success","value":null}}`.
- The Exit error union combines three sources:
  - the RPC's error schema
  - the stream error schema
  - middleware errors (`RpcScopeAuthorization` adds `EnvironmentAuthorizationError`)
- An unknown `tag`, or a payload that fails to decode, produces an Exit Failure with a `Die` whose defect is the reason string.
- An Interrupt for an unknown request id gets no reply. `RpcServer.ts` builds an `Exit.interrupt()` for it (line 229), but the encoder drops an Exit for an id it holds no schema for (`onFromServer`, line 771-772), and nothing is written.
- An Interrupt for a running request is answered with `{"_tag":"Exit","requestId":id,"exit":{"_tag":"Failure","cause":[{"_tag":"Interrupt","fiberId":N}]}}`.
- `Defect` fails every pending request on that client.
- The server prepends the HTTP upgrade request headers to each Request's `headers`.
- Server options: `disableTracing:true`, `disableFatalDefects:true`.
- The server splits handlers into two groups for TypeScript reasons:
  - prefixes server, pullRequests, issues, issueTrackers, provider and orchestration
  - everything else
- It also adds `RpcInstrumentation` middleware. Neither choice is visible on the wire.

### Checked against the running code
Everything in this subsection was recorded from upstream's own code under Node at `5c94125b`, in two ways. The effect runtime is the same at the pin (4.2.0, same patch), but the recordings were not re-run, and the `crates/talia-rpc/tests` files named here are in the first attempt's checkout, not this branch.
- **A reference server:** Effect's `RpcServer` from the installed effect 4.2.0, wrapped with `withOutputWindow`, `withSocketHeartbeat` and `splitLargeSocketFrames` the way `ws.ts` wraps them, serving toy methods. The recordings are `crates/talia-rpc/tests/fixtures/reference.json`; `crates/talia-rpc/tests/interop/record-fixtures.sh` regenerates them.
- **The real server:** `apps/server` started with `serve` in a private data directory, with a bearer token from `t3 auth session issue`. The recordings are `crates/talia-rpc/tests/fixtures/real-server.json`; `record-real-server.sh` in the same directory regenerates them. It covers fewer cases, because the real methods cannot be made to produce arbitrary results, and every case it covers came out the same as on the reference server.

Unless a line says otherwise, it was seen on both.

The version gap is closed. The copy under `.repos/effect` is now 4.2.0 too (it was 4.1.6). In effect 4.2.0, `RpcMessage.ts` is byte-identical to 4.1.6. `RpcClient.ts` differs only in comments. `RpcServer.ts` gains an `onInvalidRequest` hook that upstream does not use. `RpcSerialization.ts` changes only its JSON-RPC and NDJSON codecs. Nothing differs on the JSON WebSocket path.

Malformed input (with `disableFatalDefects:true`, which only stops a handler's defect from becoming a socket-level one):
- A frame that is not JSON: `{"_tag":"Defect","defect":{"name":"SyntaxError","message":"<V8's message>"}}`.
- A message that is not an object (`5`, `"x"`, `true`): `Defect` with `"Unknown request tag: undefined"`.
- An object with an unknown `_tag`: `Defect` with `"Unknown request tag: <tag>"`.
- A `null` message (`null`, or `[null]` in a batch): the server closes the socket with code 1011.
- An empty batch `[]`: nothing.
- A Request without `headers`, or with `headers` that is not an array of pairs: Exit Failure with `Die` `"Invalid request headers"`.
- A Request without `tag`: Exit Failure with `Die` `"Unknown request tag: "`. A non-string tag is printed as JavaScript prints it (`5`, `null`).
- A defect that is an `Error` encodes as `{"name":"Error","message":"..."}`; any other defect is sent as its JSON value.

Request ids:
- A number id that is integral is echoed as an integer (`2.0` comes back as `2`). `1` and `"1"` are different requests.
- A Request whose id is still running makes the server close the socket with code 1001. An id may be reused once its Exit has been sent.
- A Request with a running id and an unknown `tag` gets the unknown-tag Exit instead, and the socket stays open.

`Eof`:
- With nothing running it resets the client's state on the server; the socket stays open and usable.
- With requests running it marks the client as ended. After that a Request for a known method, or an Ack for an id that is not running, makes the server close the socket with code 1001. The same goes for an Interrupt for an id that is not running; that one is read from `RpcServer.ts:208-213`, not recorded.
- A Request for an unknown method is still answered with the unknown-tag Exit after `Eof`, and the socket stays open.
- When the last running request ends after `Eof`, the client's state is reset and the socket is usable again.

`discard` and `isNotification`:
- `discard:true`: the server sends `Exit` Success `null` when the handler starts, and nothing after that, whatever the handler does: not its failure, and not an interrupt exit when the client interrupts it. A stream's chunks are not sent. That the acknowledgement waits for middleware to pass is read from `RpcServer.ts:329-340`, not recorded.
- `discard:true` with an unknown method gets the unknown-tag Exit.
- `isNotification:true`: no reply of any kind, not even for an unknown method or an invalid id.

Order:
- A request's fiber runs up to its first suspension before the server reads the next message. A handler that answers without waiting has its Exit on the wire before a later message in the same batch is answered.

Upgrade (real server):
- The 426 comes before authentication: `GET /ws` with a valid bearer token and no `orchestrationProtocol` gets the 426.
- `GET /ws?orchestrationProtocol=2` without credentials gets 401 with `{"_tag":"EnvironmentAuthInvalidError","code":"auth_invalid","reason":"missing_credential","traceId":"..."}`.
- With credentials but no WebSocket upgrade it gets a 400 with no body and no content type.
- A bearer token in the `Authorization` header of the upgrade is accepted; no `wsTicket` is needed for a client that can set headers.

Payloads (real server only; the reference server's methods take any payload):
- A payload that does not decode gets Exit Failure with a `Die` whose defect is the schema error's message, for example `"Missing key\n  at [\"threadId\"]"` for `terminal.write` with `{"nope":1}`.
- Extra payload keys are ignored: `server.probe` with `{"extra":1,"bad":true}` succeeds. This one was seen by hand and is not in the fixture.

Connect sequence of upstream's own client session against the real server (`sessionConnect` in `real-server.json`):
- The socket URL ends `?orchestrationProtocol=2&frameParts=1&ackWindow=4`.
- First frame: `{"_tag":"Request","id":0,"tag":"subscribeServerConfig","payload":{"workspaceSnapshotsOnDemand":true,"discoveryDeltas":true,"checkStampDeltas":true},"traceId":"...","spanId":"...","sampled":true,"headers":[]}`. Requests carry `traceId`, `spanId` and `sampled` even though the server runs with `disableTracing`.
- The server answers with a `snapshot` chunk. It was 82 KB on a fresh data directory, so it came as two messages, the first prefixed with `\u001e`.
- With the descriptor's `wsAckWindow` of 4 in hand, the client does not ack that first chunk.
- The session's probe is `server.probe` with id 1.

### Flow control
Source: `apps/server/src/terminal/OutputProtocol.ts`, read in full.

Plain Effect behaviour:
- After each Chunk the server waits on a latch that only an Ack opens, so one chunk per stream is in flight.
- The Effect client Acks each Chunk after queueing it.

T3 wraps the Protocol with `withOutputWindow`:
- **Count-windowed streams:** `subscribeServerConfig`, `orchestration.subscribeShell`, `orchestration.subscribeThread`.
  - `MAX_PENDING_CHUNKS=8`, a 64 KiB byte budget, and `EVENT_OVERHEAD=128` bytes per event.
  - The server injects Acks itself while the window is not full.
- **Byte-windowed streams:** `terminal.attach`, `terminal.observe`. 64 KiB cap, Acked 1-for-1.
- **`ackWindow>1`:** every stream is windowed lazily, and one client Ack releases `ackWindow` chunks.
  - `ackWindow` is clamped to `1..min(4, 8/2)`.
  - DEFAULT = MAX = 4.
  - The parameter must match `/^\d+$/` (`parseSocketAckWindow`); anything else, including `0`, `2.5` and `+2`, means 1.
- Windows are keyed by `String(requestId)`. A client Ack is passed on to Effect's latch only when it takes a full window to not full; the others are absorbed.

What a client sees, per stream kind (recorded, see [Checked against the running code](#checked-against-the-running-code)):

| `ackWindow` | other streams | count-windowed | byte-windowed |
|---|---|---|---|
| absent or 1 | 1 chunk, then 1 per Ack | 8 chunks, then 1 per Ack | 1 per Ack once 64 KiB is pending |
| 2, 3, 4 | 8 chunks, then N per Ack | 8 chunks, then N per Ack | the same |

- The byte budget also applies to count-windowed streams. Their chunks are charged `EVENT_OVERHEAD` (128) each unless they are terminal events.
- Byte-windowed examples: eight small output events go out before the first Ack is needed; four 20,000-byte ones (each charged 20,271); one 70,000-byte one.

Client side (`session.ts`):
- The client sends one Ack per `effectiveAckWindow` chunks.
- `effectiveAckWindow` comes from `descriptor.capabilities.wsAckWindow`, or else from `environment.capabilities.wsAckWindow` in the first config snapshot.
- Byte-windowed streams are always Acked 1:1.

### Liveness
- **Server** (`apps/server/src/socketHeartbeat.ts`): `withSocketHeartbeat` writes `{"_tag":"Pong"}` after 20 s without a write. This keeps the socket alive behind reverse proxies with 60 s idle timeouts.
- **Client:** `withIdleOnlyClientPings` sends `{"_tag":"Ping"}` after 5 s of inbound silence, then every 5 s. `PING_TIMEOUT` is 15 s.
- The server answers each Ping with a Pong.
- The client counts any frame as a sign of life and otherwise ignores Pongs.

### Frame parts
Source: `packages/shared/src/socketFrameParts.ts`, read in full.
- Applies when the `frameParts` query parameter is present (`searchParams.has`, ws.ts:5160). Its value is not read: `frameParts=0` turns it on too.
- A string frame is split so that no message is over 48 KiB of UTF-8, counting the one-byte prefix. The last part is budgeted for a prefix it does not carry, so a frame of exactly 48 KiB of ASCII goes out as 49,151 bytes and 1 byte.
- Every part except the last is prefixed with `\u001e` (record separator).
- Splits never fall inside a surrogate pair.
- The client joins the parts. While it holds a part, it treats that part as a `{"_tag":"Pong"}` for liveness.

### Socket session lifecycle
- `sessions.markConnected` and `markDisconnected` run around each socket.
- The socket races `sessions.awaitInvalidation(sessionId, proofKeyThumbprint)`. If the session is revoked, the socket closes.
- The route is now built by `makeWsRoute` (ws.ts:5070-5200), which computes the per-connection upload limit; behaviour is otherwise the same. A rejected credential's 401 can carry `credentialFailureReason`.
- For `desktop-bootstrap` subjects the `sec-websocket-extensions` header is deleted, so there is no permessage-deflate.

### Connect sequence
Source: `packages/client-runtime/src/rpc/session.ts`.

1. **First RPC: `subscribeServerConfig`.**
   - Default payload: `workspaceSnapshotsOnDemand:true`, `discoveryDeltas:true`, `checkStampDeltas:true`.
   - Optional flags and digests: `keybindingsDefaultsDigest`, `settingsDefaultsDigest`, `sparseSettings`, `environmentThemes`, `usageLimitSources`, `hostPressure`, `usageLimitsCommand`, `providerCatalogsOnDemand`, `providerCatalogDigests`, `providerStatusDeltas`, `modelCapabilityProfiles`, `omitKeybindings`, `keybindingsOverridesOnly`, `knownConfigDigest`.
2. **The first value is a gate.** It must be `{version:1,type:"snapshot",config}` (or `snapshotUnchanged`, below), and `config.environment.environmentId` must equal the expected environment id. Otherwise the client reports an environment mismatch. If the snapshot fails to decode, the connection is blocked as "unsupported".
   - **`snapshotUnchanged`** (ws.ts:2808-2813). A client with a cached config sends `knownConfigDigest` = `serverConfigSnapshotDigest(cached)`. When it equals the digest of the current config the server sends `{version:1,type:"snapshotUnchanged",serverTime?,lastEventLoopStall?,providerCheckStamps?}` in place of the snapshot, and the client rebuilds the config from its cache. Ignoring the field and sending a full snapshot is what an older server does, so this is optional. The digest is `canonicalJsonDigest` over the config minus its per-connect fields (`packages/contracts/src/server.ts`, `serverConfigSnapshotDigest`).
3. **Probe.** `server.probe` (`{}` → `{serverTime?}`) is used for probing. `serverTime` feeds the clock-skew estimate.

Config stream events are all `{version:1,type,payload}`. The types are:
- `snapshot`
- `snapshotUnchanged`
- `keybindingsUpdated`
- `providerStatuses`
- `settingsUpdated`
- `environmentThemesUpdated`
- `usageLimitSourcesUpdated`
- `hostPressureUpdated`
- `discoveryUpdated`
- `providerStatusDeltas`
- `checkStampsUpdated`
- the compact snapshot forms `compactSnapshot` and `settingsPatched`

Events gated by a capability go only to clients that opted in, because older clients reject unknown types.

## Schema encodings
All payloads go through `Schema.toCodecJson` of the RPC schemas. Use counts are grep counts over `packages/contracts/src`.

| Effect schema | Uses | JSON on the wire |
|---|---|---|
| Branded IDs (ThreadId, ProjectId, EnvironmentId, CommandId, EventId, MessageId, TurnId, RunId, AuthSessionId, …) | many | TrimmedNonEmptyString plus a brand, so a plain string. Encode and decode both trim. |
| `RpcClientId` | | non-negative integer |
| `IsoDateTime` | | `Schema.String` passed through |
| `Schema.DateTimeUtc` | 130 | ISO string (`DateTime.formatIso`) |
| `DateTimeUtcFromString` | 69 | ISO string |
| `Schema.Option(X)` | ~21 (`resourceTelemetry.ts`, server diagnostics, `sourceControl.ts`, `vcs.ts`) | `{"_tag":"Some","value":x}` or `{"_tag":"None"}` |
| `OptionFromNullOr` | | `x` or `null` |
| `NullOr` | 780 | `x` or `null` |
| `optionalKey` | 1048 | key omitted |
| `optional` | 1860 | key omitted, or `null`. `Schema.optional(X)` is `optionalKey(UndefinedOr(X))`: a key that is present with the value `undefined` encodes as `null`, and `null` decodes back to that. The answer key has both forms, for example `historyOrigin: null` in `thread.created` events. |
| `withDecodingDefault` | 289 | absent is filled in on decode |
| `Undefined`, `Void` | | `null` |
| `Number` without an int or finite check | | number, or the strings `"NaN"`, `"Infinity"`, `"-Infinity"` |
| `Int`, `Finite` | | number |
| BigInt | 0 | none in contracts. If added it would be a string via `toCodecStringTree`. |
| `Schema.Uint8Array` | only `ipc.ts` and voice | base64 string. Voice HTTP bodies use raw bytes (`HttpApiSchema.asUint8Array`). |
| `RedactedFromValue` | | the plain value (WebSocket ticket, OAuth codes) |
| `TaggedError` | 182 | `{"_tag":…, ...fields}` |
| `Schema.Defect` | 89 (mostly error `cause`) | An Error becomes `{name,message,cause?}` with no stack. Other values go out as JSON if serializable, otherwise as a formatted string. |
| Exit / Cause | | see Framing |
| `TrimmedString`, `GitRefName` | | trimmed during encode |
| `decodeTo` transforms | 37 | review each one |
| `Schema.suspend` (`chatAttachment.ts` SnapShotAccessibilityNode, `keybindings.ts` KeybindingWhenNode, `ipc.ts` ContextMenuItem) | | recursive JSON |
| `Schema.declare` ParsedJson (`orchestrationV2IdTable.ts`, `orchestrationV2ShellWire.ts`, `settings.ts`) | | custom compact JSON; port by hand |

Forward-compatible helpers in `packages/contracts/src/baseSchemas.ts`:

| Helper | Behaviour |
|---|---|
| `ForwardCompatibleOptional` | drops unreadable values. The wire side is `Schema.Unknown`, so the JSON codec is not applied inside: encoding a value with an `undefined` property fails with "Expected JSON value", and a `null` at an `optional` key inside makes the value unreadable (checked by running upstream's encoder and decoder). |
| `ForwardCompatibleNullable` | maps unreadable values to `null`. A `null` at an `optional` key inside makes the value unreadable here too (checked with upstream's decoder); the encode side was not run separately. |
| `OmittedWhenNull` | `null` encodes as an absent key |
| `ForwardCompatibleArray` | filters out unknown elements. The JSON codec is applied inside the elements as usual (`undefined` → `null`, `NaN` → `"NaN"`, dates → ISO strings; checked by running upstream's encoder). |
| `ForwardCompatibleUnion`, `ForwardCompatibleUnionArray` | unknown tags decode to `UnknownUnionMember`; encoding one is forbidden |

The tag field differs by area:
- `_tag`: Effect errors, Option, Exit, `AuthMcpApprovalDecision`
- `type`: config events, commands, auth access events
- `kind`: stream items

## RPC inventory and minimal subset

### Totals
- `WsRpcGroup` in `packages/contracts/src/rpc.ts` has 281 unique RPCs:
  - 258 `WS_METHODS`
  - 23 `ORCHESTRATION_V2_WS_METHODS` (`packages/contracts/src/orchestrationV2.ts:4449`)
- The group carries `.middleware(RpcScopeAuthorization)`.
- 35 RPCs are streams and 246 are request/response.

Counts by method prefix, from running the contracts at the pin:

| Prefix | Count | Prefix | Count |
|---|---|---|---|
| server | 43 | preview, vcs | 9 each |
| pullRequests | 36 | scheduledTasks | 8 |
| orchestration | 23 | terminal | 7 |
| provider | 18 | workspace | 6 |
| subscribe* (top level) | 13 | mcpGateway | 5 |
| issues | 12 | threadHandoff, mcpApps | 4 each |
| workflows, projects, peerLinks, device, sourceControl | 10 each | homeWidgets, review, projectClone, issueTrackers, git | 3 each |
| | | agentSessions, tools, filesystem, cloud, attachments, assets, secrets | 2 each |
| | | worktreeSetup, threads, shell, guestShare, agentFeedback | 1 each |

### The 23 orchestration methods
dispatchCommand, getTurnDiff, getFullThreadDiff, searchThreads, searchThread, searchThreadStream, getArchivedShellSnapshot, getThreadFamily, getThreadTitles, getThreadLinkMetadata, getWorktreeThreadIds, getOlderSettledThreads, getThreadProjection, getWorkflowScript, getNativeChildWork, stopWorkflow, forceStopThread, getTurnItem, launchThread, subscribeShell, subscribeThread, subscribeCommandOutput, subscribePromptSuggestion.

### The 35 streams
- **orchestration:** searchThreadStream, subscribeCommandOutput, subscribePromptSuggestion, subscribeShell, subscribeThread
- **top-level subscriptions:** subscribeAuthAccess, subscribeDeviceState, subscribeDiscoveredLocalServers, subscribeHtmlPreviewTheme, subscribePreviewEvents, subscribeProjectClones, subscribeResourceTelemetry, subscribeServerConfig, subscribeServerLifecycle, subscribeTerminalMetadata, subscribeVcsBranch, subscribeVcsStatus, subscribeWorktreeSetup
- **homeWidgets:** subscribe
- **provider:** chatgpt.handoff.subscribe, auth.subscribe, install.subscribe
- **cloud:** installRelayClient
- **git:** runStackedAction
- **peerLinks:** subscribeThread
- **pullRequests:** subscribeRefreshes, subscribeLinkedThreadRefreshes
- **scheduledTasks:** subscribe
- **server:** getDatabaseStorage, getStorageCleanupReport, updateServerWithProgress
- **terminal:** attach, observe
- **workflows:** counts, subscribe

### Client group difference
The client uses `WsRpcClientGroup` (`packages/client-runtime/src/rpc/clientGroup.ts`). This is `WsRpcGroup.omit(subscribeShell)` with subscribeShell added back, using a compact success schema (`withCompactShellStreamItemWire`) and a decode cache.

### Scopes and permissions
Sources:
- `apps/server/src/auth/RpcAuthorization.ts` (read in full)
- `packages/contracts/src/clientRpcPermissions.ts` (`CLIENT_GUARDED_RPC_SCOPES`, mostly read)

`RPC_REQUIRED_SCOPES` covers every method. New at the pin: `homeWidgetsSubscribe`, `issuesSummaries`, `pullRequestsArtifacts` and `sourceControlPublishHost` need `orchestration:read`; `secretsStorePasted`, `homeWidgetsDelete` and `homeWidgetsApplyEdits` need `orchestration:operate`.

The 18 scopes:
`orchestration:read`, `orchestration:operate`, `settings:write`, `providers:manage`, `environment:maintain`, `preview:operate`, `diagnostics:read`, `terminal:read`, `terminal:operate`, `source-control:write`, `filesystem:read`, `filesystem:write`, `review:write` (legacy; grants nothing), `access:read`, `access:write`, `relay:read`, `relay:write`, `relay:configure`.

Payload-dependent rules:

| Method | Extra scopes required |
|---|---|
| `serverRetryResourceTelemetry` | `environment:maintain` and `diagnostics:read` |
| `assetsCreateUrl` | `filesystem:read` for the workspace-file, media-file, draft-workspace-file and native-app-icon (app-path) resources. Other resources need `orchestration:read`. |
| `serverUpdateSettings` | `requiredScopesForServerSettingsPatch`, plus `providers:manage` when `providerInstanceMutation` is present |
| `deviceSimlockIdentity`, `deviceEasAccount`, `serverListTextGeneratorModels` | `settings:write` and `providers:manage` when the payload contains a secret reference |
| `secretsAnswerRequest` | with a reference answer: `orchestration:operate` and `providers:manage` |
| `projectsMutate` | `requiredScopesForProjectMutation` |
| `gitPreparePullRequestThread` | extra scopes in worktree mode with a threadId |
| `gitRunStackedAction` | extra scopes for `create_pr` or `commit_push_pr` with a threadId |
| `peerLinksPairLink` | `access:write` plus the scopes of the access level being handed out |
| `guestShareCreate` | `access:write` and `orchestration:read` |
| `launchThread`, `dispatchCommand` (`message.dispatch`, `queued-run.edit`, `delegated_task.request`) | `providers:manage` when the command carries a provider sign-out prompt |
| `deviceList` | `orchestration:operate` with `retryHostId` or `updateTool` |
| `secretsStorePasted` | `providers:manage` when the payload has `reference` |

A denied request fails with:
```json
{"_tag":"EnvironmentAuthorizationError","message":"The authenticated token is missing required scope: X.","requiredScope":"<legacy parent>","requiredPermission":"X"}
```

`legacyParents` maps each newer scope to the legacy scope reported in `requiredScope`:

| Scope | Legacy parent |
|---|---|
| `filesystem:read`, `diagnostics:read` | `orchestration:read` |
| `settings:write`, `providers:manage`, `environment:maintain`, `preview:operate`, `source-control:write`, `filesystem:write` | `orchestration:operate` |
| `terminal:read` | `terminal:operate` |
| `relay:configure` | `relay:write` |

`authScopeResponse` returns `{scopes, permissions}`:
- `scopes` holds only the legacy subset: `orchestration:read`, `orchestration:operate`, `terminal:operate`, `review:write`, `access:read`, `access:write`, `relay:read`, `relay:write`.
- `permissions` holds the full set.

### Minimal boot-and-chat subset
Traced from these client files:
- `packages/client-runtime/src/rpc/session.ts`
- `connection/supervisor.ts`
- `operations/commands.ts`
- `state/environmentShells.ts`, `state/environmentThreads.ts`, `state/assetUrlMinter.ts` (at `5c94125b` these calls were in `state/shell.ts`, `threads.ts` and `assets.ts`)

The call sites were found by grep. The internals of these files were not read.

1. **`subscribeServerConfig`** (stream, `orchestration:read`). The first-snapshot gate is described under Connect sequence.
2. **`server.probe`** (`{}` → `{serverTime?}`, read), from `session.ts`. **`server.getConfig`** is used by the supervisor to refresh the config.
3. **`orchestration.subscribeShell`** (stream, read). It can fall back to `GET /api/orchestration/shell`.
4. **`orchestration.subscribeThread`** (stream, read). `orchestration.getTurnItem` (`state/environmentThreads.ts`) and `getThreadProjection` (`operations/commands.ts`) are called on demand.
5. **`orchestration.dispatchCommand`** (operate). The union starts at `OrchestrationV2Command` (`orchestrationV2.ts:3548`) and has 60 command types at the pin. Chat needs:
   - `message.dispatch`, with a start mode of `start_immediately`, `queue_after_active`, `steer_active` (with `targetRunId`), `restart_active` (with `targetRunId`) or `defer_start`
   - `run.interrupt`
   - `thread.stop`
   - `runtime-request.respond`, the approval and user-input reply (**inferred** from the name)
6. **`orchestration.launchThread`** (operate), which creates a thread and its first message.
7. **Attachments only:**
   - `assets.createUrl` (`state/assetUrlMinter.ts`)
   - `assets.persistChatAttachments` (`operations/commands.ts`)
   - `attachments.createUploadUrl` (operate) plus the upload HTTP route

Other command types seen in the union include:
- **thread lifecycle:** `thread.create`, `thread.archive`, `thread.unarchive`, `thread.delete`, `thread.settle`, `thread.auto-settle`, `thread.unsettle`, `thread.snooze`, `thread.unsnooze`, `thread.auto-settle.set`
- **thread organisation:** `thread.pin`, `thread.unpin`, `thread.pin.reorder`, `thread.active.reorder`, `thread.tag.set`, `thread.tool-overrides.set`, `thread.visit`, `thread.mark-unread`, `thread.metadata.update`, `thread.group.set`
- **thread links:** `thread.pull-request.*`, `thread.issue.*`
- **thread settings:** `thread.title.regeneration.complete`, `thread.runtime-mode.set`, `thread.interaction-mode.set`, `thread.model-selection.set`
- **guest and user input:** `thread.guest-share.close`, `thread.guest-message.dismiss`, `thread.user-input.dismiss`
- **runs and sessions:** `provider-session.detach`, `prepared-run.{release,progress,fail,retry}`, `notification.delivery.accept`, `subagent.stop`, `run.output.submit`, `provider.switch`
- **queue:** `queued-message.promote-to-steer`, `queue.resume`, `queued-run.{start,reorder,cancel,edit}`
- **checkpoints and branching:** `checkpoint.rollback`, `thread.fork`, `thread.merge_back`
- **delegated tasks:** `delegated_task.{request,wake-policy,completion-delivery.acknowledge,completion-delivery.dispose}`
- **records:** `thread.created.record`

Other methods the client calls on load, such as `getThreadTitles`, `getThreadFamily`, `getArchivedShellSnapshot`, `getThreadLinkMetadata`, `getOlderSettledThreads` and `searchThreads`, are UI polish. A minimal server should fail them cleanly rather than leave them hanging. Whether every UI path tolerates those failures is **inferred**.

## HTTP routes
Sources:
- `apps/server/src/server.ts` (`layerMakeRoutes`)
- `apps/server/src/environmentHttp.ts` (lines 560–890 plus a grep of every endpoint)
- `apps/server/src/http.ts` (full)

| Method and path | Auth | Purpose |
|---|---|---|
| GET `/.well-known/t3/environment` | none | Descriptor (see Versioning) |
| GET `/ws` | ticket or cookie | RPC socket |
| GET `/api/auth/session` | optional Bearer | Session state and auth descriptor |
| POST `/api/auth/browser-session` `{credential}` | pairing credential | Sets the cookie; returns `{authenticated:true,scopes,permissions,sessionMethod,expiresAt}` |
| POST `/oauth/token` | form body (RFC 8693) | Bootstrap or renew a Bearer/DPoP token |
| POST `/api/auth/websocket-ticket`, `/api/auth/websocket-ticket/:use` (`rpc`\|`media`) | session | 5-minute WebSocket ticket |
| POST `/api/auth/pairing-token`, `/api/auth/pairing-links/revoke`, `/api/auth/clients/revoke`, `/api/auth/clients/revoke-others`, `/api/auth/connect-devices/approve`, `/api/auth/connect-devices/revoke` | session | Access management |
| GET `/.well-known/oauth-protected-resource`, `/.well-known/oauth-protected-resource/mcp`, `/.well-known/oauth-authorization-server` | none | MCP OAuth metadata |
| POST `/oauth/mcp/register`, GET `/oauth/mcp/authorize`, POST `/oauth/mcp/approval`, `/oauth/mcp/decision`, `/oauth/mcp/token`, `/oauth/mcp/revoke` | MCP OAuth | MCP auth |
| GET `/api/orchestration/shell?resumeFrom=` | session + orchestration protocol header | Shell snapshot before the socket opens, or `resumable` when the socket can replay |
| GET `/api/orchestration/threads/:threadId`, `.../transcript`, `.../bounded`, `.../history` | session + protocol header | Thread snapshots |
| GET `/api/projects`, POST `/api/projects/mutate` | session | Projects |
| POST `/api/pull-requests/diff` | session | |
| POST `/api/preview/open` `{threadId,url}` | session with `preview:operate` | Open an http(s) URL (≤2048) as a tab in the thread; returns `{target}`, `"app"` or `"system"` |
| `/api/voice/...` (~30 routes) | session | Voice |
| `/api/connect/{link-proof,relay-config,link-state,reachability,unlink,preferences,live-activity-preference}`, `/api/t3-connect/health`, `/api/t3-connect/mint-credential` | various | Connect/relay |
| POST `/api/peer-link/client-pairing` | | Peer links |
| POST, PUT, PATCH, GET `/api/hooks/:hookId/:token` | token in path | Webhooks |
| POST `/api/observability/v1/traces` | `orchestration:operate` | OTLP traces. Accepts a compressed body (1 MiB decompressed at most); answers 204 even when forwarding fails (was 502) |
| `DESKTOP_READINESS_PROOF_PATH` (with a challenge parameter) | challenge | Desktop readiness |
| GET `<ASSET_ROUTE_PREFIX>/*` | signed URL | Range, ETag, CSP sandbox |
| POST `<ATTACHMENT_UPLOAD_ROUTE_PREFIX>/<token>` | token | Content-Length must match the reservation; returns 204. Over 50 MB only on a direct route, else 413 "This connection accepts files up to 50 MB." A long upload is exempt from the request timeout |
| GET `*` | none | Static SPA |

Route layers I did not read: GuestHttp, LinkThreadHttp, DeviceHubProxy, ServerBrowserStream (`/api/preview-stream`), PreviewTunnel (`/api/preview/tunnel`), the speech stream routes, McpGatewayHttp (`/mcp/up/...`), McpHttpServer (`/mcp`).

Global middleware:
- A command-readiness gate: requests wait for startup to finish.
- CORS (`apps/server/src/httpCors.ts`):
  - wildcard origin, with credentials allowed for dev origins; skipped for `/mcp`
  - allowed headers: `authorization, b3, traceparent, content-type, content-encoding, dpop, if-none-match, if-modified-since, range, x-t3-orchestration-protocol`
  - exposed headers: `etag, content-range, content-encoding`
  - `maxAge` 600
- Compression: zstd, br, gzip, deflate; `minSize` 512 (levels zstd 5, br 5, gzip 6). In-memory bodies up to 64 KiB are compressed synchronously. A compressed response has `content-length`, `vary: Accept-Encoding` and a weak (`W/`) ETag. Compressed hashed build assets are cached per encoding and ETag.
- API body limit: 1 MiB.

Error contract (`environmentHttp.ts`): request-invalid reasons gain `project_not_empty` and `session_key_required`; internal reasons gain `preview_open_failed`; the bounded thread route takes a `historyGap` query and history takes `throughStart=1`; the voice cloud-keys route takes `warm`. What the history parameters do is in note 12's area and was not traced here.

SSE helper (`apps/server/src/eventStreamResponse.ts`):
- each event is `data: <json>\n\n`
- `: ping\n\n` every 20 s
- headers `cache-control: no-store, no-transform` and `x-accel-buffering: no`

## Auth

### Token format
Source: `apps/server/src/auth/PayloadSigner.ts`, read in full.
- A token is `base64url(JSON claims) + "." + base64url(HMAC-SHA256(claims part))`.
- At the pin a token or ticket with a further `.` segment is rejected, as is a signature that is not canonical base64url.
- Session checks run in this order: unknown session, revoked, `exp` claim, the row's own expiry (now checked for every token). A WebSocket ticket reports revoked before expired. A 401 `EnvironmentAuthInvalidError` may carry `credentialFailureReason`: `session_expired` or `session_revoked`.
- The key is the 32-byte random secret `server-signing-key` in `ServerSecretStore`. Signing uses Effect `crypto/Mac` `hmacSha256`.

Session claims:
```
{v:1|2, kind:"session", sid:<uuidV4>, sub, scopes, method:"browser-session-cookie"|"bearer-access-token"|"dpop-access-token", jkt?, rtc?, plk?:1, rnw?:1, iat:<ms>, exp:<ms>}
```

WebSocket ticket claims:
```
{v:1, kind:"websocket", sid, aud?:"rpc"|"media", jkt?, iat, exp}
```

Lifetimes and storage:
- Tickets last 5 minutes. Cookie and bearer tokens default to 30 days. DPoP access tokens last one hour; a one-time link with subject `one-time-token` gives the session row a rolling 30-day renewal window. The administrative startup code does not.
- `/oauth/token` renews via token exchange (`subject_token_type=urn:ietf:params:oauth:token-type:access_token`), not a separate refresh token. It checks the signed `rnw` claim, proof key and unrevoked row deadline, consumes the proof, and reissues the same session ID even if the old access token has expired. Onboarding requests DPoP only when the descriptor advertises `accessTokenRenewal` and the client can sign.
- Sessions are also DB rows (`AuthSessionRepository`) with revocation and `lastConnectedAt`, so a valid signature alone does not authenticate a request.

### Credential precedence
The first match wins:
1. cookie `<cookieName>`
2. `Authorization: Bearer`
3. `Authorization: DPoP`
4. legacy cookie `t3_session`
5. dev cookie, only when there is no Authorization header

### Cookie name
Source: `apps/server/src/auth/utils.ts`.

| Mode | Cookie name |
|---|---|
| desktop | `t3_session_<port>` |
| remote-reachable, not dev | `t3_session_<sha256(environmentId)[0:12]>` |
| otherwise | `t3_session_<port>_<sha256(stateDir)[0:12]>` |

The hash is `node:crypto` sha256. The name is published as `sessionCookieName` in the auth descriptor.

### Origin check for cookie auth
A cookie-authenticated request is rejected when `Origin` is present and matches none of:
- `same-origin`, per `Sec-Fetch-Site` (`same-site` alone does not count)
- the Host or X-Forwarded-Host
- a trusted origin: devUrl, `t3code://app`, `t3code-dev://app`, devAllowedOrigins

### DPoP
Sources: `apps/server/src/auth/dpop.ts` and `packages/shared/src/dpop.ts` (verify path), both read in full.

Proof JWT:
- Compact JWT. Header `{typ:"dpop+jwt", alg:"ES256", jwk:{kty,crv,x,y}}`. A `d` field is forbidden.
- Payload `{htm, htu, jti, iat:<seconds, int>, ath?}`.

Values the server computes:
- Thumbprint: `base64url(sha256(stableStringify({crv,kty,x,y})))`.
- `ath`: `base64url(sha256(accessToken))`.

Verification, in order:
1. thumbprint against the expected thumbprint
2. `htm` against the request method (case-insensitive)
3. `htu` against `normalizeDpopHtu(url)`, which parses with `URL`, strips query and fragment and serializes. The environment server derives the URL from `Host` and accepts `X-Forwarded-Proto: https` for TLS-terminating proxies.
4. `ath`, when an access token is expected
5. the P-256 signature (compact, over `sha256(header.payload)`); x and y must each be 32 bytes, and x, y and the signature must be canonical base64url
6. `|now − iat| ≤ 300 s`

Failure codes map to the reasons returned to the client:
- `time_window` → `time_window`
- `key_mismatch` → `key_mismatch`
- `method_mismatch`, `url_mismatch` → `request_mismatch`
- `access_token_hash_mismatch` → `token_mismatch`
- everything else → `invalid_proof`

Replay protection:
- The server creates the secret `dpop-proof-<base64url(sha256("<thumbprint>:<jti>"))>`, with body lines `thumbprint=`, `jti=`, `iat=` and `consumedAt=`.
- If the secret already exists, the request fails with reason `replay`.
- `checkRequestDpopProof` verifies a proof without consuming it. Bootstrap exchanges do not consume it, with one exception new at the pin: an exchange that creates a renewable session (a plain pairing link with a proof key) does. Renewal, protected requests and proof-bound upgrades consume it. A `dpop` header on the token exchange is checked even when empty. The environment server has no nonce challenge or nonce claim check; its `www-authenticate` challenge is `DPoP`.

Binding rules:
- A token that has `jkt` requires `Authorization: DPoP` and a proof.
- A DPoP header on a token without `jkt` fails.
- On the WebSocket the proof comes from the `dpop` header or the `?dpop=` query parameter.

### WebSocket upgrade auth
- If `wsTicket` is present:
  - The ticket is verified and its `aud`, if present, must match the route (`rpc` here). The legacy bare endpoint omits it, and an unbound ticket can be reused until expiry unless its session ends first.
  - Only a ticket minted for `rpc` from a DPoP session carries `jkt`. The upgrade proof hashes the ticket in `ath`; its replay marker prevents reusing the proof, not reusing the ticket with a new proof.
- Otherwise the upgrade falls back to normal request auth, which in practice is the cookie.
- Sessions whose subject is `mcp-client` are rejected everywhere except `/mcp`.

### Policy and bootstrap
`apps/server/src/auth/EnvironmentAuthPolicy.ts`, read in full.

Policy:
- A remote-reachable host gives `remote-reachable`.
- Otherwise desktop mode gives `desktop-managed-local`.
- Otherwise `loopback-browser`.
- `unsafe-no-auth` also exists in the contract. I did not trace where it is used.

`bootstrapMethods`:

| Case | Methods |
|---|---|
| `desktop-managed-local` | `["desktop-bootstrap"]` |
| desktop mode and remote-reachable | `["desktop-bootstrap","one-time-token"]` |
| otherwise | `["one-time-token"]` |

The rest of the descriptor:
- `sessionMethods` is always `["browser-session-cookie","bearer-access-token","dpop-access-token"]`.
- `serverUpdateScope` is `environment:maintain`.

Pairing codes:
- 12 characters from the alphabet `23456789ABCDEFGHJKLMNPQRSTUVWXYZ`.
- `POST /api/auth/pairing-token` takes `bindToSessionKey:true` (ignored for `purpose:"peer-link"`): the code can then be redeemed only with the caller's DPoP key. A caller without one gets invalid request `session_key_required`. Capability `sessionKeyPairing`. Issuing a code re-checks that the caller's session is still active.
- MCP approval codes look like `READ|SUPERVISED|EDITS|AUTO|FULL-XXXXXXXXXXXX`.
- The startup pairing URL is `<base>/pair#token=<credential>`. The hosted pairing URL also keeps the secret in the fragment.

Token exchange (`POST /oauth/token`, form-encoded):
- Fields:
  - `grant_type=urn:ietf:params:oauth:grant-type:token-exchange`
  - `subject_token`
  - `subject_token_type`: `urn:t3:params:oauth:token-type:environment-bootstrap`, or the access-token type to renew
  - `requested_token_type`
  - `scope?`, `client_label`, `device_type`, `os`
- Response: `{access_token, issued_token_type, token_type:"Bearer"|"DPoP", expires_in, scope}`.
- A DPoP token is renewable only when it came from a plain pairing link: method `one-time-token` and the PAIRING_LINK subject. I did not read the RENEWABLE_* TTL values.
- A non-renewable DPoP token lasts 1 hour.
- A desktop-bootstrap exchange replaces the active session for the same subject and method.

Scope grants:
- The default grant is `AuthStandardClientScopes` (16 scopes).
- The administrative grant adds `relay:configure`.

Other notes:
- Guest links are HMAC tokens, not sessions (GuestShareService, not read).
- The reusable dev token `T3CODE_DEV_AUTH_TOKEN` is accepted only by dev servers.
- Crypto in use:
  - HMAC-SHA256 via Effect `crypto/Mac`
  - `SecureRandom` uuidV4
  - `node:crypto` sha256 for cookie names
  - `Digest` sha256 for ETags and DPoP replay keys
  - P-256 via `@noble/curves`

## Versioning and capabilities
- `ORCHESTRATION_PROTOCOL_VERSION = 2`. On `/ws` it is sent as the query parameter `orchestrationProtocol`. The header `x-t3-orchestration-protocol` is for the HTTP API and is not accepted on `/ws`.
- Descriptor at `GET /.well-known/t3/environment`:
  ```
  {environmentId, label, platform:{os, arch, machine?}, serverVersion, orchestrationProtocolVersion?, databaseMigration?, alwaysOn?, capabilities}
  ```
- `capabilities` (defined in `packages/contracts/src/environment.ts`) is a struct of 107 fields at the pin, mostly optional booleans, among them:
  - `wsAckWindow` (int)
  - `serverSelfUpdate`
  - `serverInstallation`
  - `fileAttachments.maxUploadBytes`
- `repositoryIdentity` defaults to false.
- The client check is in `packages/client-runtime/src/connection/compatibility.ts`: `descriptor.orchestrationProtocolVersion ?? 1` must equal 2.
  - If the server is newer, the client is blocked as "client not supported".
  - If it is older, the client is blocked as "requires newer server".
- Features are gated on individual capability flags. A Rust server can leave most flags out and get a reduced UI. That absent means false is **inferred**. Advertise only what is implemented.

## Subscriptions

### Thread
`subscribeOrchestrationV2Thread`, `apps/server/src/ws.ts:1505`.

Input:
- `threadId`, `afterSequence?`, `requestCompletionMarker?`
- `acceptBoundedSnapshot?`, `acceptDeferredWork?`, `acceptDeferredTurns?`
- `acceptCompactTurnItems?`, `acceptDedupedBodies?`, `acceptCompactIds?`
- `acceptTextDeltas?`, `acceptCompactItemBodies?`, `acceptPrunedOffWindowMessages?`

Without a cursor, the stream sends in order:
1. `{kind:"snapshot", snapshotSequence, projection}`, or a bounded snapshot
2. `{kind:"synchronized"}`, only if `requestCompletionMarker` was set
3. live events `{kind:"event", sequence, event}` after `snapshotSequence`

With `afterSequence`, the server replays events up to the high-water mark if the replay fits the budget. It checks:
- `THREAD_RESUME_MAX_REPLAY_EVENTS`
- a raw-byte limit
- that the events were not pruned
- that the create event is present
- `decideThreadResume`

If any check fails, it falls back to a snapshot. Clients dedupe by sequence.

### Shell
`subscribeOrchestrationV2Shell`, `apps/server/src/ws.ts:1791`.

Input:
- `afterSequence?`
- `httpSnapshotFallback?`
- `knownProjectIdentities?`
- `requestCompletionMarker?`
- `omitIdleSubagents?`, `omitOlderSettled?`
- `compactShell?`, `compactIds?`
- `acceptShellDeltas?`

Items:
- `project.updated` and `project.removed`
- thread shell items
- `snapshot-required`, sent when `httpSnapshotFallback` is set and a resume is impossible. The client then fetches `GET /api/orchestration/shell`.
- `synchronized {throughSequence?}`

Behaviour:
- Events are batched: up to 512 events within 50 ms.
- `guardShellChains` applies to partial snapshots.
- `skipUnchangedThreadShells` is used unless `acceptShellDeltas` is set.
- The client decodes subscribeShell with the compact wire, so the server must emit that form when `compactShell` is requested. The format is in `orchestrationV2ShellWire.ts`, unread in this pass; see note 12.

### Shared behaviour
- `apps/server/src/rpcInitialItems.ts` sends a stream's initial items as a single Chunk.
- The HTTP pre-socket shell snapshot `GET /api/orchestration/shell?resumeFrom=` answers `resumable` instead of a snapshot when the socket can replay from that point.

## Serving the web app
Source: `apps/server/src/http.ts`, read in full.

Path handling:
- `/` serves `/index.html`.
- Path traversal is rejected.
- A path without an extension maps to `<path>/index.html`.
- A missing file falls back to the root `index.html` (SPA routing).
- A file with no known MIME type takes it from `mediaMimeTypeFromExtension`.
- `If-None-Match` now matches only quoted entity tags (`W/` optional), and `*` only as the whole header.
- A download's ASCII `Content-Disposition` fallback replaces a `%` that precedes two hex digits.

Caching and headers:
- Files listed in `.vite/manifest.json` that match `assets/<name>-<8 chars>.<ext>` get `Cache-Control: public, max-age=31536000, immutable`. Everything else gets `no-cache`.
- HTML responses get `Content-Security-Policy: frame-ancestors 'none'` and `X-Frame-Options: DENY`, and no ETag.
- Other files get a weak ETag `W/"<sizehex>-<mtimehex>"` and `Last-Modified`, and answer 304 when they match (`httpConditional.ts`).

Dev mode: on loopback, requests redirect to devUrl.

The Rust server can serve the unmodified `apps/web` build output.

## Type generation feasibility
- The repo has no JSON Schema or OpenAPI exporter for contracts. Generators exist only for `effect-acp` and `effect-codex-app-server`.
- Effect 4.1.3+ ships `effect/rpc/OpenRpc.fromRpcGroup`. It builds OpenRPC 1.3.2 with JSON Schemas taken from the canonical JSON codec.
  - **Run:** on Effect 4.2.0, at `5c94125b`, it emitted all 275 methods in about a second, as Draft-07. It is not enough to generate types from: only 36 schemas are named and the rest are inlined anonymously (8.6 MB), brands are gone (`Schema.brand` keeps the AST of the schema it brands, so every id is the same node), decoding defaults are not recorded, and the forward-compatible wrappers and the ParsedJson declarations come out as `unknown`.
  - The first attempt's `tools/contracts-export/export.mjs` (not in this branch) therefore walks the codec AST itself (`toCodecJsonAST`, the function behind `Schema.toCodecJson`), names schemas after upstream's exports, and reads each decoding default by running upstream's decoder. It reads the checkout without writing to it. See its README.
- `HttpApi` could likewise emit OpenAPI for the HTTP routes. **Inferred**.
- Needs hand work:
  - trimming transforms (IDs, TrimmedString, GitRefName)
  - checks and filters
  - the `_tag` encoding of Option
  - forward-compatible unions
  - ParsedJson compact wires
  - the client-only compact shell wire
  - `suspend` recursion
  - NaN/Infinity encoded as strings
  - the payload-dependent scope rules
- Recommendation: generate the types, then pin them with golden-file tests captured from the TypeScript server.

## Traps
1. **Effect versions.** The runtime is effect 4.2.0 (the pnpm catalog plus `patches/effect@4.2.0.patch`, which touches only `ai/Mcp*` files), and the vendored source in `.repos/effect` is now 4.2.0 as well.
2. **Ack windows.** If the server waits for an Ack after every chunk while the client Acks only every N chunks, streams stall. The self-injected Acks and the window sizes must match exactly.
3. **Encodings.** Void is `null`, not an absent key. Option is `{_tag}`, not a nullable value.
4. **ID trimming.** IDs are trimmed on decode. Without the trim, an id that arrives with surrounding whitespace will not match its stored, trimmed form.
5. **Unrequested events.** Sending a config event the client did not opt into, or a compact form it did not request, breaks older clients.
6. **The first config snapshot is a gate.** If it fails to decode, or its `environmentId` does not match the descriptor, the client permanently blocks the environment.
7. **Idle Pong.** Without the 20 s heartbeat, proxies with 60 s idle timeouts cut sockets.
8. **Frame-part marker.** The marker is `\u001e`, and splitting applies only with `frameParts=1`.
9. **Cookie names hash `environmentId` or `stateDir`.** If either changes, every user is logged out.
10. **DPoP proofs are single-use on authenticated requests and renewal, not bootstrap.** Keep the replay store. `htu` normalisation must match `dpopCommon.ts` exactly.
11. **No permessage-deflate** for `desktop-bootstrap` sockets.
12. **Upgrade headers are merged into every Request's headers.** Handlers may read `origin` and other headers from there.
13. **The 426 response is a contract.** Its JSON body and status code must not change.

## What a Rust port needs
Rough sizes, in order:
1. **Envelope codec and socket loop** (~1.5k LOC): Request, Chunk, Exit, Ack, Interrupt, Ping and Pong; batches; one task per request; interrupts; Defect handling.
2. **Flow control** (~600): count and byte windows, `ackWindow`, heartbeat, frame parts.
3. **Auth** (~2.5k): HMAC tokens, session DB, cookie naming and the Origin check, Bearer, DPoP (P-256), tickets, `/oauth/token`, browser-session, pairing codes, the descriptor.
4. **Scope table** (~800): all 281 methods plus the payload rules.
5. **Codegen** (~1k of script and fixups) plus hand-written codecs (~1.5k).
6. **HTTP surface** (~1.5k): descriptor, auth routes, orchestration snapshots, assets and uploads, static SPA, CORS, compression.
7. **Subscriptions** (~2k, excluding the orchestration engine): config, shell and thread, with resume and compact forms.
8. **The remaining ~270 RPCs**, added gradually. Until then, unimplemented methods return a clean Fail or Die.

## Open questions
- ~~Does effect 4.2.0 change `RpcMessage` or the request id type?~~ No. Answered under [Checked against the running code](#checked-against-the-running-code).
- The exact compact shell wire and ParsedJson formats. These were read later; see note 12.
- The `normalizeDpopHtu` rules, and the RENEWABLE_* TTLs in `SessionStore.ts`.
- The desktop bootstrap credential flow (`apps/web/src/connection/desktopLocal.ts`, `startupAccess.ts`).
- The route layers not read: guest, link-thread, device hub, preview stream and tunnel, MCP.
- Does the web UI tolerate errors from the non-minimal RPCs it calls on load?

## Coverage
The line ranges and lists below are the first read, at `5c94125b`, moved to the pin's line numbers. The correction pass read the diffs of the files named under "Changed since 5c94125b", not the files anew.

**Read fully:**
- docs/internals: `01_architecture.md`, `04_environment-auth.md`, `05_remote.md`, `09_connection-runtime.md`
- Effect: `.repos/effect/packages/effect/src/rpc/RpcMessage.ts`, `RpcSerialization.ts`
- server:
  - `apps/server/src/socketHeartbeat.ts`, `rpcInitialItems.ts`, `eventStreamResponse.ts`, `httpCors.ts`, `httpConditional.ts`, `http.ts`
  - `apps/server/src/terminal/OutputProtocol.ts`
  - `apps/server/src/auth/RpcAuthorization.ts`, `PayloadSigner.ts`, `utils.ts`, `dpop.ts`, `EnvironmentAuthPolicy.ts`
- shared: `packages/shared/src/socketFrameParts.ts`, and the verify path of `packages/shared/src/dpop.ts`
- client: `packages/client-runtime/src/rpc/session.ts`, `protocol.ts`, `clientGroup.ts`, and `packages/client-runtime/src/connection/compatibility.ts`
- contracts: `packages/contracts/src/auth.ts`, `environment.ts`, `baseSchemas.ts`

**Read partially:**
- Effect:
  - `RpcServer.ts` (100–1260, 1776–1888)
  - `RpcClient.ts` (360–760)
  - `Schema.ts`, `SchemaTransformation.ts`, `SchemaAST.ts`, `internal/schema/toCodec.ts` (codec sections only)
  - `Rpc.ts` (exitSchema)
  - `OpenRpc.ts` (header)
- server:
  - `apps/server/src/ws.ts` (1179–1990, 4300–4899; handler bodies 1991–4300 not read)
  - `apps/server/src/server.ts` (900–1060, 1300–1409)
  - `apps/server/src/environmentHttp.ts` (560–890 plus a grep of endpoints)
  - `apps/server/src/auth/EnvironmentAuth.ts` (680–1240, 1500–1670)
  - `apps/server/src/auth/SessionStore.ts` (488–767 plus grep)
  - `apps/server/src/ws.test.ts` (1990–2250)
- contracts:
  - `packages/contracts/src/rpc.ts` (1–140, 440–840, 2280–2980)
  - `packages/contracts/src/clientRpcPermissions.ts` (most of it)
  - `packages/contracts/src/orchestrationV2.ts` (the command union at 3642–4192 by grep)
- client: call sites in `packages/client-runtime/src` (by grep)

**Not read:**
- auth: `PairingGrantStore.ts`, `McpOAuth*`, `auth/http.ts`, `ServerSecretStore.ts`, `ReusableDevAuth.ts`, `replayMarkers.ts`, `packages/shared/src/dpopCommon.ts`
- server environment and orchestration: `apps/server/src/environment/*`, `startupAccess.ts`, `orchestration-v2/http.ts`, `ShellStream.ts`, `ThreadStream.ts`
- contracts: `orchestrationV2ShellWire.ts`, the `server.ts` contracts (ServerConfig, ServerConfigStreamEvent), `ipc.ts`
- client runtime: `connection/{supervisor,registry,resolver,routes}.ts` (beyond grep), `rpc/client.ts`, `rpc/http.ts`, state internals, `authorization/`
- web app: `apps/web/src/rpc/`, `apps/web/src/connection/`
- route layers: GuestHttp, LinkThreadHttp, DeviceHubProxy, PreviewTunnel, McpGatewayHttp, McpHttpServer
