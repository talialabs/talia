// talia: records how upstream prepares and stores the pages of html_render, and what the two
// html tools answer on the wire. Not upstream code. See record.sh.
//
// The pages go through upstream's real HtmlRender service, with no headless browser to be had
// (`release: null`), as on a talia server.
//
// Writes, under TALIA_DUMP_DIR:
//   html_bootstrap.html  what upstream puts into every page after the two <meta> tags it may add
//   entities.json        the character references upstream's attribute decoder knows
//   LICENSE.upstream     the licence those two come under
//   html_pages.json      pages, and what `prepare` or `publish` makes of them
//   wire/html-tools.json tool calls and their results
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";
import { NodeHttpServer } from "@effect/platform-node";
import { it } from "@effect/vitest";
import { ProjectId, RunId, ThreadId } from "@t3tools/contracts";
import { injectHtmlRenderBootstrap } from "@t3tools/shared/htmlRender";
import { characterEntities } from "character-entities";
import { characterEntitiesLegacy } from "character-entities-legacy";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { ServerConfig } from "../config.ts";
import * as HtmlRender from "../htmlRender/HtmlRender.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import { ThreadManagementService } from "../orchestration-v2/ThreadManagementService.ts";
import * as PreviewBrowser from "../preview/PreviewBrowser.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import * as McpToolAccessTestkit from "./McpToolAccess.testkit.ts";
import { header, parseBody, writeJson, writeText } from "./TaliaMcpDump.ts";
import {
  claude,
  codex,
  forgeProject,
  layerOutsideClients,
  layerRegistry,
  tokenOf,
  toolHandlerServices,
  type CallerName,
} from "./TaliaMcpServices.ts";

// --- files the pages name ------------------------------------------------------------------

type FileSpec = {
  readonly name: string;
  /** Latin-1 text, one character a byte. */
  readonly head: string;
  /** Total size; zero bytes follow the head. */
  readonly size?: number;
  readonly link?: string;
  readonly hardLink?: string;
  readonly folder?: boolean;
};

const PNG = "\x89PNG\r\n\x1a\nimage";
const DOC = "<!doctype html><title>t</title><p>page</p>";
const MIB = 1024 * 1024;

const files: ReadonlyArray<FileSpec> = [
  { name: "dot.png", head: PNG },
  { name: "photo.JPG", head: "\xff\xd8\xff\xe0photo" },
  { name: "moving.gif", head: "GIF89a..." },
  { name: "icon.ico", head: "\0\0\x01\0icon" },
  { name: "old.bmp", head: "BM\x10\0\0\0\0\0\0\0rest" },
  { name: "new.webp", head: "RIFF\x04\0\0\0WEBPdata" },
  { name: "new.avif", head: "\0\0\0\x18ftypavif\0\0" },
  { name: "plain.svg", head: "<svg xmlns='http://www.w3.org/2000/svg'/>" },
  {
    name: "prolog.svg",
    head: '<?xml version="1.0"?>\n<!-- c --><!DOCTYPE svg [<!ENTITY a ">">]>\n <svg/>',
  },
  { name: "notsvg.svg", head: "<html><svg/></html>" },
  { name: "upper.svg", head: "<SVG/>" },
  { name: "secret.png", head: "SECRET=1\n" },
  { name: "a b.png", head: PNG },
  { name: "a&b.png", head: PNG },
  { name: "pct%20.png", head: PNG },
  { name: "caf\u00e9.png", head: PNG },
  { name: "folder.png", head: "", folder: true },
  { name: "linked.png", head: "", link: "dot.png" },
  { name: "big.png", head: PNG, size: 10 * MIB + 1 },
  { name: "seven-a.png", head: PNG, size: 7 * MIB },
  { name: "seven-b.png", head: PNG, size: 7 * MIB },
  { name: "seven-c.png", head: PNG, size: 7 * MIB },
  { name: "ok.html", head: DOC },
  { name: "UPPER.HTM", head: DOC },
  { name: "space.html", head: `\n\t ${DOC}` },
  { name: "bom.html", head: `\xef\xbb\xbf${DOC}` },
  { name: "html-tag.html", head: "<html lang=en><body>b</body></html>" },
  { name: "with image.html", head: '<!doctype html><img src="{dir}/dot.png">' },
  { name: "fragment.html", head: "<p>not a document</p>" },
  { name: "env.html", head: "SECRET=1\n" },
  { name: "noext.txt", head: DOC },
  { name: "disguised.html", head: "", link: "noext.txt" },
  { name: "shortcut.txt", head: "", link: "ok.html" },
  { name: "first.html", head: DOC },
  { name: "second.html", head: "", hardLink: "first.html" },
  { name: "folder.html", head: "", folder: true },
  { name: "huge.html", head: DOC, size: 25 * MIB + 1 },
];

