// Names every hand-written JavaScript function upstream's schemas run, so that
// talia can run a Rust version of it.
//
// A function is recognised by a hash of its source. When upstream edits one,
// the export fails with the new source: port the change, then add the hash.
import { createHash } from "node:crypto";

import { captures } from "./closures.mjs";

export const sourceHash = (fn) =>
  createHash("sha1").update(fn.toString().replace(/\s+/g, " ")).digest("hex").slice(0, 10);

/** The variables `fn` closes over, as parameters of the same names. */
const vars =
  (name, names, params = (found) => found) =>
  async (fn, ctx) => ({ f: name, ...(await params(await captures(fn, names), ctx)) });

const plain = (name) => async () => ({ f: name });

const sorted = (set) => [...set].sort();

// ---------------------------------------------------------------------------
// Checks written with `Schema.makeFilter`
// ---------------------------------------------------------------------------

export const predicates = {
  // (value) => value.trim().length > 0
  cb6a30173a: plain("nonBlank"),
  "74e5f5c70f": plain("nonBlank"),
  // RESERVED_MCP_SERVER_NAMES.has(name) ? `"${name}" is reserved for T3 Code.`
  b062a8847f: vars("reservedMcpServerName", ["RESERVED_MCP_SERVER_NAMES"], (v) => ({
    names: sorted(v.RESERVED_MCP_SERVER_NAMES),
  })),
  // trimAsciiWhitespace(value).length > 0
  "1fd33cfdef": plain("nonBlankAscii"),
  // citation.end > citation.start && citation.text.trim().length > 0
  "339543eb33": plain("citationRange"),
  // no `undefined` item
  "87fcf384a6": plain("noHoles"),
  // accessibility tree node and size limits
  "0678dd4588": vars(
    "accessibilityTreeLimits",
    ["SNAP_SHOT_ACCESSIBILITY_MAX_NODES", "SNAP_SHOT_ACCESSIBILITY_MAX_SERIALIZED_CHARS"],
    (v) => ({
      nodes: v.SNAP_SHOT_ACCESSIBILITY_MAX_NODES,
      chars: v.SNAP_SHOT_ACCESSIBILITY_MAX_SERIALIZED_CHARS,
    }),
  ),
  // dictionary terms and aliases unique after trim, NFC and lower case
  a364fba7a4: plain("uniqueSpellings"),
  e11b2c69e3: plain("uniqueHostIds"),
  d4ab536cc4: plain("hostIdNotLocal"),
  "71c24570d3": plain("idleBelowSessionMinutes"),
  // new URL(value) is http(s) without credentials, query or fragment
  "41d4d6a2b9": plain("bareHttpUrl"),
  "890db76448": vars("viewportArea", ["PREVIEW_VIEWPORT_MAX_AREA"], (v) => ({ max: v.PREVIEW_VIEWPORT_MAX_AREA })),
  a15647681e: plain("shortcutHasModifier"),
  "15cb48b582": plain("compactConfigHasSettings"),
  // JSON.stringify(payload).length <= 64_000 && isJson(payload)
  "6ff8321c15": async () => ({ f: "jsonSizeAtMost", max: 64_000 }),
  d6ece0ec46: plain("lineRange"),
  "94451fb9c9": plain("indexRange"),
  "51eeb8145b": plain("httpUrl"),
  // !NAME_BREAKING_CHARACTER.test(name)
  "9104cc95af": vars("excludesPattern", ["NAME_BREAKING_CHARACTER"], (v) => ({
    source: v.NAME_BREAKING_CHARACTER.source,
    flags: v.NAME_BREAKING_CHARACTER.flags,
  })),
  f892b9609e: vars("knownKindDecodesInFull", ["knownKinds"], (v) => ({ known: sorted(v.knownKinds) })),
  "41ae52ed7e": plain("uniqueContextIds"),
  "40435553e7": vars("serializedSizeAtMost", ["COMPOSER_CONTEXT_MAX_SERIALIZED_CHARS"], (v) => ({
    max: v.COMPOSER_CONTEXT_MAX_SERIALIZED_CHARS,
  })),
  // !known.has(value) || `A known ${tag} must decode in full.`
  "0edc06bfa6": vars("unknownTag", ["known", "tag"], (v) => ({ known: sorted(v.known), tag: v.tag })),
  b601793ca3: async (fn) => {
    const { knownDomainEventTypes, isUnknownTurnItem } = await captures(fn, [
      "knownDomainEventTypes",
      "isUnknownTurnItem",
    ]);
    const { known, tag } = await captures(isUnknownTurnItem, ["known", "tag"]);
    return {
      f: "knownEventDecodesInFull",
      events: sorted(knownDomainEventTypes),
      items: sorted(known),
      tag,
    };
  },
  // Object.keys(colors).length <= 48
  "9bd2c88da5": async () => ({ f: "keyCountAtMost", max: 48 }),
  // /^https:\/\/[^\s/]+/i.test(value.trim())
  f27888d6a8: plain("httpsHost"),
  "54c97ea8f6": plain("turnCountRange"),
  bf7f00cbe5: plain("singleLineTag"),
  d9781031a5: plain("recoveryUpdate"),
  "474332973c": plain("pairedSurrogates"),
  // isIsoWithOffset(value)
  a6c660b4d7: plain("isoWithOffset"),
  "89f088ce74": plain("webhookDedupeTemplate"),
  "24044144b7": plain("always"),
  "7a0293c95d": plain("secretRequestPageUrl"),
  "055895a5cf": plain("uniqueFieldNames"),
  "0d40900932": plain("nonEmptyLength"),
  d9d06b9f67: plain("previewClickTarget"),
  ecdb51087d: plain("previewNavigateTarget"),
  "0952437e8e": plain("previewOpenTab"),
  "743046c30a": vars("previewResize", ["PREVIEW_VIEWPORT_MAX_AREA"], (v) => ({ max: v.PREVIEW_VIEWPORT_MAX_AREA })),
  d4f0ab6e22: plain("previewScroll"),
  "767d36aa8b": plain("exactlyOneSelectorOrLocator"),
  e6d9135af8: plain("atMostOneSelectorOrLocator"),
  d13aa37882: plain("previewWaitFor"),
  "92004a6ae7": async (fn, ctx) => {
    const { getProviderAttachmentLimitError: limit } = await captures(fn, ["getProviderAttachmentLimitError"]);
    const found = await captures(limit, [
      "PROVIDER_SEND_TURN_MAX_ATTACHMENTS",
      "PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES",
      "isProviderSendTurnSupportedImageMimeType",
    ]);
    const { PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPE_SET: types } = await captures(
      found.isProviderSendTurnSupportedImageMimeType,
      ["PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPE_SET"],
    );
    ctx.pin("getProviderAttachmentLimitError", limit);
    return {
      f: "attachmentLimit",
      count: found.PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
      imageBytes: found.PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES,
      imageTypes: sorted(types),
    };
  },
  aa81dbf55e: plain("relayDevicePlatform"),
  "9bd20c0c74": plain("plainWriteAbort"),
  "1d57c69f21": plain("renameNeedsTitle"),
  // MCP: arguments the advertised schema does not list
  "705fff88b2": async (fn, ctx) => {
    const found = await captures(fn, [
      "accepted",
      "acceptedText",
      "MAX_NAMED_ARGUMENTS",
      "MAX_ARGUMENT_NAME_CHARS",
      "cutText",
    ]);
    ctx.pin("cutText", found.cutText);
    return {
      f: "unknownArguments",
      accepted: [...found.accepted],
      text: found.acceptedText,
      named: found.MAX_NAMED_ARGUMENTS,
      chars: found.MAX_ARGUMENT_NAME_CHARS,
    };
  },
};

