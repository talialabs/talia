// What upstream makes of a clone URL said the other way, as a clone tries it
// when the first protocol is turned away (`packages/shared/src/cloneUrl.ts`).
// Every name and host is made up or a forge's own.
import { file, writeExpected } from "./lib.mjs";

const { cloneUrlForProtocol, cloneUrlProtocol } = await file("packages/shared/src/cloneUrl.ts");

const urls = [
  "git@github.com:acme/app.git",
  "https://github.com/acme/app.git",
  "https://github.com/acme/app",
  " ssh://git@github.com/acme/app.git ",
  "git@gitlab.com:group/sub/app.git",
  "https://gitlab.example.test/group/app.git",
  "https://me@gitlab.example.test/group/app.git",
  "ssh://git@forge.example.test:2222/acme/app.git",
  "https://forge.example.test:8443/acme/app.git",
  "ssh://git@forge.example.test/acme/my app#1.git",
  "ssh://git@forge.example.test/acme/100%.git",
  "ssh://git@forge.example.test/acme/a%20b.git",
  "git@forge.example.test:acme/my app.git",
  "git@forge.example.test:/srv/app.git",
  "https://forge.example.test/acme/a%20b.git",
  "https://forge.example.test/acme/app.git?token=x",
  "https://forge.example.test/acme/app.git#main",
  "https://forge.example.test/acme/bad%zz.git",
  "forge-alias:acme/app.git",
  "git@[::1]:acme/app.git",
  "git@ssh.bitbucket.org:acme/app.git",
  "git@altssh.bitbucket.org:acme/app.git",
  "https://bitbucket.org/acme/app.git",
  "git@ssh.dev.azure.com:v3/acme/Shop/site",
  "git@SSH.DEV.AZURE.COM:v3/acme/Shop/site/",
  "git@ssh.dev.azure.com:acme/Shop/site",
  "https://acme@dev.azure.com/acme/Shop/_git/site",
  "https://dev.azure.com/acme/_git/Shop",
  "https://dev.azure.com/acme/Shop/site",
  "acme@vs-ssh.visualstudio.com:v3/acme/Shop/site",
  "https://acme.visualstudio.com/Shop/_git/site",
  "https://acme.visualstudio.com/DefaultCollection/_git/site",
  "git://forge.example.test/acme/app.git",
  "file:///srv/app.git",
  "/srv/app.git",
  "C:\\repos\\app",
  "c:/repos/app",
  "app",
  "",
];

writeExpected(
  "clone_url",
  urls.map((url) => ({
    url,
    protocol: cloneUrlProtocol(url),
    https: cloneUrlForProtocol(url, "https"),
    ssh: cloneUrlForProtocol(url, "ssh"),
  })),
);