const makeFiles = (dir: string) => {
  for (const file of files) {
    const path = NodePath.join(dir, file.name);
    if (file.folder) NodeFs.mkdirSync(path);
    else if (file.link !== undefined) NodeFs.symlinkSync(NodePath.join(dir, file.link), path);
    else if (file.hardLink !== undefined) NodeFs.linkSync(NodePath.join(dir, file.hardLink), path);
    else {
      NodeFs.writeFileSync(path, Buffer.from(file.head.replaceAll("{dir}", dir), "latin1"));
      if (file.size !== undefined) NodeFs.truncateSync(path, file.size);
    }
  }
};

// --- pages ---------------------------------------------------------------------------------

const style = (css: string) => `<style>${css}</style>`;

/** Pages `prepare` sees. `false` is a thread that may not have files read for it. */
const pages: ReadonlyArray<readonly [html: string, localImages?: boolean]> = [
  // Where the bootstrap goes.
  ["<p>hi</p>"],
  [""],
  ["<!doctype html><p>x</p>"],
  ["  <!DOCTYPE HTML PUBLIC>\n<p>x</p>"],
  ["<!doctype html><html><head><title>t</title></head><body></body></html>"],
  ['<html lang="en"><body>x</body></html>'],
  ["<HEAD data-x='a>b'><title>t</title></HEAD>"],
  ["<header>no head</header>"],
  ["<!-- <head> --><head></head>"],
  ["<script>const s = '<head>';</script><head></head>"],
  ["<template><head></head></template><html></html>"],
  ["<template><template></template><head></template><head></head>"],
  ["<textarea><head></textarea><plaintext><head></head>"],
  ["<template><head></head>"],
  ['<head><meta charset="UTF-8"><meta name=viewport content="x"></head>'],
  ["<head><meta content='w' NAME='Viewport'></head>"],
  ['<head><meta data-name="viewport" name="other" name="viewport"></head>'],
  ['<!-- <meta charset="x"> --><head></head>'],
  [`<head></head><p>${"é".repeat(5000)}</p>`],
  [`<p>${" ".repeat(4090)}<meta charset=x></p>`],
  [`<p>${"\u{1f600}".repeat(2040)}<meta charset=x></p>`],
  ["<head><head></head>"],
  // Viewport heights.
  [style("h{height:100vh}")],
  [style("h{height:50.5dvh}")],
  [style("h{min-height:1svh}")],
  [style("h{max-height:.5lvh}")],
  [style("h{height:2vb}")],
  [style("h{height:3VMAX}")],
  [style("h{height:-1e3vh}")],
  [style("h{height:calc(100% - 100vh)}")],
  [style("h{font:14px/3vh serif}")],
  [style("/* 100vh */ h{height:1vmin}")],
  [style("/*/*/100vh")],
  [style("h{content:'100vh'}")],
  [style('h{content:"\\"100vh"}')],
  [style("h{content:'x\n;height:100vh}")],
  [style("h{background:url(/100vh.png)}")],
  [style("h{background:url('a') ;height:1vh}")],
  [style("h{background:URL( 'a)' ) 1vh}")],
  [style(".h-100vmax{} .h\\+100vh{} .h\\/100vh{}")],
  [style("\\\"{height:100vh}")],
  [style("h{width:100vw;height:10vhx}")],
  ["<style media='(width > 400px)'>h{height:1vh}</style>"],
  ["<style>h{height:1vh}"],
  ['<div style="height:100vh">'],
  ["<div style=height:100vh>"],
  ["<div style='height:100&#118;h'>"],
  ["<div style='height:100&#x76;&#x68;'>"],
  ["<div style='content:&quot;100vh&quot;'>"],
  ["<div style='height:100&period;5vh;x:&amp;'>"],
  ['<div title="style=100vh" data-x=\'a style="height:1vh"\'>'],
  ["<div title=it's style=height:1vh>"],
  ["<!-- <div style=height:1vh> --><p>100vh in text</p>"],
  ["<!--> <div style=height:1vh>"],
  ["<!-- unclosed <div style=height:1vh>"],
  ["<script>el.style.height = '100vh';</script>"],
  ["<script>document.write('<style>a{height:1vh}</style>')</script>"],
  ["<script>s = '<div style=\"height:2vh\">'</script>"],
  ["<script><!-- style=height:1vh --></script>"],
  ["<script style='height:4vh'></script>"],
  ["<img src='data:image/png;base64,iVBORw1vh0'>"],
  [style("@media (min-height:50vh){}")],
  // Local images.
  ['<img src="{dir}/dot.png">'],
  ["<img src='{dir}/photo.JPG'><img src=`{dir}/moving.gif`>"],
  ['<img src="{dir}/icon.ico"><img src="{dir}/old.bmp"><img src="{dir}/new.webp">'],
  ['<img src="{dir}/new.avif"><img src="{dir}/plain.svg#icon"><img src="{dir}/prolog.svg">'],
  ['<img src="{dir}/notsvg.svg">'],
  ['<img src="{dir}/upper.svg">'],
  ['<img src="{dir}/secret.png">'],
  ['<img src="{dir}/missing.png">'],
  ['<img src="{dir}/missing.png"><img src="{dir}/gone.gif"><img src="{dir}/missing.png">'],
  ['<img src="{dir}/folder.png">'],
  ['<img src="{dir}/linked.png">'],
  ['<img src="{dir}/dot.png"><img src="{dir}/dot.png">'],
  ["<div style=\"background:url({dir}/dot.png)\">"],
  [style("a{background:url( {dir}/dot.png )} b{b:url('{dir}/dot.png')}")],
  [style('a{background:url("{dir}/a b.png")}')],
  ['<img src="{dir}/a b.png"><img src="{dir}/a%20b.png">'],
  ['<img src="{dir}/a&amp;b.png">'],
  ["<script>img.src = '{dir}/a&amp;b.png'</script>"],
  ['<img src="{dir}/pct%20.png">'],
  ['<img src="{dir}/caf%C3%A9.png">'],
  ['<img src="{dir}/bad%zz.png">'],
  ['<img src="file://{dir}/dot.png">'],
  ['<img src="file://{dir}/a%20b.png">'],
  ['<img src="//host/share.png"><img src="\\\\host\\share.png">'],
  ['<img src="&#47;&#47;host/share.png">'],
  ['<img src="relative.png"><img src="https://example.com/a.png">'],
  ['<img alt="{dir}/dot.png" title="{dir}/dot.png">'],
  ['<img aria-label="\'{dir}/dot.png\'" data-src="\'{dir}/dot.png\'">'],
  ['<p>"{dir}/dot.png"</p>'],
  ['<!-- <img src="{dir}/dot.png"> -->'],
  ['<textarea>"{dir}/dot.png"</textarea><noscript><img src="{dir}/dot.png"></noscript>'],
  ["<script>load(\"{dir}/dot.png\")</script>"],
  ['<svg><title/><image href="{dir}/dot.png"/></svg>'],
  ['<svg><title></svg><img src="{dir}/dot.png">'],
  ['<svg><script/><text>"{dir}/dot.png"</text></svg>'],
  ['<math><style>a{b:url({dir}/dot.png)}</style></math>'],
  ['<plaintext><img src="{dir}/dot.png">'],
  ['<a data-base={dir}/><img src="{dir}/dot.png">'],
  ['<img src="{dir}/dot.png" alt="unclosed'],
  ['<img src="{dir}/dot.png">', false],
  ['<img src="{dir}/dot.png"><img src="{dir}/nothing.png">', false],
  ['<p>"{dir}/dot.png"</p>', false],
  ['<img src="{dir}/big.png">'],
  ['<img src="{dir}/seven-a.png"><img src="{dir}/seven-b.png"><img src="{dir}/seven-c.png">'],
  // The order of the checks.
  [style("h{height:1vh}") + '<img src="{dir}/dot.png">', false],
];

