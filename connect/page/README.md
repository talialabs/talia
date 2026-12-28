# The page of Talia Connect

The page a person opens on a phone or on any computer: they sign in, and all their machines are there. It is the hosted web app of the pinned upstream (`scripts/upstream-pin.sh`), built under our name and with our addresses. Its steps are upstream's: sign in, the account's machines appear and connect, one that is off is shown with its details, the account menu removes a machine, signing out removes them all.

The app that a machine serves by itself (`scripts/build-upstream-web.sh`) stays upstream's, unchanged.

## Build

Once per machine: `scripts/setup-upstream.sh`, and Playwright's Chromium headless shell in the revision that upstream names (1248 at this pin), which the test in patch 06 runs in. Then, with all six settings in the environment:

```sh
export TALIA_CONNECT_PAGE_URL=https://app.talialabs.dev
export TALIA_CONNECT_RELAY_URL=https://relay.talialabs.dev
export TALIA_CONNECT_CLERK_PUBLISHABLE_KEY=pk_live_...
export TALIA_CONNECT_CLERK_JWT_TEMPLATE=talia-connect
export TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID=...
export TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID=...
scripts/heavy connect/page/build.sh     # writes connect/page/dist, a few minutes
```

| Setting | What it is |
|---|---|
| `TALIA_CONNECT_PAGE_URL` | Where this page is served. `https://`, no path. |
| `TALIA_CONNECT_RELAY_URL` | Where the account service is. `https://`, no path. |
| `TALIA_CONNECT_CLERK_PUBLISHABLE_KEY` | Clerk's publishable key. A `pk_live_` key works only on its own domain, and the page must be under it. |
| `TALIA_CONNECT_CLERK_JWT_TEMPLATE` | The name of the Clerk JWT template whose token the service takes: `talia-connect` (`connect/service`). |
| `TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID` | The public OAuth client that `talia connect` signs in with, through the page at `/connect`. |
| `TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID` | The desktop app's own, another one, through the same page. |

All six end up in the page, where anybody can read them. No secret key belongs here: the build refuses whatever begins with `sk_`, a key that does not hold Clerk's address, a template or client id with other signs than letters, digits, `-` and `_`, and the same client id twice.

### `/connect`

| Address | Who signs in |
|---|---|
| `/connect#state=…&challenge=…&port=…` | the command `talia connect`, on any port |
| `/connect#state=…&challenge=…&port=…&client=app` | the desktop app, on port 34338, 34339 or 34340 only, the ones that Clerk knows |
| with any other `client`, another port for the app, or something missing | nobody: "This connect link is incomplete", and to press "Sign in" in the app again, or without a `client` to run the command again |

The page says which of the two it is, and sends the person on to Clerk with that one's client id. An address never brings a client id with it.

The command's address leads back to 127.0.0.1, so it works only in a browser on the computer where the command runs. Opened anywhere else it used to end, after the approval, on a page that cannot be reached. So for the command the page says this and waits for "Continue"; before, it went on by itself before anybody could read. The app's address goes on by itself.

Where it waits, the page says who is signed in and offers "Use another account": it signs out in this browser and opens the sign-in again, which leads on with the same request. A sign-out in the app or by the command leaves the browser signed in, so without this one always came back to the same account. The app asks for the same choice with `choose` in its address (`#…&client=app&choose=1`). It only ever makes the page wait, whatever its value, and changes nothing about what is checked or sent on.

The app also tells the thumbprint of its key (`key=…`, `patches/10`), so that a lost computer can be signed out later. The page, with its own session, has the account's service know that key and sends the app the answer along: a code of one use after the `state` (`state=<state>.<code>`), which is worth nothing without that key. It is made before the person says yes at Clerk, and reaches the app only after that. A service that does not know the apps yet answers 404, and the page goes on without a code; one that is not reached is said, with "Try again". Without a session the page first opens the sign-in, which then leads back here (`?signed-in=1`) and not straight to Clerk. Inside another page's frame no code is asked for.

