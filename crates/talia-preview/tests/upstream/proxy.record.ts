// What upstream's `publicProxy.ts` calls a local address, and how it reads a
// SOCKS request. `src/render/proxy.rs` holds talia to both.
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const source = "apps/server/src/htmlRender/publicProxy.ts";
const text = readFileSync(path.join(process.env.TALIA_UPSTREAM!, source), "utf8");

// Neither function is exported: the module is loaded as far as the proxy
// itself, which alone needs Effect.
const end = text.indexOf("/** Covers requests");
if (end < 0) throw new Error(`${source} no longer reads as expected`);
const checks = text.slice(0, end).replace(/^import (?!.*"node:).*\n/gm, "");
const copy = path.join(mkdtempSync(path.join(process.env.HOME!, "proxy-")), "checks.ts");
writeFileSync(copy, `${checks}\nexport { isLocal, readRequest };\n`);
const { isLocal, readRequest } = await import(pathToFileURL(copy).href);

// Addresses no machine holds, so that the recording is the same everywhere.
const own = ["198.51.100.7", "2a00:1450:4001::7"];
const interfaces = () => ({
  made: own.map((address) => ({ address, family: address.includes(":") ? "IPv6" : "IPv4" })),
});

const v4 = [
  "0.0.0.0 0.255.255.255 1.0.0.0 1.1.1.1 8.8.8.8 9.255.255.255 10.0.0.0 10.255.255.255 11.0.0.0",
  "100.63.255.255 100.64.0.0 100.127.255.255 100.128.0.0 126.255.255.255 127.0.0.1 127.255.255.255",
  "128.0.0.0 169.253.255.255 169.254.0.0 169.254.169.254 169.255.0.0 172.15.255.255 172.16.0.0",
  "172.31.255.255 172.32.0.0 192.167.255.255 192.168.0.0 192.168.255.255 192.169.0.0",
  "198.17.255.255 198.18.0.0 198.19.255.255 198.20.0.0 198.51.100.7 198.51.100.8 223.255.255.255",
  "224.0.0.0 239.255.255.255 240.0.0.0 255.255.255.255",
].join(" ").split(" ");
const v6 = [
  ":: ::1 ::7f00:1 ::808:808 ::ffff:127.0.0.1 ::ffff:8.8.8.8 ::ffff:c633:6407 ::fffe:7f00:1",
  "64:ff9b::7f00:1 64:ff9b::a00:1 64:ff9b::808:808 64:ff9b::c633:6407 64:ff9b:1::808:808",
  "64:ff9b:2::1 2000::1 2001::1 2001:0:ffff::1 2001:1::1 2001:4860:4860::8888",
  "2002:7f00:1::1 2002:a9fe:a9fe::1 2002:808:808::1 2002:c633:6407::1 2003::1",
  "2606:4700:4700::1111 2a00:1450:4001::7 2a00:1450:4001::8 fbff::1 fc00::1 fdff::1",
  "fe00::1 fe7f::1 fe80::1 fe80::1%eth0 febf::1 fec0::1 ff00::1 ff02::1",
].join(" ").split(" ");

const addresses = [...v4, ...v6].map((address) => ({
  address,
  local: isLocal(address, address.includes(":") ? 6 : 4, interfaces),
}));

const name = (host: string) => [3, host.length, ...Buffer.from(host, "latin1")];
const port = (value: number) => [value >> 8, value & 0xff];
const requests = [
  [],
  [5, 1, 0, 1],
  [5, 1, 0, 1, 127],
  [4, 1, 0, 1, 127, 0, 0, 1, 0, 80],
  [5, 1, 1, 1, 127, 0, 0, 1, 0, 80],
  [5, 1, 0, 2, 127, 0, 0, 1, 0, 80],
  [5, 1, 0, 1, 127, 0, 0, 1, 0],
  [5, 1, 0, 1, 127, 0, 0, 1, 0, 80],
  [5, 2, 0, 1, 8, 8, 8, 8, 1, 187, 22, 3, 1],
  [5, 1, 0, ...name("example.com"), ...port(443)],
  [5, 1, 0, ...name("example.com"), 1],
  [5, 1, 0, ...name("h\u00e9"), ...port(65535), 9],
  [5, 1, 0, ...name(""), ...port(0)],
  [5, 1, 0, 4, 0x26, 6, 0x47, 0, 0x47, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x11, ...port(80)],
  [5, 1, 0, 4, 0, 0, 0, 0],
].map((bytes) => {
  const read = readRequest(Buffer.from(bytes));
  return {
    bytes,
    read: typeof read === "object" ? { ...read, rest: read.rest.length } : (read ?? null),
  };
});

writeFileSync(
  path.join(process.argv[2]!, "proxy.json"),
  `${JSON.stringify({ source, own, addresses, requests }, null, 1)}\n`,
);