// ---------------------------------------------------------------------------
// Transformations
// ---------------------------------------------------------------------------

/** For `decodeValue` of the `ForwardCompatible*` helpers: the schema it decodes with. */
const forwardCompatible = (name) => async (fn, ctx) => {
  const { decodeValue } = await captures(fn, ["decodeValue"]);
  const schema = decodeValue.__taliaSchema;
  if (schema === undefined) throw new Error("schema-ast: the baseSchemas.ts load hook did not apply");
  return { f: name, s: ctx.visit(schema.ast) };
};

/** The compact shell codec takes a function naming the rows of a value; tabulate it. */
const byKind = (fn, spec) => {
  const table = { d: spec(fn({})), by: {} };
  for (const kind of ["snapshot", "thread.updated", "project.updated", "synchronized", "event"]) {
    const value = spec(fn({ kind }));
    if (JSON.stringify(value) !== JSON.stringify(table.d)) table.by[kind] = value;
  }
  return table;
};

const recordIdTable = (name) => async (fn, ctx) => {
  const { container } = await captures(fn, ["container"]);
  return { f: name, at: byKind(container, (key) => (key === undefined ? { none: true } : { key })) };
};

const compactShell = (name) => async (fn, ctx) => {
  const { target } = await captures(fn, ["target"]);
  const { THREAD_SHELL_WIRE_POLICY, PROJECT_SHELL_WIRE_POLICY } = ctx.up.contracts;
  return {
    f: name,
    at: byKind(target, (spec) => spec ?? null),
    thread: THREAD_SHELL_WIRE_POLICY,
    project: PROJECT_SHELL_WIRE_POLICY,
  };
};