Any program on the person's computer can open this address in the app's name, and so can one on a server whose port is forwarded there (`ssh -L`, or an editor that forwards by itself). So for the app the page says "Only go on if you have just pressed “Sign in” in the Talia app", and asks Clerk to ask (`prompt=consent`, which Clerk does each time anyway). Somebody who is signed in sees the sentence only for a moment, since the page goes on by itself; what stops such a program is the question at Clerk. `connect/service/README.md` says why there are two and what each may do.

## What is changed, and where

- `patches/`: the few changes to upstream's sources. Our logo. What only makes sense at upstream is hidden: the paid plan, their phone apps and the notifications to them, the hand-off to their desktop app, their documentation links, their GitHub app and the star prompt. How to install and update says what is true of talia: the page without a computer has the install line (below; none for Windows, there is no version), which breaks on a phone where upstream cuts it off, and a machine that cannot update itself gets `talia update` to copy. A prompt link says how to go on when nobody is signed in or no computer is connected. A link to a thread that was copied out of upstream's app (`app.t3.codes/threads/…`) opens here too. The desktop app signs in through `/connect` with an application of its own. For the command, `/connect` says on which computer it works. Where `/connect` waits, another account can be chosen. A phone can be told when a thread needs its person (07, below). A lost computer can be signed out (11, below).
- `patches/09` and `brand/icon-maskable-512x512.png`: an icon that Android may cut to its own shape, with nothing of the name near the edge.
- `patches/12`: Clerk's library sends it no usage figures. With a development key it would, by itself.
- `patches/13`: links to [our privacy page](https://talialabs.dev/privacy) and [terms](https://talialabs.dev/terms) (`site/src/pages`), in Clerk's sign-in window and in Settings, About.
- `texts.mjs`: the few texts that the patches add and upstream has no translations of, in all of its languages.
- `brand/`: our icons (`draw.mjs` draws them from `docs/design/logo/`) and `logo.mjs`.
- `names.mjs`: upstream's names and ours, and the two texts that stay as they are because they say what is so: the name a linked machine is entered under (`T3 Code · …`), and the default branch prefix (`t3`).
- `rename.mjs` applies them to what was built. `translations.mjs` runs before the build. It files those of `texts.mjs`, and the translations of a message with a name a second time, under its new words, so that it stays translated.
- `check.mjs`: searches the built page for upstream's names and pictures, and for secret keys. What may stay is in `allowed.mjs`, word by word, each with why: the wire, keys in the browser's storage, names inside the program. The build also asks it whether all six settings are in the page. `check.mjs --self-test`, which the build runs, plants each of these faults and expects it to be found.

The wire is upstream's, also where it says `t3`.

After the pin moves, run the build. It stops at a patch that no longer applies, at a renaming rule that finds nothing, at a new name that the check does not know, at a patched package that no longer type checks, at a test of upstream's that a patch changes and that fails, and at an allowed one that is gone (a new key in the browser's storage goes into `allowed.mjs`). Then look at the page: `. scripts/upstream-env.sh && node connect/page/look.mjs` takes pictures into `pictures/`. The page is served from this machine and opened at its own address (`at-its-address.mjs`), because a live key of Clerk is used nowhere else. It also looks where `/connect` sends somebody who is signed in, and signs an app out under "Apps", with a small stand-in for Clerk's script.

### The install line

`curl -fsSL https://app.talialabs.dev/get | sh`. `/get` is only a redirect (`_redirects`: 302, `no-store`) to `scripts/get` in `main` on GitHub, so no build of the page holds an old copy. Cloudflare looks at `_redirects` before the files and before "every address is the page"; the app has no route of that name, and its service worker answers no requests.

