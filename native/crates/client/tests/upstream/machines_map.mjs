// Writes expected/machines_map.json, and expected/machines_map_names.json with the order of names: what the map of machines of the settings page "Environments"
// draws and where, from the `refurnish` fork's own code (`environmentsMap.logic.ts`). talia has no
// machines of a T3 Connect account that are not added, so no case has them.
// Needs what refurnish.mjs needs; then `node machines_map.mjs`.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { read, withPackages } from "./refurnish.mjs";

const NOW = Date.parse("2026-11-19T12:00:00.000Z");
const DAY = 86_400_000;
const ACCESS = ["read-only", "approval-required", "auto-accept-edits", "auto", "full-access"];

// The same numbers every time (mulberry32).
let seed = 47;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (n) => Math.floor(random() * n);
const pick = (from) => from[below(from.length)];

const link = (to, more = {}) => ({
  environmentId: to,
  label: to,
  urls: [`https://${to}.example.ts.net`],
  access: "approval-required",
  expiresAt: new Date(NOW + 60 * DAY).toISOString(),
  lastError: null,
  status: "reachable",
  ...more,
});
const machine = (name, links = [], more = {}) => ({
  id: name,
  label: name,
  phase: "connected",
  routes: ["tailnet"],
  active: "tailnet",
  outgoing: typeof links === "string" ? { state: links } : { state: "loaded", links },
  ...more,
});
const many = (count, prefix, more) =>
  Array.from({ length: count }, (_, index) => link(`${prefix}-${index + 1}`, more));

const large = () => [
  machine(
    "nucbox",
    [...many(40, "fs", { access: "full-access" }), link("ci"), link("cups", { access: "auto" })],
    { routes: ["tailnet", "lan", "ssh"] },
  ),
  machine("cups", [link("nucbox"), link("staging", { access: "read-only" }), link("ci")]),
  machine("mbp", "unknown", { phase: "offline" }),
  machine("win", "unknown", { phase: "reconnecting" }),
  machine("vps", [
    link("db-1"),
    link("db-2"),
    link("db-3"),
    link("ci", { access: "read-only" }),
    link("staging", { access: "auto" }),
    link("cups", { access: "full-access" }),
  ]),
  machine("old", "unknown", { phase: "connecting" }),
];
const made = () => {
  const names = Array.from({ length: 1 + below(9) }, (_, at) =>
    random() < 0.25 ? `A machine with a long name ${at}` : `Host ${at}`,
  );
  const far = Array.from({ length: below(9) }, (_, at) => pick(["vm-", "VM-", "é", "Z "]) + at);
  return names.map((name) => {
    const phase = pick(["connected", "connected", "connected", "connecting", "reconnecting", "offline"]);
    if (phase !== "connected") return machine(name, "unknown", { phase, active: null });
    if (random() < 0.2) return machine(name, pick(["off", "loading", "error"]));
    const known = [...names, ...far].filter(() => random() < 0.35);
    const to = known.map((one) =>
      link(one, {
        access: pick(ACCESS),
        ...pick([
          {},
          {},
          { status: "unreachable" },
          { status: "expired" },
          { lastError: "It failed." },
          { expiresAt: new Date(NOW + 2.5 * DAY).toISOString() },
          { expiresAt: new Date(NOW - 1).toISOString() },
        ]),
      }),
    );
    const routes = ["tailnet", "lan", "ssh", "public"].slice(0, 1 + (random() < 0.3 ? below(4) : 0));
    return machine(name, to, { routes, active: pick(routes) });
  });
};
const shared = { access: "full-access" };
const cases = [
  ["nothing", []],
  ["one", [machine("cups")]],
  ["one with links", [machine("cups", [link("ci"), link("db", { access: "read-only" })])]],
  ["both ways", [machine("a", [link("b")]), machine("b", [link("a")]), machine("c", [link("a")])]],
  ["both ways, not alike", [machine("a", [link("b")]), machine("b", [link("a", shared)])]],
  ["large", large()],
  ["four are no stack", [machine("a", many(4, "vm"))]],
  ["five are one", [machine("a", many(5, "vm"))]],
  [
    "some of a stack do not answer",
    [machine("a", [...many(9, "vm"), link("vm-10", { status: "unreachable" })])],
  ],
  [
    "a stack of two hosts",
    [machine("a", [...many(30, "vm"), link("x")]), machine("b", [...many(30, "vm"), link("y")])],
  ],
  [
    "folded away",
    [
      machine("a", [link("off-1"), link("vm")]),
      ...Array.from({ length: 13 }, (_, at) =>
        machine(`off-${at + 1}`, "unknown", { phase: "offline", active: null }),
      ),
    ],
  ],
  ["many hosts of the same", Array.from({ length: 9 }, (_, at) =>
    machine(`h${at}`, [link("x"), link("y"), link(`h${(at + 4) % 9}`), link(`own-${at}`)]))],
  ...Array.from({ length: 40 }, (_, at) => [`made ${at}`, made()]),
  [
    "switched off",
    [
      machine("a", [link("rest"), link("vm")]),
      machine("rest", "unknown", { phase: "offline", active: null, enabled: false, routes: ["lan", "ssh"] }),
      machine("gone", "unknown", { phase: "offline", active: null }),
    ],
  ],
  [
    "folded away, some switched off",
    [
      machine("a", [link("rest-1")]),
      ...Array.from({ length: 5 }, (_, at) =>
        machine(`rest-${at + 1}`, "unknown", { phase: "offline", active: null, enabled: false }),
      ),
      ...Array.from({ length: 6 }, (_, at) =>
        machine(`gone-${at + 1}`, "unknown", { phase: "offline", active: null }),
      ),
      machine("tried", "unknown", { phase: "connecting", active: null }),
    ],
  ],
];

