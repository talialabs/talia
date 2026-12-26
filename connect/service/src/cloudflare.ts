// A stand-in for Cloudflare, for tests on this machine only: the tunnel and DNS calls of the account
// service, and the "edge" that leads a machine's public name to the machine.
//
// Nothing here opens a tunnel. The edge listens on 127.0.0.1, looks up the name from the Host header
// among the records the account service made, and passes the request to the local address that the
// tunnel's rules name, with the headers Cloudflare adds. What Cloudflare answers when a part of the
// way is missing (530 with "error code: 1016" or "1033", 502) it answers too.
import * as Crypto from "node:crypto";
import * as Http from "node:http";
import * as Net from "node:net";
import { Readable } from "node:stream";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as Provider from "../src/environments/ManagedEndpointProvider.ts";

export interface Tunnel {
  readonly id: string;
  readonly name: string;
  readonly createdAt: string;
  status: "inactive" | "healthy" | "down";
  connsInactiveAt: string | null;
  deletedAt: string | null;
  /** Changes when the account service disconnects a tunnel; a connector with the old one is refused. */
  secret: string;
  ingress: ReadonlyArray<{ readonly hostname?: string; readonly service: string }>;
}
export interface DnsRecord {
  readonly id: string;
  name: string;
  content: string;
  proxied: boolean;
}

const ACCOUNT = "0123456789abcdef0123456789abcdef";
const NOT_FOUND = { _tag: "NotFound", status: 404 };
const now = () => new Date().toISOString();

