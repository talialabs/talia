// What upstream's Node makes of a file that NODE_EXTRA_CA_CERTS names: whether
// each server of the fixtures is then trusted, and whether Node says it could
// not load the file. Run by certificates.sh.
import { execFile } from "node:child_process";
import { createPrivateKey } from "node:crypto";
import * as fs from "node:fs";
import https from "node:https";

const [fixtures] = process.argv.slice(2);
const read = (name) => fs.readFileSync(`${fixtures}/${name}`, "utf8");
const ca = read("ca.pem");
const broken = "-----BEGIN CERTIFICATE-----\nnot base64 at all!!\n-----END CERTIFICATE-----\n";
const empty = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
// Another block that is no certificate.
const other = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n";
const files = {
  "none.pem": "no certificate here\n",
  "nothing.pem": "",
  "authority-then-broken.pem": ca + broken,
  "broken-then-authority.pem": broken + ca,
  "authority-then-not-one.pem": ca + empty,
  "not-one-then-authority.pem": empty + ca,
  "other-block-then-authority.pem": other + ca,
  "trusted-block.pem": ca.replaceAll("CERTIFICATE", "TRUSTED CERTIFICATE"),
  "among-words.pem": `some words\n${ca}and after\n`,
  "odd-then-authority.pem": read("odd.pem") + ca,
  "crlf.pem": ca.replaceAll("\n", "\r\n"),
};
for (const [name, text] of Object.entries(files)) fs.writeFileSync(`${fixtures}/${name}`, text);

const names = [
  "host", "elsewhere", "no-serving", "self", "self-elsewhere", "expired",
  "under-nas", "under-mute", "box", "under-old", "under-sub", "under-dull",
  "client-ca", "under-client", "signer", "under-signer", "under-bound",
  "mid", "under-mid", "under-mid-whole",
];
const servers = {};
for (const name of names) {
  const key = { key: fs.readFileSync(`${fixtures}/${name}.key.der`), format: "der", type: "pkcs8" };
  const pem = createPrivateKey(key).export({ format: "pem", type: "pkcs8" });
  const server = https.createServer({ cert: read(`${name}.pem`), key: pem }, (_, response) => response.end("ok"));
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  servers[name] = server;
}
const urls = Object.fromEntries(
  Object.entries(servers).map(([name, server]) => [name, `https://127.0.0.1:${server.address().port}/`]),
);

// One Node per file, as the variable is read once.
const child = `
const ask = (url) => fetch(url).then((r) => r.text()).catch((e) => e.cause?.code ?? e.message);
(async () => {
  const answers = {};
  for (const [name, url] of Object.entries(JSON.parse(process.argv[1]))) answers[name] = await ask(url);
  console.log(JSON.stringify(answers));
})();
`;
// With `system`, Node's own roots are OpenSSL's, which are read from there.
const ask = (file, system = null) =>
  new Promise((done, fail) => {
    const env = { PATH: process.env.PATH, ...(file === null ? {} : { NODE_EXTRA_CA_CERTS: `${fixtures}/${file}` }) };
    if (system !== null) Object.assign(env, { NODE_OPTIONS: "--use-openssl-ca", SSL_CERT_FILE: `${fixtures}/${system}` });
    execFile(process.execPath, ["-e", child, JSON.stringify(urls)], { env }, (error, out, err) =>
      error ? fail(error) : done({ servers: JSON.parse(out), ignored: err.includes("Ignoring extra certs") }),
    );
  });

const cases = [];
const authorities = [
  "ca", "self", "self-elsewhere", "expired", "nas", "mute", "box", "old-ca", "flat-ca", "dull-ca",
  "client-ca", "signer", "bound-ca", "mid", "root", "root-and-mid",
].map((name) => `${name}.pem`);
for (const file of [null, "missing.pem", ...authorities, ...Object.keys(files)]) {
  cases.push({ file, ...(await ask(file)) });
}
// Where the system trusts the root: what a server forgot to send may be in the file.
const helped = [];
const system = "root.pem";
for (const file of [null, "mid.pem", "sub.pem", "ca.pem"]) helped.push({ system, file, ...(await ask(file, system)) });
for (const server of Object.values(servers)) server.close();
fs.writeFileSync(`${fixtures}/node.json`, `${JSON.stringify({ node: process.version, cases, helped }, null, 2)}\n`);