/** Paths `publish` reads. */
const paths: ReadonlyArray<string> = [
  "{dir}/ok.html",
  "{dir}/UPPER.HTM",
  "{dir}/space.html",
  "{dir}/bom.html",
  "{dir}/html-tag.html",
  "{dir}/with image.html",
  "{dir}/with%20image.html",
  "file://{dir}/with%20image.html",
  "{dir}/shortcut.txt",
  "{dir}/nothing.html",
  "{dir}/nothing%20here.html",
  "{dir}/fragment.html",
  "{dir}/env.html",
  "{dir}/noext.txt",
  "{dir}/disguised.html",
  "{dir}/first.html",
  "{dir}/second.html",
  "{dir}/folder.html",
  "{dir}/huge.html",
  "{dir}/ok.html/inside.html",
  "relative.html",
  "//host/share.html",
  "{dir}/nul\0.html",
  "{state}/secrets/page.html",
];

// --- the recording -------------------------------------------------------------------------

const BOOTSTRAP_AFTER = 'content="width=device-width, initial-scale=1">';
const injected = injectHtmlRenderBootstrap("<head></head>");
const bootstrap = injected.slice(
  injected.indexOf(BOOTSTRAP_AFTER) + BOOTSTRAP_AFTER.length,
  injected.lastIndexOf("</head>"),
);