export const makeCloudflare = (options: {
  /** True: a name answers only while a connector says that it runs. False: as soon as the tunnel has rules. */
  readonly needsConnector: boolean;
}) => {
  const tunnels = new Map<string, Tunnel>();
  const records = new Map<string, DnsRecord>();
  const calls: Array<{ readonly at: string; readonly call: string; readonly target?: string }> = [];

  const live = (id: string) => {
    const tunnel = tunnels.get(id);
    // A thrown value becomes the cause of the client's error; the account service looks for a 404 in it.
    if (!tunnel || tunnel.deletedAt !== null) throw NOT_FOUND;
    return tunnel;
  };
  const view = ({ id, name, status, createdAt, connsInactiveAt, deletedAt }: Tunnel) => ({
    id,
    name,
    status,
    createdAt,
    connsInactiveAt,
    deletedAt,
  });
  const newSecret = () => Crypto.randomBytes(32).toString("base64");
  /** The same three parts as a real token, so that a machine that reads it finds them. */
  const token = (tunnel: Tunnel) =>
    Buffer.from(JSON.stringify({ a: ACCOUNT, t: tunnel.id, s: tunnel.secret })).toString("base64");

  type TunnelOperation = Provider.ManagedEndpointTunnelClientError["operation"];
  type DnsOperation = Provider.ManagedEndpointDnsClientError["operation"];
  const note = (call: string, target?: string) =>
    calls.push({ at: now(), call, ...(target === undefined ? {} : { target }) });

  const tunnelCall = <A>(operation: TunnelOperation, target: string | undefined, run: () => A) =>
    Effect.suspend(() => {
      note(`tunnel ${operation}`, target);
      try {
        return Effect.succeed(run());
      } catch (cause) {
        return Effect.fail(
          new Provider.ManagedEndpointTunnelClientError({
            operation,
            ...(target === undefined ? {} : { tunnelId: target }),
            cause,
          }),
        );
      }
    });
  const dnsCall = <A>(operation: DnsOperation, target: string, run: () => A) =>
    Effect.suspend(() => {
      note(`dns ${operation}`, target);
      try {
        return Effect.succeed(run());
      } catch (cause) {
        return Effect.fail(
          new Provider.ManagedEndpointDnsClientError({ operation, hostname: target, cause }),
        );
      }
    });

  const layerTunnels = Provider.layerTunnelClient({
    get: (id) => tunnelCall("get", id, () => view(live(id))),
    list: (request) =>
      tunnelCall("list", request.name ?? request.includePrefix, () => {
        const found = [...tunnels.values()].filter(
          (tunnel) =>
            tunnel.deletedAt === null &&
            (request.name === undefined || tunnel.name === request.name) &&
            (request.includePrefix === undefined ||
              tunnel.name.startsWith(request.includePrefix)) &&
            (request.status === undefined || tunnel.status === request.status) &&
            (request.existedAt === undefined || tunnel.createdAt <= request.existedAt) &&
            (request.wasInactiveAt === undefined ||
              (tunnel.connsInactiveAt !== null && tunnel.connsInactiveAt <= request.wasInactiveAt)),
        );
        const page = request.page ?? 1;
        const perPage = request.perPage ?? 20;
        return {
          result: found.slice((page - 1) * perPage, page * perPage).map(view),
          resultInfo: { page, perPage, totalCount: found.length },
        };
      }),
    create: (request) =>
      tunnelCall("create", undefined, () => {
        if (
          [...tunnels.values()].some(
            (tunnel) => tunnel.deletedAt === null && tunnel.name === request.name,
          )
        ) {
          throw {
            _tag: "Conflict",
            status: 409,
            code: 1013,
            message: "You already have a tunnel with this name.",
          };
        }
        const tunnel: Tunnel = {
          id: Crypto.randomUUID(),
          name: request.name,
          status: "inactive",
          createdAt: now(),
          connsInactiveAt: null,
          deletedAt: null,
          secret: newSecret(),
          ingress: [],
        };
        tunnels.set(tunnel.id, tunnel);
        return view(tunnel);
      }),
    putConfiguration: (id, config) =>
      tunnelCall("put-configuration", id, () => {
        live(id).ingress = [...config.ingress];
        return { ingress: config.ingress };
      }),
    getConfiguration: (id) =>
      tunnelCall("get-configuration", id, () => ({ ingress: live(id).ingress })),
    getToken: (id) => tunnelCall("get-token", id, () => token(live(id))),
    delete: (id) =>
      tunnelCall("delete", id, () => {
        const tunnel = live(id);
        if (tunnel.status === "healthy") {
          throw {
            _tag: "BadRequest",
            code: 1022,
            message:
              "This tunnel has active connections. Please stop all cloudflared replicas, or wait a few minutes for connections to close, then try again.",
          };
        }
        tunnel.deletedAt = now();
        return {};
      }),
    disconnect: (id) =>
      tunnelCall("disconnect", id, () => {
        const tunnel = live(id);
        tunnel.secret = newSecret();
        setConnected(id, false);
      }),
  });
  const layerDns = Provider.layerDnsClient({
    listRecords: (hostname) =>
      dnsCall("list-records", hostname, () =>
        [...records.values()]
          .filter((record) => record.name === hostname)
          .map(({ id }) => ({ id })),
      ),
    createRecord: (request) =>
      dnsCall("create-record", request.name, () => {
        if ([...records.values()].some((record) => record.name === request.name)) {
          throw {
            _tag: "BadRequest",
            status: 400,
            code: 81053,
            message: "A record with that host already exists.",
          };
        }
        const id = Crypto.randomBytes(16).toString("hex");
        records.set(id, {
          id,
          name: request.name,
          content: request.content,
          proxied: request.proxied,
        });
        return { id };
      }),
    updateRecord: (id, request) =>
      dnsCall("update-record", request.name, () => {
        const record = records.get(id);
        if (!record) throw NOT_FOUND;
        record.name = request.name;
        record.content = request.content;
        record.proxied = request.proxied;
        return { id };
      }),
    deleteRecord: (id) =>
      dnsCall("delete-record", id, () => {
        if (!records.delete(id)) throw NOT_FOUND;
        return {};
      }),
  });
  const layerClients = Layer.merge(layerTunnels, layerDns);

  /** What Cloudflare shows about a tunnel when its connector comes or goes. */
  const setConnected = (id: string, connected: boolean) => {
    const tunnel = tunnels.get(id);
    if (!tunnel || tunnel.deletedAt !== null) return false;
    if (connected) {
      tunnel.status = "healthy";
      tunnel.connsInactiveAt = null;
    } else if (tunnel.status === "healthy" || tunnel.status === "inactive") {
      tunnel.status = "down";
      tunnel.connsInactiveAt = now();
    }
    return true;
  };
  /** For the stand-in of cloudflared: which rules a token may serve, or nothing when it is no longer good. */
  const connector = (value: string) => {
    try {
      const { t, s } = JSON.parse(Buffer.from(value, "base64").toString("utf8")) as {
        t: string;
        s: string;
      };
      const tunnel = live(t);
      return tunnel.secret === s ? tunnel : undefined;
    } catch {
      return undefined;
    }
  };

  /** Where a public name leads, or what Cloudflare would answer instead. */
  const route = (
    hostname: string,
  ): { readonly origin: URL } | { readonly status: number; readonly text: string } => {
    const record = [...records.values()].find((entry) => entry.name === hostname);
    const tunnel = record && tunnels.get(record.content.replace(/\.cfargotunnel\.com$/u, ""));
    if (!record || !tunnel || tunnel.deletedAt !== null)
      return { status: 530, text: "error code: 1016" };
    if (tunnel.status === "down" || (options.needsConnector && tunnel.status !== "healthy")) {
      return { status: 530, text: "error code: 1033" };
    }
    const rule = tunnel.ingress.find(
      (entry) => entry.hostname === undefined || entry.hostname === hostname,
    );
    if (!rule?.service.startsWith("http://")) return { status: 404, text: "" };
    const origin = new URL(rule.service);
    // As the account service demands of every machine; a mistake here must not reach another computer.
    if (!["127.0.0.1", "localhost", "[::1]"].includes(origin.hostname))
      return { status: 502, text: "" };
    return { origin };
  };

  const forwardedHeaders = (message: Http.IncomingMessage, hostname: string) => {
    const kept = message.rawHeaders.flatMap((name, index) =>
      index % 2 === 0 && !/^(host|cf-.*|cdn-loop|x-forwarded-(for|proto))$/iu.test(name)
        ? [name, message.rawHeaders[index + 1]!]
        : [],
    );
    return [
      ...["Host", hostname, "Cf-Ray", `${Crypto.randomBytes(8).toString("hex")}-LOC`],
      ...[
        "Cf-Connecting-Ip",
        "198.51.100.7",
        "Cf-Ipcountry",
        "XX",
        "Cf-Visitor",
        '{"scheme":"https"}',
      ],
      ...[
        "X-Forwarded-For",
        "198.51.100.7",
        "X-Forwarded-Proto",
        "https",
        "Cdn-Loop",
        "cloudflare; loops=1",
      ],
      ...kept,
    ];
  };
  const hostOf = (message: Http.IncomingMessage) =>
    (message.headers.host ?? "").replace(/:\d+$/u, "").toLowerCase();
  const target = (origin: URL) => ({
    host: origin.hostname.replace(/^\[(.*)\]$/u, "$1"),
    port: Number(origin.port || 80),
  });

  const onRequest: Http.RequestListener = (message, reply) => {
    const hostname = hostOf(message);
    const way = route(hostname);
    if (!("origin" in way)) {
      reply.writeHead(way.status, { "content-type": "text/plain" }).end(way.text);
      return;
    }
    const upstream = Http.request(
      {
        ...target(way.origin),
        method: message.method,
        path: message.url,
        headers: forwardedHeaders(message, hostname),
      },
      (answer) => {
        reply.writeHead(answer.statusCode ?? 502, answer.statusMessage, answer.rawHeaders);
        answer.pipe(reply);
      },
    );
    upstream.on("error", () => {
      if (!reply.headersSent) reply.writeHead(502, { "content-type": "text/plain" });
      reply.end();
    });
    reply.on("close", () => upstream.destroy());
    message.pipe(upstream);
  };
  const onUpgrade = (message: Http.IncomingMessage, socket: Net.Socket, head: Buffer) => {
    const hostname = hostOf(message);
    const way = route(hostname);
    if (!("origin" in way)) {
      socket.end(
        `HTTP/1.1 ${way.status} Unreachable\r\nContent-Length: ${way.text.length}\r\n\r\n${way.text}`,
      );
      return;
    }
    const upstream = Net.connect(target(way.origin), () => {
      const headers = forwardedHeaders(message, hostname);
      const lines = headers.flatMap((name, index) =>
        index % 2 === 0 ? [`${name}: ${headers[index + 1]}`] : [],
      );
      upstream.write(`${message.method} ${message.url} HTTP/1.1\r\n${lines.join("\r\n")}\r\n\r\n`);
      if (head.length > 0) upstream.write(head);
      upstream.pipe(socket).pipe(upstream);
    });
    upstream.on("error", () => socket.destroy());
    socket.on("error", () => upstream.destroy());
    socket.on("close", () => upstream.destroy());
  };

  return {
    tunnels,
    records,
    calls,
    layerClients,
    setConnected,
    connector,
    token,
    onRequest,
    onUpgrade,
  };
};
export type Cloudflare = ReturnType<typeof makeCloudflare>;