/** Functions curried by Effect's `dual`, by their body and their argument. */
const curried = {
  // Option.getOrElse(() => null) and (() => undefined)
  "(self, onNone) => isNone(self) ? onNone() : self.value with () => value": (fn, ctx) => ({
    f: "optionOrElse",
    v: ctx.literal(fn(ctx.up.Option.none())),
  }),
  // Option.filter(Predicate.isNotUndefined)
  "(self, predicate) => isNone(self) ? none() : predicate(self.value) ? some(self.value) : none() with function isNotUndefined(input) { return input !== undefined; }":
    () => ({ f: "dropUndefined" }),
};

export const getters = {
  // trim(value)
  "86b8501a00": plain("trim"),
  "576f15fe1c": plain("trim"),
  c1fefd2bd2: plain("trimAscii"),
  "7c36cbc9dd": plain("trimCliArgs"),
  // makeClassTrusted
  "966e0958ca": async () => null,
  // identity
  "54a638190a": async () => null,
  "8cee417176": async () => null,
  "67358dca37": async () => null,
  aae78f996b: async () => null,
  c2693814cc: async () => null,
  "8fd8196f55": async () => null,
  aab071b261: async () => null,
  fc91fbc901: plain("decodeDefect"),
  "4446875caa": async (fn) => {
    const { options } = await captures(fn, ["options"]);
    if (options?.includeStack || options?.excludeCause) throw new Error("schema-ast: Defect options are not covered");
    return { f: "encodeDefect" };
  },
  "02a1ebdba2": async (fn, ctx) => ({ f: "constant", v: ctx.literal(undefined) }),
  "7c26f12a8d": async () => ({ f: "constant", v: null }),
  "61fae95d43": vars("constant", ["literal"], (v, ctx) => ({ v: ctx.literal(v.literal) })),
  f413485021: vars("constant", ["to"], (v, ctx) => ({ v: ctx.literal(v.to) })),
  "93d30d91e1": async () => ({ f: "constant", v: { kind: "background_task" } }),
  // SchemaGetter.withDefault
  "379f9a2c69": async (fn, ctx) => {
    const { defaultValue } = await captures(fn, ["defaultValue"]);
    const run = () => ctx.up.Effect.runSync(defaultValue);
    const value = ctx.literal(run());
    if (JSON.stringify(value) !== JSON.stringify(ctx.literal(run()))) {
      throw new Error("schema-ast: a decoding default is not constant");
    }
    return { f: "default", v: value };
  },
  // SchemaGetter.succeed(t)
  b0006d7d71: async (fn, ctx) => ({ f: "succeed", v: ctx.literal((await captures(fn, ["t"])).t) }),
  // SchemaGetter.omit()
  "6190762614": plain("omit"),
  // SchemaGetter.forbidden(message)
  "8795af9a2f": async (fn, ctx) => {
    const { f: issue } = await captures(fn, ["f"]);
    const { message } = await captures(issue, ["message"]);
    const { Option } = ctx.up;
    const text = message(Option.none());
    for (const input of ["x", {}]) {
      if (text !== message(Option.some(input))) {
        throw new Error(`schema-ast: a forbidden message depends on its input: ${message}`);
      }
    }
    return { f: "forbidden", message: text };
  },
  "90c1c4a81f": plain("toNumber"),
  "4542d0b0b8": plain("numberToJson"),
  a4e3a5c952: plain("decodeModelSelection"),
  c92d43553d: plain("encodeModelSelection"),
  d368ea8685: plain("optionsFromLegacyObject"),
  "5d359d4176": plain("optionsToLegacyObject"),
  "92964d0b70": plain("fromLegacyMonogram"),
  "4770888bd0": plain("receivedProjectIcon"),
  a46f5d6af9: plain("dropUndefinedItems"),
  d7c860ad97: plain("dateTimeFromString"),
  "3555665175": plain("dateTimeToString"),
  "568c8396b4": plain("redact"),
  "706762f9cd": plain("unredact"),
  ebeee08ef4: plain("durationFromMillis"),
  "7e746dd284": plain("durationToMillis"),
  "07fbc77d3f": plain("optionFromTagged"),
  "03156b37ad": plain("optionToTagged"),
  eb9bd8fc8a: plain("optionFromNull"),
  // A function curried by Effect's `dual`. Its source says nothing, so look at
  // what it was curried from.
  da53026705: async (fn, ctx) => {
    const { body, a } = await captures(fn, ["body", "a"]);
    const made = `${body}`.replace(/\s+/g, " ") + " with " + `${a}`.replace(/\s+/g, " ");
    const name = curried[made];
    if (name === undefined) throw new Error(`schema-ast: a new curried transformation; port it and name it: ${made}`);
    return name(fn, ctx);
  },
  "6aaf3e2718": plain("decodeFileSize"),
  f772fb456b: vars("encodeFileSize", ["PROVIDER_SEND_TURN_MAX_FILE_BYTES"], (v) => ({
    max: v.PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  })),
  "4d5ed1117f": forwardCompatible("dropUnreadable"),
  "88c89a6cef": plain("dropUndefined"),
  "1e741fbc2f": forwardCompatible("nullUnreadable"),
  "539bc1a156": forwardCompatible("nullAbsentOrUnreadable"),
  b024429304: plain("omitNull"),
  // value || fallback
  "442a2614d0": vars("orElse", ["fallback"], (v, ctx) => ({ v: ctx.literal(v.fallback) })),
  e459f3d48a: plain("decodeSecretVariable"),
  "6d1f9e5cc5": plain("encodeSecretVariable"),
  a071df5978: plain("confirmQuitToMode"),
  a9ace0381e: plain("modeToConfirmQuit"),
  "98a0f3c316": plain("legacyReadAloud"),
  f576a77036: plain("decodeCustomInstructions"),
  "02c688fd79": plain("encodeCustomInstructions"),
  fd45acdacc: plain("keepStrings"),
  "538420d473": plain("decodeBase64"),
  "0cec92f088": plain("encodeBase64"),
  "7ccb94ad2d": plain("mergeDeviceHosts"),
  b7c21167ce: plain("splitDeviceHosts"),
  f40e611192: plain("decodeSpeechSeconds"),
  bf16b86d17: plain("encodeSpeechSeconds"),
  "58df175dc0": plain("speechBenchmarkTier"),
  "63762cfe50": recordIdTable("expandRecordIds"),
  "3d85e96093": recordIdTable("internRecordIds"),
  "3523883027": compactShell("expandShell"),
  f3b596b543: compactShell("compactShell"),
  "6306cb67ea": plain("guestTask"),
  dcbedbe508: plain("guestSubagent"),
  "395323d4aa": plain("guestSubagentTask"),
  f6b4d177f3: plain("unknownEvent"),
  "131a52cf68": plain("dropUnknownMembers"),
  ff2e1a837d: plain("dropUnknownRows"),
  "394b6cce38": vars("unknownMember", ["tag"]),
  "8cf10365d0": plain("recordToSelections"),
  "0f8d46e6d3": plain("selectionsToRecord"),
  "3ebc3aa39c": async (fn) => {
    const { options } = await captures(fn, ["options"]);
    if (options?.reviver !== undefined) throw new Error("schema-ast: a JSON reviver is not covered");
    return { f: "parseJson" };
  },
  "7679650f6c": async (fn) => {
    const { options } = await captures(fn, ["options"]);
    if (options?.replacer !== undefined || options?.space !== undefined) {
      throw new Error("schema-ast: JSON.stringify options are not covered");
    }
    return { f: "stringifyJson" };
  },
  c10c648f43: vars("atMost", ["maximum"], (v) => ({ max: v.maximum })),
  "9114090360": async (fn, ctx) => {
    const { hydrateSparseEncodedServerSettings: hydrate } = await captures(fn, ["hydrateSparseEncodedServerSettings"]);
    const found = await captures(hydrate, [
      "DEFAULT_SERVER_SETTINGS",
      "LEGACY_PROJECT_OVERRIDE_KEYS",
      "deriveLegacyProjectOverridesEncoded",
    ]);
    ctx.pin("hydrateSparseEncodedServerSettings", hydrate);
    ctx.pin("deriveLegacyProjectOverridesEncoded", found.deriveLegacyProjectOverridesEncoded);
    return {
      f: "hydrateSettings",
      promptSuggestionsEnabled: found.DEFAULT_SERVER_SETTINGS.promptSuggestionsEnabled,
      legacy: [...found.LEGACY_PROJECT_OVERRIDE_KEYS],
    };
  },
  e40a180063: async (fn, ctx) => {
    const { stripDefaultEncodedServerSettings: strip } = await captures(fn, ["stripDefaultEncodedServerSettings"]);
    const found = await captures(strip, [
      "ENCODED_DEFAULT_SERVER_SETTINGS",
      "SPARSE_NESTED_SETTINGS_KEYS",
      "sameJsonValue",
    ]);
    ctx.pin("stripDefaultEncodedServerSettings", strip);
    ctx.pin("sameJsonValue", found.sameJsonValue);
    return {
      f: "stripSettings",
      defaults: found.ENCODED_DEFAULT_SERVER_SETTINGS,
      nested: sorted(found.SPARSE_NESTED_SETTINGS_KEYS),
    };
  },
};

/**
 * Helpers ported to Rust that no function hash above covers. The export fails
 * when one of them changes.
 */
export const pinned = {
  getProviderAttachmentLimitError: "3cd38a93fd",
  cutText: "fd65742125",
  hydrateSparseEncodedServerSettings: "3c6cb2cf85",
  deriveLegacyProjectOverridesEncoded: "98fec464ef",
  stripDefaultEncodedServerSettings: "b990a2e733",
  sameJsonValue: "5ade2190ca",
};

/** Whole source files ported to Rust, by their path in the checkout. */
export const pinnedFiles = {
  "packages/contracts/src/orchestrationV2IdTable.ts": "272186077e",
  "packages/contracts/src/orchestrationV2ShellWire.ts": "6976032cbf",
};