type Outcome =
  | { readonly ok: string }
  | { readonly error: { readonly tag: string; readonly message: string } };

const failureOf = (error: { readonly _tag: string; readonly message: string }) => ({
  error: { tag: error._tag, message: error.message },
});

const configLayer = ServerConfig.layerTest(process.cwd(), { prefix: "t3-talia-mcp-html-" });
const browserLayer = Layer.effect(
  PreviewBrowser.PreviewBrowser,
  PreviewBrowser.makePreviewBrowser({ baseDir: "/nonexistent", release: null }),
);

const runtimeModes: Record<string, "full-access" | "approval-required"> = {
  "thread-codex": "approval-required",
};
/** A thread whose run is over. */
const idle = "thread-claude-no-forge";

const shell = (threadId: ThreadId) => {
  const instance = threadId === "thread-codex" ? codex : claude;
  return {
    ...McpToolAccessTestkit.liveThreadShell(threadId, {
      activeRunId: threadId === idle ? null : RunId.make("run:talia-mcp"),
      runtimeMode: runtimeModes[threadId] ?? "full-access",
    }),
    projectId: forgeProject as ProjectId,
    providerInstanceId: instance,
    modelSelection: { instanceId: instance, model: "model-talia" },
  };
};

const overrides = Layer.mergeAll(
  Layer.mock(ThreadManagementService)({
    getThreadShell: (threadId) => Effect.succeed(shell(threadId)),
  }),
  Layer.mock(ProjectionStore.ProjectionStoreV2)({
    getThreadShell: (threadId) => Effect.succeed(shell(threadId)),
  }),
);

/** Tool calls: who asks, which tool, with what. */
const calls: ReadonlyArray<
  readonly [label: string, caller: CallerName, tool: string, arguments: Record<string, unknown>]