The long line at the top of `scripts/get` has `--proto '=https' --tlsv1.2`, and this one is as safe without them. The address is written with `https://`, and what it leads to is `https://` as well and is said over that connection. So `curl` speaks plain http only if this page or GitHub sends it there, and either could then as well send a bad script over https. GitHub speaks no TLS older than 1.2, and nobody in between can talk two sides that both know a newer one down to an older. What the script fetches, it still fetches with both, and checks it.

### Notices on the phone

"Notify me on this phone" in Settings, Notifications (`patches/07`); what goes over and to whom is in `docs/design/as-built/talia-connect.md`, "Notices on the phone".

- `apps/web/src/phoneNotices/`: `phoneNotices.ts` decides (on, off, a machine that is gone, a new key), `pushBrowser.ts` is the browser's side, `index.ts` ties both to the app. The row is `PhoneNoticesSettings.tsx`, only on a phone or tablet.
- `public/notices-worker.js` is the service worker. It shows notices and opens threads. It has no `fetch` handler and no cache, and must not get one here: then an old page could outlive a deployment. The page registers it only once somebody has switched the notices on, and asks for a newer one (`update()`), past any cache, at each opening. A worker of an older deployment has to understand the messages of a newer machine, and the other way round: `v` in the message is for that.
- Never rename or remove `/notices-worker.js`: phones that have it ask for that address, and would keep the last one.

`try-notices.sh <program talia>` tries it in a headless browser (`try-notices.mjs`) against a talia on this machine, and takes pictures. That talia is reached as a machine of an account is: a made-up account service lists it, and its real sign-in checks every request. A headless browser has no push service, so its address is made up; that a notice arrives on a real phone is tried by hand.

### A lost computer

"Apps" in the account window (`patches/11`, `AppsUserProfilePage.tsx`) lists the computers on which the desktop app is signed in, and signs one out. Only this page can: the service takes a "Sign out" from the page's own session and from no app (`connect/service/README.md`). The question before it names the apps that are out as well, because the service has not seen them confirm their key: once one app of the account was signed out, only confirmed ones are let in.

A machine asks nobody about a session it has already given. So the page also has the machines it is connected to forget the ended keys, however long ago that was: a pairing there is renewed for as long as it is used. Each machine is asked once for each key while "Apps" is open, one key after the other. One that failed is asked again with "Refresh" and when the machine connects anew. This happens only where the page may change who has access, and never with this browser's own key. The page names the machines that did it. The person's apps do the others when they connect to them, which this page cannot see.

What a machine forgets is the app's key and what hangs on it. A session without a key (paired with a starting server's code, or over SSH) stays, so the steps below the list lead to "Sharing & access" of each machine. They also name the other things that no press undoes. A browser that was ended at Clerk can open machines for 30 minutes more (the service's token) and use one for an hour after that (the machine's session): hence the hour and a half. The sign-in of the `talia` command on that computer can still change the account's list of machines, but opens none.

An app is in the list from its first use after 27 December 2026, when the service began to write them down. One that is missing is not confirmed either, so it is refused as well once any app was signed out.

## Put it online

A static Cloudflare Worker, like `site/`: `wrangler.jsonc` here, the headers in `_headers`, every address answered by the one page. There is no worker script, so a tab of an older build that asks for a file that is gone gets the page instead of a 404.

1. In Clerk: name the application **Talia** (its sign-in window and mails show that name), upload `brand/icon-512x512.png` as its logo, add the JWT template `talia-connect` with the claims `{ "aud": "talia-connect" }`, and two public OAuth applications (authorization code with PKCE): one for `talia connect` with the redirect `http://127.0.0.1:34338/callback`, one for the desktop app with that and the ports 34339 and 34340. Leave the consent screen of both on, and make no third one. **Domains > Allowed subdomains**: on, only the page's name (`app.talialabs.dev`). By default Clerk answers a page on any name under its domain, and linked machines have names there too. `connect/service/README.md` has the whole set-up and why.
2. Put the account service online first, at the address you will build with. An older service than the page knows no apps: "Apps" then says that it cannot be reached.
3. Let GitHub build it: `gh workflow run connect-page.yml --ref main`. The run (`.github/workflows/connect-page.yml`) builds with the real settings, which are written there, looks at the page as above and keeps it for five days. Only from a run that is green all through:
   `rm -rf connect/page/dist && gh run download <run> -n connect-page-<commit> -D connect/page/dist`
   A pull request that changes the page gets such a run too. Its artifact is called `connect-page-pull-request-…` and is not for putting online. Building here, as above, works as well.