// The collator of the same file, which it does not export: `labelOrder`.
const NAMES = [
  "vm-10", "VM-9", "vm-1", "Ärger", "azur", "vm-010b", "10", "9", "vm_2", "vm 2", "vm.2", "vm2", "vm-2",
  "a(1)", "a[1]", "a/1", "a@1", "a:1", "a+1", "~a", "$a", "#a", "0x", "00y", "B", "ab", "a", "é", "e-1", "Ez",
];

// Addresses of every kind, for the name of the way to a machine.
const ORIGINS = [
  "http://localhost:3773", "http://127.0.0.1:3773", "http://127.8.0.1", "http://[::1]:3773", "http://a.localhost",
  "https://box.example.ts.net:8443", "https://BOX.example.TS.NET.", "http://[fd7a:115c:a1e0::1]:3773",
  "http://100.64.0.1", "http://100.127.255.1", "http://100.128.0.1", "http://100.63.0.1",
  "http://192.168.1.20:4773", "http://10.0.0.1", "http://172.16.0.1", "http://172.32.0.1", "http://169.254.1.1",
  "http://0.0.0.0", "http://198.18.0.1", "http://198.20.0.1", "http://box:3773", "http://box.local",
  "http://box.home.arpa", "http://home.arpa", "http://[fd00::1]", "http://[fe80::1]", "http://[2001:db8::1]", "http://[::]",
  "http://[::ffff:192.168.0.1]", "http://[::ffff:192.0.2.1]", "https://box.example.com", "https://192.0.2.7", "https://203.0.113.9", "not an address",
];

const entries = (map) => Object.fromEntries([...map].sort(([a], [b]) => (a < b ? -1 : 1)));