> = [
  ["render", "thread-claude", "html_render", { html: "<p>x</p>", title: "  A page ", height: 300 }],
  ["render: low", "thread-claude", "html_render", { html: "<p>x</p>", title: " ", height: 1 }],
  [
    "render: high",
    "thread-claude",
    "html_render",
    { html: "<p>x</p>", title: "t".repeat(200), height: 9000 },
  ],
  [
    "render: a path",
    "thread-claude",
    "html_render",
    { path: "{dir}/ok.html", title: "p", height: 100 },
  ],
  ["render: neither", "thread-claude", "html_render", { title: "p", height: 100 }],
  [
    "render: both",
    "thread-claude",
    "html_render",
    { path: "{dir}/ok.html", html: "<p>", title: "p", height: 100 },
  ],
  [
    "render: supervised html",
    "thread-codex",
    "html_render",
    { html: "<p>x</p>", title: "p", height: 100 },
  ],
  [
    "render: supervised path",
    "thread-codex",
    "html_render",
    { path: "{dir}/ok.html", title: "p", height: 100 },
  ],
  [
    "render: supervised image",
    "thread-codex",
    "html_render",
    { html: '<img src="{dir}/dot.png">', title: "p", height: 100 },
  ],
  [
    "render: missing image",
    "thread-claude",
    "html_render",
    { html: '<img src="{dir}/gone.png">', title: "p", height: 100 },
  ],
  [
    "render: viewport",
    "thread-claude",
    "html_render",
    { html: style("a{height:1vh}"), title: "p", height: 100 },
  ],
  [
    "render: no file",
    "thread-claude",
    "html_render",
    { path: "{dir}/nothing.html", title: "p", height: 100 },
  ],
  ["render: idle", idle, "html_render", { html: "<p>x</p>", title: "p", height: 100 }],
  ["render: idle, neither", idle, "html_render", { title: "p", height: 100 }],
  [
    "render: outside client",
    "outside-client",
    "html_render",
    { html: "<p>x</p>", title: "p", height: 100 },
  ],
  ["preview", "thread-claude", "html_preview", { html: "<p>x</p>" }],
  [
    "preview: wide, light",
    "thread-claude",
    "html_preview",
    { html: "<p>x</p>", width: 9999, appearance: "light" },
  ],
  ["preview: idle", idle, "html_preview", { html: "<p>x</p>" }],
  ["preview: neither", "thread-claude", "html_preview", {}],
  ["preview: supervised path", "thread-codex", "html_preview", { path: "{dir}/ok.html" }],
  ["preview: supervised image", "thread-codex", "html_preview", { html: '<img src="/a.png">' }],
  ["preview: missing image", "thread-claude", "html_preview", { html: '<img src="/a.png">' }],
  ["preview: viewport", "thread-claude", "html_preview", { html: style("a{height:1vh}") }],
  ["preview: no file", "thread-claude", "html_preview", { path: "{dir}/nothing.html" }],
  ["preview: outside client", "outside-client", "html_preview", { html: "<p>x</p>" }],
  ["preview: a number for a path", "thread-claude", "html_preview", { path: 7 }],
  ["preview: words for a width", "thread-claude", "html_preview", { html: "x", width: "x" }],
  ["preview: an unknown field", "thread-claude", "html_preview", { html: "x", nobody: 1 }],
  ["preview: empty html", "thread-claude", "html_preview", { html: "" }],
  ["preview: nothing but null", "thread-claude", "html_preview", { html: null, path: null }],
  ["render: words for a height", "thread-claude", "html_render", { html: "x", title: "p", height: "x" }],
  ["render: no title", "thread-claude", "html_render", { html: "x", height: 100 }],
];

