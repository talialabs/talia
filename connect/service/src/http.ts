// What the stand-ins share: a web-style handler (Request in, Response out) behind a server that
// listens on 127.0.0.1 and nowhere else.
import * as Http from "node:http";
import * as Https from "node:https";
import type * as Net from "node:net";
import { Readable } from "node:stream";

export type Handler = (request: Request) => Promise<Response> | Response;
export interface Tls {
  readonly key: string;
  readonly cert: string;
}
export interface Listener {
  readonly port: number;
  /** Address with the scheme, without a slash at the end. */
  readonly url: string;
  readonly close: () => Promise<void>;
}

const BODY_LIMIT = 8 * 1024 * 1024;

export const json = (body: unknown, status = 200, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...headers },
  });

export const readBody = async (message: Http.IncomingMessage): Promise<Uint8Array<ArrayBuffer>> => {
  const chunks: Array<Buffer> = [];
  let size = 0;
  for await (const chunk of message as AsyncIterable<Buffer>) {
    size += chunk.length;
    if (size > BODY_LIMIT) throw new Error("The request is too large for the local service.");
    chunks.push(chunk);
  }
  return new Uint8Array(Buffer.concat(chunks));
};

export const listen = async (
  onRequest: Http.RequestListener,
  options: {
    readonly port?: number;
    readonly tls?: Tls | undefined;
    readonly onUpgrade?: (message: Http.IncomingMessage, socket: Net.Socket, head: Buffer) => void;
  } = {},
): Promise<Listener> => {
  const server = options.tls
    ? Https.createServer({ key: options.tls.key, cert: options.tls.cert }, onRequest)
    : Http.createServer(onRequest);
  const upgraded = new Set<Net.Socket>();
  const onUpgrade = options.onUpgrade;
  if (onUpgrade) {
    server.on("upgrade", (message, socket: Net.Socket, head) => {
      upgraded.add(socket);
      socket.on("close", () => upgraded.delete(socket));
      onUpgrade(message, socket, head);
    });
  }
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(options.port ?? 0, "127.0.0.1", resolve);
  });
  const { port } = server.address() as Net.AddressInfo;
  return {
    port,
    url: `${options.tls ? "https" : "http"}://127.0.0.1:${port}`,
    close: () =>
      new Promise((resolve) => {
        server.close(() => resolve());
        server.closeAllConnections();
        for (const socket of upgraded) socket.destroy();
      }),
  };
};

/** A listener for a web-style handler. The request's address has the scheme and host it was sent to. */
export const serve = (
  handler: Handler,
  options: { readonly port?: number; readonly tls?: Tls | undefined } = {},
): Promise<Listener> =>
  listen((message, reply) => {
    const answer = async () => {
      const method = message.method ?? "GET";
      const body = method === "GET" || method === "HEAD" ? undefined : await readBody(message);
      const scheme = options.tls ? "https" : "http";
      const headers = new Headers();
      for (let index = 0; index < message.rawHeaders.length; index += 2) {
        headers.append(message.rawHeaders[index]!, message.rawHeaders[index + 1]!);
      }
      const url = new URL(message.url ?? "/", `${scheme}://${message.headers.host ?? "127.0.0.1"}`);
      const response = await handler(
        new Request(url, { method, headers, ...(body?.length ? { body } : {}) }),
      );
      // Several cookies stay several lines; everything else is one line for each name.
      const sent = Object.fromEntries(response.headers) as Record<string, string | Array<string>>;
      const cookies = response.headers.getSetCookie();
      if (cookies.length > 0) sent["set-cookie"] = cookies;
      reply.writeHead(response.status, sent);
      if (response.body === null) reply.end();
      else Readable.fromWeb(response.body as never).pipe(reply);
    };
    answer().catch((error: unknown) => {
      console.error(`[local] ${message.method} ${message.url?.split("?")[0]}:`, error);
      if (!reply.headersSent) reply.writeHead(500, { "content-type": "text/plain" });
      reply.end("The local service failed; see its log.");
    });
  }, options);