await withPackages(async (dir) => {
  const source = read("apps/web/src/components/settings/environmentsMap.logic.ts").replace(
    'import { normalizeSearchText } from "~/lib/utils";',
    () => /export (function normalizeSearchText[\s\S]*?\n})/.exec(read("apps/web/src/lib/utils.ts"))[1],
  );
  if (source.includes("~/")) throw new Error("an import that is not known");
  writeFileSync(join(dir, "logic.ts"), source);
  if (!source.includes('new Intl.Collator("en", { numeric: true, sensitivity: "base" })')) {
    throw new Error("another order of names");
  }
  const order = new Intl.Collator("en", { numeric: true, sensitivity: "base" });
  const names = NAMES.toSorted(order.compare);
  writeFileSync(
    new URL("expected/machines_map_names.json", import.meta.url),
    `${JSON.stringify({ given: NAMES, sorted: names }, null, 1)}\n`,
  );
  const { connectionRouteKind } = await import(
    pathToFileURL(join(dir, "packages/client-runtime/src/connection/routes.ts")).href
  );
  const Option = await import(
    pathToFileURL(
      createRequire(join(dir, "packages/contracts/package.json")).resolve("effect/Option"),
    ).href
  );
  const ways = ORIGINS.map((httpBaseUrl) => [
    httpBaseUrl,
    connectionRouteKind({
      target: { _tag: "BearerConnectionTarget" },
      profile: Option.some({ _tag: "BearerConnectionProfile", httpBaseUrl }),
    }),
  ]);
  writeFileSync(
    new URL("expected/machines_map_ways.json", import.meta.url),
    `${JSON.stringify(ways, null, 1)}\n`,
  );
  const map = await import(pathToFileURL(join(dir, "logic.ts")).href);
  const require = createRequire(join(dir, "packages/contracts/package.json"));
  const DateTime = await import(pathToFileURL(require.resolve("effect/DateTime")).href);

  const graphOf = (machines) =>
    map.buildFleetGraph({
      clientLabel: "This device",
      now: DateTime.makeUnsafe(NOW),
      environments: machines.map((one) => ({
        environmentId: one.id,
        label: one.label,
        machine: null,
        phase: one.phase,
        enabled: one.enabled ?? true,
        routes: one.routes.map((kind) => ({ id: kind, kind })),
        activeRouteId: one.active,
        refusedRouteIds: [],
        offersLinks: true,
        canWriteAccess: true,
        hasLinkAddress: true,
        outgoing:
          one.outgoing.state === "error"
            ? { state: "error", message: "No." }
            : one.outgoing.state !== "loaded"
              ? one.outgoing
              : {
                  state: "loaded",
                  links: one.outgoing.links.map((link) => ({
                    ...link,
                    expiresAt: DateTime.makeUnsafe(link.expiresAt),
                  })),
                },
      })),
    });
  const told = cases.map(([name, machines]) => {
    const graph = graphOf(machines);
    const closed = map.fleetStacks(graph, new Set());
    const open = map.fleetStacks(graph, new Set(closed.map((stack) => stack.id)));
    const small = name.startsWith("made");
    const layouts = [
      [closed, undefined],
      [closed, 464],
      [closed, small ? 720 : 640],
      ...(small ? [] : [[closed, 1200]]),
      ...(closed.length === 0 ? [] : [[open, undefined], [open, 640], [open, 1000]]),
    ].map(([stacks, width]) => {
      const layout = map.layoutFleetGraph(graph, stacks, width);
      const canvas = width ?? 900;
      const height = map.fleetCanvasHeight(layout, canvas, { min: 180, max: 840 });
      return {
        open: stacks === open,
        canvas: width ?? null,
        height: { wanted: height, fit: map.fitFleetLayout(layout, { width: canvas, height }) },
        nodes: entries(layout.nodes),
        stacks: entries(layout.stacks),
        routes: entries(layout.routes),
        links: entries(layout.links),
        columns: layout.columns,
        size: [layout.width, layout.height],
      };
    });
    const focuses = [
      ...graph.nodes.slice(0, 3).map((node) => ({ kind: "node", id: node.id })),
      ...graph.edges.filter(map.isLinkEdge).slice(0, 3).map((edge) => ({ kind: "edge", id: edge.id })),
      ...closed.slice(0, 1).map((stack) => ({ kind: "stack", id: stack.id })),
    ];
    return {
      name,
      machines,
      nodes: graph.nodes.map((node) => [node.kind, node.id, node.label]),
      routes: graph.edges.filter(map.isRouteEdge).map((edge) => [edge.id, edge.state]),
      links: graph.edges.filter(map.isLinkEdge).map((edge) => [
        edge.id,
        edge.health.kind,
        map.fleetDrawnLinkId(map.fleetTwoWayLinks(graph), edge.id),
      ]),
      summary: map.fleetSummary(graph),
      stacks: closed.map(({ expanded, group, ...stack }) => stack),
      around: focuses.map((focus) => {
        const { nodes, edges } = map.fleetNeighborhood(graph, closed, focus);
        return { focus, nodes: [...nodes].sort(), edges: [...edges].sort() };
      }),
      layouts,
    };
  });
  // The map moved by hand: stacks opened and closed, with and without a view held before, and
  // what a search finds.
  const bounds = { min: 180, max: 840 };
  const moves = cases.map(([name, machines], at) => {
    const graph = graphOf(machines);
    const closed = map.fleetStacks(graph, new Set());
    const seen = [464, 990].flatMap((width) =>
      closed.map((stack) => {
        const open = map.fleetStacks(graph, new Set([stack.id]));
        const small = map.layoutFleetGraph(graph, closed, width);
        const large = map.layoutFleetGraph(graph, open, width);
        const height = map.fleetCanvasHeight(small, width, bounds);
        const fit = map.fitFleetLayout(small, { width, height });
        const zoomed = map.zoomFleetView(fit, [0.1, 0.8, 1.25, 9][at % 4], { x: 120, y: 60 }, fit.scale);
        const runs = [null, { key: "closed", view: zoomed, height, glide: false, undo: null }].map((held) => {
          const size = { width, height };
          const opened = map.anchorFleetView({
            key: "open",
            from: { key: "closed", held, view: held?.view ?? fit, size, face: small.stacks.get(stack.id).face },
            stack: large.stacks.get(stack.id),
            layout: large,
            bounds,
          });
          const back = (from) =>
            map.anchorFleetView({
              key: "closed",
              from: {
                key: "open",
                held: from,
                view: from.view,
                size: { width, height: from.height },
                face: large.stacks.get(stack.id).face,
              },
              stack: small.stacks.get(stack.id),
              layout: small,
              bounds,
            });
          const told = (one) => (one.key === "" ? null : { view: one.view, height: one.height });
          return {
            opened: told(opened),
            closed: told(back(opened)),
            moved: told(back({ ...opened, undo: null })),
          };
        });
        return { width, stack: stack.id, zoomed, runs };
      }),
    );
    const queries = [" ", "\u0301", graph.nodes[1]?.label.slice(0, 3).toUpperCase() ?? "x", "1", "é", "no such"];
    return { name, seen, found: queries.map((query) => [query, map.fleetSearch(graph, query)]) };
  });
  writeFileSync(
    new URL("expected/machines_map_moves.json", import.meta.url),
    `[\n${moves.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
  );
  // What letting go of a plus, or "Link", starts, with nothing picked and with some.
  const actionsOf = (graph, sources) => {
    const stacks = map.fleetStacks(graph, new Set());
    const machines = graph.nodes.slice(1).map((node) => node.id);
    const known = graph.nodes.filter((node) => node.kind === "target").map((node) => node.id);
    const picks = [[], machines.slice(0, 1), machines.slice(0, 3), known.slice(0, 2), known.slice(0, 1), ["env:gone"]];
    const targets = [null, "client", ...stacks.map((one) => one.id), ...machines.slice(0, 2), ...known.slice(0, 1)];
    return sources.flatMap((source) =>
      picks.flatMap((selected) =>
        targets.map((target) => {
          const action = map.fleetLinkAction(graph, stacks, new Set(selected), source.id, target);
          const told =
            action === null
              ? null
              : action.kind === "batch"
                ? ["several", [...action.environmentIds].map((id) => `env:${id}`).sort()]
                : action.kind === "code-only"
                  ? ["codes", [...action.machineIds].sort()]
                  : ["one", action.offer === null ? null : action.offer.renews];
          return [source.id, selected, target, told];
        }),
      ),
    );
  };
  // Which links the map offers to make. Every machine that is connected may link.
  const offers = [
    ...cases,
    [
      "own addresses first",
      [
        machine("a", [link("x", { urls: ["", "https://own.example.test"] }), link("none", { urls: [" "] })]),
        machine("b", [link("x"), link("none"), link("y", { urls: [] })]),
        machine("c", "loading"),
        machine("d", "off"),
      ],
    ],
    [
      "expired",
      [
        machine("a", [link("b", { status: "expired" }), link("x", { status: "expired" })]),
        machine("b", [link("a"), link("c")]),
        machine("c", [link("b", { expiresAt: new Date(NOW - 1).toISOString() })]),
      ],
    ],
  ].map(([name, machines]) => {
    const graph = graphOf(machines);
    const from = graph.nodes.filter((node) => node.kind === "environment" && node.linking === "ready");
    const to = [...graph.nodes.slice(0, 9), ...graph.nodes.slice(9).slice(-4)];
    return {
      name,
      machines,
      offers: from.slice(0, 4).flatMap((source) =>
        to.map((target) => {
          const offer = map.fleetLinkOffer(graph, source.id, target.id);
          return [
            source.id,
            target.id,
            offer.kind !== "link"
              ? null
              : {
                  renews: offer.renews,
                  ...(offer.target.kind === "machine"
                    ? { saved: true }
                    : { address: offer.target.addresses[0] ?? null, named: offer.target.expected !== undefined }),
                },
          ];
        }),
      ),
      actions: actionsOf(graph, from.slice(0, 2)),
      back: graph.edges.filter(map.isLinkEdge).filter((edge) => map.fleetLinkBackOffered(graph, edge)).map((edge) => edge.id),
    };
  });
  writeFileSync(
    new URL("expected/machines_map_offers.json", import.meta.url),
    `[\n${offers.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
  );
  const lines = told.map((one) => JSON.stringify(one)).join(",\n");
  writeFileSync(new URL("expected/machines_map.json", import.meta.url), `[\n${lines}\n]\n`);
  console.log(`${told.length} maps`);
});
