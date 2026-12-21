// talia: writes one JSON file per replay fixture run when TALIA_DUMP_DIR is set.
// Not upstream code. See talia/verifier/README.md.
import * as NodeCrypto from "node:crypto";
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";

import {
  OrchestrationV2Command,
  OrchestrationV2DomainEvent,
  OrchestrationV2StoredEvent,
  OrchestrationV2ThreadProjection,
  OrchestrationV2ThreadShellSnapshot,
  type ProviderReplayTranscript,
} from "@t3tools/contracts";
import * as Duration from "effect/Duration";
import * as Schema from "effect/Schema";
import { expect } from "@effect/vitest";

import type { OrchestratorFixtureInput, ProviderOrchestratorReplayVariant } from "./fixtures/shared.ts";
import type {
  OrchestratorV2ScenarioResult,
  OrchestratorV2ScenarioStep,
} from "./OrchestratorScenario.ts";

const DUMP_FORMAT = 1;

type Encoder = (value: unknown) => unknown;

/** Wire JSON form of a contract schema; records which encoder worked. */
function makeEncoder(name: string, schema: Schema.Top, modes: Map<string, string>): Encoder {
  let json: Encoder | undefined;
  try {
    json = Schema.encodeUnknownSync(Schema.toCodecJson(schema as never) as never) as Encoder;
  } catch {
    json = undefined;
  }
  const plain = Schema.encodeUnknownSync(schema as never) as Encoder;
  return (value) => {
    if (json !== undefined) {
      try {
        const encoded = json(value);
        modes.set(name, "codecJson");
        return encoded;
      } catch {
        // fall through
      }
    }
    try {
      const encoded = plain(value);
      modes.set(name, "encoded");
      return encoded;
    } catch (cause) {
      modes.set(name, `raw: ${String(cause).slice(0, 300)}`);
      return value;
    }
  };
}

function slug(text: string): string {
  return text
    .replace(/[^A-Za-z0-9._-]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 150);
}

function listWorkspaceFiles(root: string) {
  const files: Array<{ path: string; size: number; sha256: string }> = [];
  const walk = (dir: string) => {
    for (const entry of NodeFs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === ".git") continue;
      const absolute = NodePath.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(absolute);
      } else if (entry.isFile()) {
        const bytes = NodeFs.readFileSync(absolute);
        files.push({
          path: NodePath.relative(root, absolute),
          size: bytes.length,
          sha256: NodeCrypto.createHash("sha256").update(bytes).digest("hex"),
        });
      }
    }
  };
  walk(root);
  return files.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
}

function jsonReplacer(_key: string, value: unknown): unknown {
  if (typeof value === "bigint") return { $bigint: value.toString() };
  if (value instanceof Map) return { $map: [...value.entries()] };
  if (value instanceof Set) return { $set: [...value.values()] };
  if (value instanceof URL) return value.href;
  if (value instanceof Uint8Array) return { $bytes: Buffer.from(value).toString("base64") };
  return value;
}

export interface TaliaDumpInput {
  readonly fixtureName: string;
  readonly variant: ProviderOrchestratorReplayVariant;
  readonly fixtureInput: OrchestratorFixtureInput;
  readonly workspace: string;
  /** Transcript after label truncation, runtime-instruction rewrite and workspace rewrite. */
  readonly transcript: ProviderReplayTranscript;
  readonly commands: ReadonlyArray<unknown>;
  readonly steps: ReadonlyArray<OrchestratorV2ScenarioStep>;
  readonly projectionThreadIds: ReadonlyArray<string>;
  readonly result: OrchestratorV2ScenarioResult;
}

export function taliaDumpReplayFixture(input: TaliaDumpInput): void {
  const dumpDir = process.env.TALIA_DUMP_DIR;
  if (dumpDir === undefined || dumpDir === "") return;

  const modes = new Map<string, string>();
  const encodeCommand = makeEncoder("command", OrchestrationV2Command, modes);
  const encodeStored = makeEncoder("storedEvent", OrchestrationV2StoredEvent, modes);
  const encodeDomain = makeEncoder("domainEvent", OrchestrationV2DomainEvent, modes);
  const encodeProjection = makeEncoder("projection", OrchestrationV2ThreadProjection, modes);
  const encodeShell = makeEncoder("shellSnapshot", OrchestrationV2ThreadShellSnapshot, modes);

  const testName = expect.getState().currentTestName ?? "";
  const driver = input.variant.driver;
  // Registry runs come from itRunsReplayFixtures; anything else is a bespoke test that
  // reuses a fixture with a changed transcript, so it gets its own file.
  const registryRun = testName.includes(
    `runs ${input.fixtureName}/${driver} through OrchestratorV2 using deterministic replay`,
  );
  const file = registryRun
    ? NodePath.join(dumpDir, driver, `${slug(input.fixtureName)}.json`)
    : NodePath.join(dumpDir, driver, "extra", `${slug(testName)}.json`);

  const { transcriptFile, assertOutput: _assertOutput, ...variantData } = input.variant as
    ProviderOrchestratorReplayVariant & { readonly assertOutput?: unknown };

  const document = {
    format: DUMP_FORMAT,
    upstreamCommit: process.env.TALIA_UPSTREAM_COMMIT ?? null,
    testName,
    registryRun,
    fixture: input.fixtureName,
    driver,
    variant: {
      ...variantData,
      transcriptFile: NodePath.basename(NodePath.dirname(transcriptFile.pathname)) +
        "/" +
        NodePath.basename(transcriptFile.pathname),
    },
    fixtureInput: input.fixtureInput,
    workspace: input.workspace,
    projectionThreadIds: input.projectionThreadIds,
    transcript: input.transcript,
    commands: input.commands.map(encodeCommand),
    steps: input.steps.map((step) => {
      switch (step.type) {
        case "dispatch":
          return { ...step, command: encodeCommand(step.command) };
        case "advance_clock":
          return {
            ...step,
            duration: undefined,
            durationMillis: Duration.toMillis(Duration.fromInputUnsafe(step.duration)),
          };
        default:
          return step;
      }
    }),
    result: {
      storedEvents: input.result.storedEvents.map(encodeStored),
      // domainEvents is storedEvents[].event, so it is checked here and left out.
      domainEventsMatchStored:
        JSON.stringify(input.result.domainEvents.map(encodeDomain)) ===
        JSON.stringify(input.result.storedEvents.map((stored) => encodeDomain(stored.event))),
      projections: Object.fromEntries(
        [...input.result.projections.entries()].map(([threadId, projection]) => [
          threadId,
          encodeProjection(projection),
        ]),
      ),
      shellSnapshot: encodeShell(input.result.shellSnapshot),
      capturedShellSnapshots: Object.fromEntries(
        [...input.result.capturedShellSnapshots.entries()].map(([key, snapshot]) => [
          key,
          encodeShell(snapshot),
        ]),
      ),
      commandOutput:
        input.result.commandOutput === undefined
          ? null
          : Object.fromEntries(input.result.commandOutput.entries()),
    },
    workspaceFilesAfter: listWorkspaceFiles(input.workspace),
    encoding: Object.fromEntries(modes.entries()),
  };

  NodeFs.mkdirSync(NodePath.dirname(file), { recursive: true });
  NodeFs.writeFileSync(file, `${JSON.stringify(document, jsonReplacer, 1)}\n`);
}
