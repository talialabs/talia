// What upstream's `installPdfDocumentNavigation` answers for each paused
// response, against a CDP session that only writes down what it is sent.
// `tests/it/pdf.rs` asks talia the same.
import { writeFileSync } from "node:fs";
import * as path from "node:path";

import { load } from "./resolve.ts";

const { installPdfDocumentNavigation } = await load(
  "apps/server/src/preview/PdfDocumentNavigation.ts",
);

const pdf = [{ name: "Content-Type", value: "application/pdf" }];
const asset = "http://127.0.0.1:3773/api/assets/token/report.pdf";
const paused = (change: Record<string, unknown> = {}, request: Record<string, unknown> = {}) => ({
  requestId: "held",
  frameId: "main",
  responseStatusCode: 200,
  responseHeaders: pdf,
  ...change,
  request: { method: "GET", url: asset, ...request },
});
const to = (url: string) => paused({}, { url });
const typed = (value: string) =>
  paused({ responseHeaders: [{ name: "content-type", value }] });

const events = [
  paused(),
  paused({}, { method: "POST" }),
  paused({ frameId: "inner" }),
  paused({ responseStatusCode: undefined, responseErrorReason: "Failed" }),
  paused({ responseStatusCode: 301 }),
  paused({ responseStatusCode: 304 }),
  paused({ responseStatusCode: 206 }),
  paused({ responseStatusCode: 401 }),
  paused({ responseStatusCode: 404 }),
  paused({ responseStatusCode: 500 }),
  paused({ responseHeaders: [] }),
  paused({ responseHeaders: undefined }),
  typed("text/html"),
  typed("application/pdf; charset=binary"),
  typed(" Application/PDF "),
  typed("application/pdfx"),
  to("http://127.0.0.1:3773/api/assets/token/REPORT.PDF"),
  to("http://127.0.0.1:3773/api/assets/token/report.pdf?download=1"),
  to("http://127.0.0.1:3773/api/assets/token/report.pdfx"),
  to("http://127.0.0.1:3773/api/assets/token/pdf"),
  to("http://127.0.0.1:3773/api/assets/.pdf"),
  to("http://127.0.0.1:3773/api/assetsreport.pdf"),
  to("http://127.0.0.1:3773/files/api/assets/report.pdf"),
  to("https://elsewhere.test/api/assets/token/report.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/My%20Report%20%C3%A9%F0%9F%93%84.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/%3C%26%22%27%3E__name__%24%26.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%2Fb.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%2.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%zz.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%FF.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%ED%A0%80.pdf"),
  to("http://127.0.0.1:3773/api/assets/token/a%C0%AF.pdf"),
];

const cases = [];
let pattern: unknown;
for (const event of events) {
  let heard: (event: unknown) => void = () => {};
  const sent: Array<[string, any]> = [];
  await installPdfDocumentNavigation(
    {
      send: async (method: string, params: any) => {
        if (method === "Runtime.evaluate") return { result: { value: false } };
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Fetch.enable") pattern = params.patterns[0];
        else sent.push([method, params]);
        return {};
      },
      on: (_: string, listener: (event: unknown) => void) => {
        heard = listener;
      },
    },
    { handleAuthRequests: true },
  );
  heard(event);
  await new Promise((resolve) => setImmediate(resolve));
  if (sent.length !== 1) throw new Error(`${sent.length} answers to ${JSON.stringify(event)}`);
  cases.push([event, sent[0]]);
}

writeFileSync(
  path.join(process.argv[2]!, "pdf.json"),
  `${JSON.stringify({ pattern, cases }, null, 1)}\n`,
);