it.effect("talia: html pages", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const config = yield* Effect.provide(ServerConfig, configLayer);
      const dir = NodeFs.realpathSync(NodeFs.mkdtempSync("/tmp/talia-mcp-html-"));
      yield* Effect.addFinalizer(() =>
        Effect.sync(() => NodeFs.rmSync(dir, { recursive: true, force: true })),
      );
      makeFiles(dir);
      NodeFs.mkdirSync(config.attachmentsDir, { recursive: true });
      NodeFs.mkdirSync(config.secretsDir, { recursive: true });
      NodeFs.writeFileSync(NodePath.join(config.secretsDir, "page.html"), DOC);

      const into = (text: string) =>
        text.replaceAll("{dir}", dir).replaceAll("{state}", config.stateDir);
      const outOf = (text: string) =>
        text
          .replaceAll(bootstrap, "{bootstrap}")
          .replaceAll(dir, "{dir}")
          .replaceAll(config.stateDir, "{state}");
      const note = (outcome: Outcome): Outcome =>
        "ok" in outcome
          ? { ok: outOf(outcome.ok) }
          : { error: { tag: outcome.error.tag, message: outOf(outcome.error.message) } };

      const services = Layer.merge(
        Layer.merge(toolHandlerServices, overrides),
        Layer.merge(Layer.succeed(ServerConfig, config), browserLayer),
      );

      const recorded = yield* Effect.gen(function* () {
        const render = yield* HtmlRender.HtmlRender;
        const prepared = [];
        for (const [html, localImages = true] of pages) {
          const outcome = yield* render.prepare(into(html), localImages).pipe(
            Effect.match({ onSuccess: (ok): Outcome => ({ ok }), onFailure: failureOf }),
          );
          prepared.push({ html, localImages, ...note(outcome) });
        }
        const published = [];
        for (const path of paths) {
          const outcome = yield* render
            .publish({
              path: into(path),
              threadId: ThreadId.make("thread-claude"),
              title: "t",
              height: 100,
              localImages: true,
            })
            .pipe(
              Effect.match({
                onSuccess: (reference): Outcome => ({
                  ok: NodeFs.readFileSync(
                    NodePath.join(config.attachmentsDir, `${reference.attachmentId}.html`),
                    "utf8",
                  ),
                }),
                onFailure: failureOf,
              }),
            );
          published.push({ path, ...note(outcome) });
        }
        return { prepared, published };
      }).pipe(Effect.provide(HtmlRender.layer.pipe(Layer.provide(services))));

      writeText("html_bootstrap.html", bootstrap);
      writeJson("entities.json", {
        all: characterEntities,
        legacy: characterEntitiesLegacy,
      });
      const licence = (path: string) =>
        NodeFs.readFileSync(NodePath.join(process.cwd(), path), "utf8");
      writeText(
        "LICENSE.upstream",
        [
          "html_bootstrap.html is taken from pingdotgg/t3code:\n",
          licence("../../LICENSE"),
          "\nentities.json is taken from the character-entities and",
          "character-entities-legacy packages:\n",
          licence("node_modules/character-entities/license"),
        ].join("\n"),
      );
      writeJson("html_pages.json", {
        ...header(),
        files: files.map((file) => ({ ...file })),
        ...recorded,
      });

      const server = McpHttpServer.layer.pipe(
        Layer.provide(layerRegistry),
        Layer.provide(layerOutsideClients),
        Layer.provide(services),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);
      const http = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (caller: CallerName, body: unknown, session?: string) =>
        http.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${tokenOf(caller)}`,
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const results = [];
      for (const [label, caller, tool, argumentsGiven] of calls) {
        const opened = yield* post(caller, {
          jsonrpc: "2.0",
          id: nextId++,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          },
        });
        yield* opened.text;
        const args = JSON.parse(into(JSON.stringify(argumentsGiven)));
        const response = yield* post(
          caller,
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: tool, arguments: args },
          },
          opened.headers["mcp-session-id"],
        );
        const parsed = parseBody(response.headers["content-type"], yield* response.text);
        const answer = JSON.stringify(parsed.value);
        const scrubbed = outOf(answer).replace(
          /-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}-html/g,
          "-<uuid>-html",
        );
        const value = JSON.parse(scrubbed);
        results.push({
          label,
          caller,
          tool,
          arguments: argumentsGiven,
          ...(value.error === undefined ? { result: value.result } : { error: value.error }),
        });
      }
      writeJson("wire/html-tools.json", { ...header(), calls: results });
    }),
  ).pipe(Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