/**
 * The account service's own request to a machine. It asks for https://<machine's name>/…, as it demands
 * of every machine; Cloudflare would end that TLS connection and pass the request on, and so does this:
 * the name goes to the edge above in the Host header. Every other address is refused.
 */
export const requestThroughEdge = async (
  request: Request,
  edge: { readonly port: number; readonly domain: string },
): Promise<Response> => {
  const url = new URL(request.url);
  if (url.protocol !== "https:" || !url.hostname.endsWith(`.${edge.domain}`)) {
    throw new Error(
      `The local service reaches nothing outside this machine, and was asked for ${url.origin}.`,
    );
  }
  const body = new Uint8Array(await request.arrayBuffer());
  return await new Promise<Response>((resolve, reject) => {
    const sent = Http.request(
      {
        host: "127.0.0.1",
        port: edge.port,
        method: request.method,
        path: `${url.pathname}${url.search}`,
        headers: {
          ...Object.fromEntries(request.headers),
          host: url.hostname,
          "content-length": String(body.length),
        },
        signal: request.signal,
      },
      (answer) => {
        const status = answer.statusCode ?? 502;
        const headers = new Headers();
        for (let index = 0; index < answer.rawHeaders.length; index += 2) {
          headers.append(answer.rawHeaders[index]!, answer.rawHeaders[index + 1]!);
        }
        const empty = status === 204 || status === 304;
        if (empty) answer.resume();
        resolve(
          new Response(empty ? null : (Readable.toWeb(answer) as ReadableStream), {
            status,
            headers,
          }),
        );
      },
    );
    sent.on("error", reject);
    sent.end(body);
  });
};