4. `cd connect/page && wrangler deploy`
   The first time `wrangler deploy --domain app.talialabs.dev`, which gives the Worker its address; later ones keep it.
5. `curl -sI https://app.talialabs.dev/get` has to say `302`, `no-store` and the address of `scripts/get` on GitHub.

The MIT notice of the app this is built from is served at `/LICENSE-upstream.txt`, those of its libraries in Settings → About.

## What the page asks of the service

Besides upstream's account routes: `POST /v1/client/app-sign-ins` for the app's key (above), `GET` of the same address and `DELETE /v1/client/app-sign-ins/<key>` for "Apps", and `GET /v1/client/t3chat-link` gives the page the number of machines an account may have. Our service always says it: `{"available": false, "link": null, "maxTunnelsOverride": 5}`. Without the last field the page takes upstream's default of 3. The page offers no plan to buy.

## Signing in on one machine, with the real Clerk

Done on 25 December 2026 with a development instance, before anything was online: the page was signed in to at a phone's size, listed a linked talia and connected to it, and `talia connect --browser` signed in through `/connect`. To repeat it:

- Build with the final addresses, and in a copy of `dist` replace the service's address with `https://127.0.0.1:<port>` (it is in two scripts).
- Serve that copy over HTTPS on 127.0.0.1 and start the browser with `--host-resolver-rules=MAP app.talialabs.dev:443 127.0.0.1:<port>`: Clerk then sees the page's real address, which the service checks in each token. The same rule leads `*.connect.test` to the `edgeUrl` of `connect/service/local --tls`.
- Give `connect/service/src/main.ts`, in a copy too, the real keys instead of the stand-in's, and let its `fetch` through to `https://api.clerk.com`. The secret key comes from a file, never from an argument.
- talia trusts the certificate through `SSL_CERT_FILE`, with the system's own certificates in the same file.
- On a development instance with test mode on, an address with `+clerk_test` in it signs in with the code 424242 and gets no mail. The live one has no test mode.

Besides our addresses and Clerk's own (`clerk.talialabs.dev`), Clerk's code in the page asks `img.clerk.com`, `cdn.protect.clerk.com` and `*.client.protect.clerk.com`, the last also on the ports 992, 2082, 8443 and 18443. A content security policy has to allow these, and a privacy page has to name them.

## Signing in on one machine, with a stand-in for Clerk

Without Clerk the page shows everything up to signing in, and no further. A stand-in on 127.0.0.1 would need:

- **HTTPS with a certificate the browser trusts.** The page takes Clerk's and the service's addresses only as `https://`.
- A publishable key that names it: `pk_test_` and the base64 of `127.0.0.1:<port>$`.
- `GET /npm/@clerk/clerk-js@<major>/dist/clerk.browser.js`, and the same for `@clerk/ui` (`ui.browser.js`): the page loads Clerk's code from the address in the key. Either Clerk's real code with its Frontend API answered behind it, or a small script of the same shape.
- What the app uses of it: a signed-in session with `getToken({ template })`, the user, the user button (the account menu), `openSignIn`, `signOut`, and `openUserProfile` with the custom page the app hands it (that is where machines are removed).
- For `talia connect`: `/oauth/authorize`, which sends the browser back to `http://127.0.0.1:<port>/callback`, and the token endpoint that the command calls.
