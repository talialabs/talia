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
  "crlf.pem": ca.replaceAll("\n", "\r\n"),
};
for (const [name, text] of Object.entries(files)) fs.writeFileSync(`${fixtures}/${name}`, text);

const servers = {};
for (const name of ["host", "elsewhere", "self", "self-elsewhere", "expired"]) {
  const key = { key: fs.readFileSync(`${fixtures}/${name}.key.der`), format: "der", type: "pkcs8" };
  const pem = createPrivateKey(key).export({ format: "pem", type: "pkcs8" });
  const server = https.createServer({ cert: read(`${name}.pem`), key: pem }, (_, response) => response.end("ok"));
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  servers[name] = server;
}

const child = "fetch(process.argv[1]).then((r) => r.text()).then(console.log, (e) => console.log(e.cause?.code ?? e.message))";
const ask = (server, file) =>
  new Promise((done, fail) => {
    const env = { PATH: process.env.PATH, ...(file === null ? {} : { NODE_EXTRA_CA_CERTS: `${fixtures}/${file}` }) };
    const url = `https://127.0.0.1:${servers[server].address().port}/`;
    execFile(process.execPath, ["-e", child, url], { env }, (error, out, err) =>
      error ? fail(error) : done({ answer: out.trim(), ignored: err.includes("Ignoring extra certs") }),
    );
  });

const cases = [];
for (const file of [null, "ca.pem", "missing.pem", "self.pem", "self-elsewhere.pem", "expired.pem", ...Object.keys(files)]) {
  const found = { file, servers: {}, ignored: false };
  for (const server of Object.keys(servers)) {
    const { answer, ignored } = await ask(server, file);
    found.servers[server] = answer;
    found.ignored ||= ignored;
  }
  cases.push(found);
}
for (const server of Object.values(servers)) server.close();
fs.writeFileSync(`${fixtures}/node.json`, `${JSON.stringify({ node: process.version, cases }, null, 2)}\n`);
