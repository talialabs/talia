# The account service

Talia Connect's account service is T3's own (`infra/relay` of T3 Code, MIT), with fourteen small patches
on top of the commit in `scripts/upstream-pin.sh`. Its source is not in this repository: `copy` makes
a private copy of it and puts the patches on it, and everything else here works in that copy.

| | |
| --- | --- |
| `local` | the service on this machine, for tests |
| `round` | plays sign in (command line, page, desktop app), link, list, connect, unlink against it |
| `test` | T3's own tests on the patched copy, ours, a rehearsed deployment, and the round |
| `deploy` | puts it up at Cloudflare, with the tables of its database, or changes it |
| `small` | reads a plan: does nothing change but the service's program and its settings? Then nobody is asked |
| `guard` | asks GitHub whether the two environments of `connect.yml` are protected |
| `copy` | the private copy: makes it, tries the patches (`--check`), removes it (`--remove`) |
| `push-key` | makes the key that signs notices to phones, without showing it |
| `patches/` | what is different from T3's, each with its reason at the top |
| `src/` | our own programs, which run inside the copy |

`.github/workflows/connect-tests.yml` runs `test` when something here or the pin changes, and
`connect.yml` runs `deploy`, by hand.


## What is different from T3's

1. **The database** is any Postgres, given by its address (`DATABASE_URL`): now one in Supabase's free
   plan, in Frankfurt, with the Worker beside it and at most 5 connections. T3 orders a `PS_640` with two
   replicas at PlanetScale. `src/tables.ts` brings the tables up to date, with T3's own steps
   and one of ours (13).
2. **Taken out**: Axiom, AWS, the phone app's telemetry, the email about a deleted account. Switched
   off by settings: push for Apple and Android, T3 Chat. The deployment's state is sealed with a
   passphrase (AES-256-GCM, alchemy's own) and not with a key at AWS.
3. **The running service's Cloudflare token** is made by a person, so that the deployment's token
   need not be allowed to make tokens.
4. **The DNS zone is only looked up.** T3's way would create a zone that is missing, and set some
   settings of an existing one back.
5. **Names**: what is made at Cloudflare begins with `talia-connect` or
   `TaliaConnect`, and the page that describes the API is gone.
6. **A limit for all accounts together**, `RELAY_MAX_TUNNELS`, never above 900. More tunnels are never
   bought: nothing here can. Unlike at T3, a machine counts until its tunnel *and* its DNS record are gone, so also
   while it is off: whoever has all the machines of patch 12 linked has to unlink one before the next. A linked machine is never refused when it comes back.
7. **A switch that ends the service**, `CONNECT_CLOSED`.
8. **Unlinking ends a machine at once**, also a connected one and from another place. T3 leaves its
   tunnel there and answers with an error. What Cloudflare refuses at that moment, or is still making for
   a link that was just begun, is removed by a timer up to 20 minutes later. Until then the machine is gone
   from the list and still holds its place: wait 20 minutes, or link the same machine again, which works
   at once, though for a minute or two some of Cloudflare's servers may still answer 530 at its address.
9. **Only our page may use a visitor's sign-in**: a session token from Clerk is taken only when it was made
   for the page in `CONNECT_PAGE_ORIGIN`. A phone app that signs in with Clerk's own library would be
   refused; there is none yet. The command line and the desktop app have another kind, OAuth tokens. Those are
   taken only from their own two applications, and are **not checked for the page**: they do not say
   on which page a person allowed them (step 3 below, "Allowed subdomains").
10. **The desktop app has a sign-in of its own**, `CLERK_APP_OAUTH_CLIENT_ID`. T3's app has Clerk's library in it
   and so a session like the page's; ours signs in with OAuth in the browser. What each sign-in may do:

   | sign-in | list, link, unlink (`/v1/client/…`, `/v1/environments`) | become a token that opens machines (`/v1/client/dpop-token`) |
   | --- | --- | --- |
   | a page's session | yes | yes |
   | the desktop app | yes | yes |
   | the command line | yes | **no**: it lies on a server, where agents read files, and must not open the account's other machines |
   | any other application of the same Clerk | no | no |

   Clerk's library checks of a signed OAuth token that it is an access token (`at+jwt`: an id token or a session is
   none), the signature with our instance's keys, and the times. It checks neither the application nor the issuer; the
   patch checks the application of both, and the issuer of the app's token only. An opaque token is looked up at
   Clerk, and one that Clerk calls revoked or expired is refused, for both; the library would take it. A deleted account
   whose signed token still brings something in within two days is cleaned up again. With the same id for both
   applications, or none for the app, the app cannot sign in.

11. **A signature for notices on phones**, and nothing of the notices themselves. A page on a phone gets its
   notices from Apple, Google, Mozilla or Microsoft, who want each sender to sign with one key (VAPID, RFC 8292).
   The key is here, as a phone's push address belongs to exactly one. A linked machine asks for a token with
   `POST /v1/environments/<id>/web-push-signature`, encrypts the text itself and sends it itself: **titles and
   push addresses never come here.** What the service sees is which push service a machine wants to send to, and when it
   asked (some times a day, not at each notice). The routes, and what a machine may do with a token, are in
   `docs/design/as-built/talia-connect.md`, "Notices on the phone".
   - Only for the origins in `src/webPush/pushServices.ts` of the patch, a closed list with its sources.
   - Good for 12 hours at most. All that ask within the same hour get the same token.
   - Only with the machine's own credential, and 10 times a minute, counted by the machine's key.
   - Without `CONNECT_PUSH_KEY` the answer is 503 "This Talia Connect has no key for phone notices", and everything
     else works. So this can be deployed before the key is there and before any machine asks.

   T3's own push, which sends the titles through its service, stays off.

12. **An account may have 5 machines.** T3 gives 3: this is our own decision, so keep it when the pin moves. The
   refusal and `GET /v1/client/t3chat-link` both say the number (`maxTunnels`, `maxTunnelsOverride`), and a page, an app and a
   server show what is said there. None of them counts by itself before it asks for a link, so an older one links the
   fourth and the fifth too. A row in `relay_managed_tunnel_limits` still gives one account another number.
13. **The app of a lost computer can be signed out from another device.** Clerk lists the app's sign-in nowhere and it has no end,
   so the service ends the app's *key*, in a table of our own, `relay_app_sign_ins`: thumbprint, name and system of the
   computer, first and last use. No token is in it, and of a code only the hash.

   | `/v1/client/app-sign-ins` | the page | the app | the command line |
   | --- | --- | --- | --- |
   | `GET`: the computers | yes | yes | no |
   | `POST {key}`: a code that confirms one key, for ten minutes and one use | yes | no | no |
   | `DELETE …/<key>`: sign it out, for good | yes | no | no |

   - A key that was signed out gets no token for machines, and one that it has is refused from the next request on.
   - After its first "Sign out" an account takes only keys that have shown a code (`app_code` at `/v1/client/dpop-token`), so a
     copy of the app's sign-in with a new key brings nothing. Where the app's sign-in alone was enough (list, link, unlink), its key's proof
     (`DPoP`) has to be beside it. **Apps that signed in without a code are out then too**, until they are updated and sign in again.
   - Until then nothing changes, for older apps either. They are in the list without a name.
   - The refusal is the 401 of before with `appSignIn`: `ended` or `unconfirmed`.
   - Machines hear nothing of it from here: what the app has there is ended there.
   - "Sign out" also takes back the account's approvals of machines that have not come yet (`talia connect --for`), as the lost app may have
     given one, and they last for 7 days. A machine of the person's own has to ask again. One that was linked before stays: look at the list.
   - An approval by the app that is under way at that moment is asked again in the transaction that writes it, and one lock for each account keeps
     the two apart: either it finds the app signed out, or "Sign out" finds the approval. **A link that the lost app had begun may still be
     finished some seconds after the press**, as its tunnel is made in between: look at the list once more after a minute. What else can be
     under way takes something away and gives nothing: an unlink, a tunnel that is released, a "no" to a machine. A way to a machine that
     was just being opened gives what it gave before: a session there for up to an hour, ended there.
   - A **browser** on the lost computer is a sign-in of its own, which ends in Clerk's list. End it first. Afterwards its page gets no new
     token after about a minute, but a token for machines that it has already is good for up to 30 minutes.
   - An account has room for 50 apps that signed in without a code. So whoever has a copied token can, before anybody presses "Sign out", keep
     a further app of an older version out. An app that shows a code gets in all the same.

14. **A name that public DNS lost is made again.** A machine that sees its name missing says so (`dnsMissing`) when it
   asks for its tunnel; without this patch the service answers from its records and the name stays missing. It is T3's
   own change from after the pinned commit: drop the patch when the pin has it.

`src/inspect.ts` compares the order with what was agreed on before each deployment, and refuses any
other kind or number of things. `src/rehearsal.ts` runs a whole deployment against made-up
answers and looks at what is really sent.

### Where it still says "t3"

On the wire, because T3's unmodified page and server must understand it, and no person sees it:
`t3-env:<id>` (issuer and audience of a machine's proofs), the token types `t3-link-challenge+jwt` and
`t3-relay-dpop-access+jwt`, the addresses `/api/t3-connect/…` of a machine, the client's name `t3-web`,
the headers `x-t3-relay-…` and `x-t3-hook-outcome`, the beginning `t3env_` of a machine's key, the
field `t3MintCredential`, and `/v1/client/t3chat-link…`, which answer that there is no such thing (and the first one
how many machines the account may have, patch 12).

Inside, where only a maintainer sees it: the names of T3's modules, the default name of a machine
without one in the database, and the files that are no longer used
(`observability.ts`, `monitoring.ts`, push).

## Running it here

    connect/service/local            # or with --tls; see connect/service/local --help

starts the real service with a database in memory, and stand-ins for Clerk and Cloudflare, on
127.0.0.1 only. When it is ready it prints one line of JSON:

| field | what it is |
| --- | --- |
| `relayUrl` | the service: what a machine and the page call, and the issuer in every token |
| `clerk.frontendUrl` | the stand-in for Clerk: `/oauth/authorize`, `/oauth/token`, `/oauth/token/revoke`, `/oauth/device_authorization`, `/oauth/device` (the page for the code), `/oauth/userinfo`, `/connect` (what the hosted page does, also with `client=app`), and `POST /v1/client/sessions/sess_<user>/tokens/<template>` |
| `clerk.publishableKey`, `clientId`, `jwtTemplate`, `jwtAudience`, `redirectUris` | the public settings; `clientId` and `redirectUris` are the command line's |
| `clerk.app` | the desktop app's `clientId` and `redirectUris` (ports 34338, 34339, 34340); it has no device code |
| `clerk.user` | the person who is signed in there; `?as=<user id>` on `/oauth/authorize` signs in another, `?deny` says no |
| `edgeUrl` | the stand-in for Cloudflare's edge: send a request here with a machine's public name in the `Host` header (WebSockets, too), and it arrives at the machine |
| `domain` | machines are called `local-<16 hex digits>.<domain>` |
| `controlUrl` | what a test needs and no real service offers, below |
| `caFile` | with `--tls`: the certificate to trust (`NODE_EXTRA_CA_CERTS`) |
| `pageOrigin` | with `--page-origin URL`: the one page whose sign-ins are taken, as in the real one. Otherwise `null`, and every page's are |

The control address takes and gives JSON: `GET /state` (tunnels, DNS records, every call to
Cloudflare, users), `POST /users {id?, email?, name?}`,
`POST /session-token {user?, audience?, seconds?, origin?}` (what a page has whose visitor is signed in),
`POST /oauth-token {user?, clientId?, opaque?, ended?, issuer?, type?}` (what the command line has, or with another
`clientId` the app or somebody else's application; signed as Clerk's are, or `opaque`, which the service asks Clerk about,
and which can be `ended`: `revoked` or `expired`; `issuer` and `type`, the kind in its header, make one that Clerk never makes),
`POST /device {userCode, approve}`, `POST /sign-out {user?}` (a signed token stays good at the service, as with Clerk), `POST /delete-user {user?}`,
`POST /connector {token, connected}` (a connector with this tunnel token came or went; the answer has
the tunnel's rules), `POST /timers` (run the service's timers now), and
`POST /switches {closed?, maximumTunnels?}`.

It signs for phone notices with a key that it makes up at each start.

`connect/service/round` plays a whole round against it.

T3's own programs want https and a certificate they trust: `--tls`, and `NODE_EXTRA_CA_CERTS` set to
`caFile`.

Different from the real one: all timers run every minute, and when they are asked to (`/timers`);
Cloudflare's queue is not there (the timers do its work), and nothing is sent to phones.

## Putting it up

**Done on 25 December 2026**, in this order, with a development instance of Clerk. "To be confirmed" marks what
only a production instance shows.

It costs 5 dollars a month, for [Workers Paid](https://developers.cloudflare.com/workers/platform/pricing/),
and nothing more in an account that has that plan already. **Workers Paid has no ceiling by itself**: much use
costs more (step 1 says how to set one).
The free Workers plan allows 10 ms of computing for a request, which checking signatures can exceed.
Clerk's free plan is enough.

Do it in this order. Values go straight into GitHub's page (step 5) or a password manager, and
never into a file of this repository.

### 1. Cloudflare

The zone (`talialabs.dev`) must be active in the account. Look at **DNS > Records** first: `relay` and
names that begin with `prod-` must be free, since the service makes those.

- **Workers & Pages**: choose the plan Workers Paid, and a workers.dev subdomain if the account has
  none (the deployment's state is kept in a Worker there).
- Note the **account id** (32 hex digits).
- Set a [Workers spending limit](https://developers.cloudflare.com/workers/platform/spend-management/), if
  the account has no other Worker that must go on: above it Cloudflare stops *every* Worker of the account.
  **Durable Objects have a limit of their own**, and the service keeps held webhooks in one: set both. Queues have none.
  Neither is an exact maximum of the bill.
- Enter an **abuse contact** that somebody reads every day (**Manage Account > Configurations > Abuse report contact email
  address**). Without one, reports go to a super administrator. Cloudflare wants
  [an answer within 24 hours](https://developers.cloudflare.com/fundamentals/reference/report-abuse/abuse-report-obligations/),
  and may otherwise suspend the account.
- Make two tokens under **Manage account > Account API tokens**, "Custom token":

| token | permissions | for |
| --- | --- | --- |
| `CLOUDFLARE_API_TOKEN` | account: Workers Scripts Edit, Queues Edit, Hyperdrive Edit, Secrets Store Edit; zone, only that of the service and that of the machines: Zone Read | the deployment |
| `RELAY_CLOUDFLARE_API_TOKEN` | account: Cloudflare Tunnel Edit; zone, only that of the machines: DNS Edit | the running service |

  **Workers Scripts Edit covers every Worker of the account**, not only this one, and so do the others
  of the first token: whoever gets it can change or delete whatever else runs there. An account of its own
  for this service avoids that.

  These rights were enough for the first deployment and for linking, repairing and unlinking machines. Cloudflare cannot limit DNS Edit to some records of a zone: the
  second token could change the website's. The code only touches records that it made itself, but whoever
  gets this token could do more. With a separate domain for the machines the token gets only that zone.

**How many machines fit.** Each machine needs one DNS record, and
[a free zone holds 200](https://developers.cloudflare.com/dns/manage-dns-records/) if it was made since
September 2024 (1,000 if older; Pro 3,500). So `RELAY_MAX_TUNNELS` is 150 when it is not set. Raise it
only up to what is free in the zone. [An account has 1,000 tunnels](https://developers.cloudflare.com/cloudflare-one/account-limits/).

### 2. The database

Any Postgres will do that the internet can reach over TLS. We take [Supabase's free plan](https://supabase.com/pricing):
500 MB, no card, and it does not sleep as long as it is used, which the service's timers do every minute (a
free project is paused after a week without use). **It makes no backups.** What would be lost is who has linked
which machine: everybody links theirs again, and the tunnels that are left are deleted by hand (below, "Ending
it"). Neon's and Prisma's free plans are too small for a timer that asks every minute.

1. Make an organization on the free plan, and in it a project `talia-connect`, region **Central EU
   (Frankfurt)**: the Worker runs next to it. Let the database password be made up, of letters and digits only.
2. Leave the **Data API** off when the project is made, or switch it off later (Integrations > Data API). It
   would serve the tables over HTTP to whoever has the project's public key; nothing here needs it. `tables.ts` also takes the
   rights on our tables from the users it works with.
3. **Connect > Session pooler**: its address, with the password in it, is `DATABASE_URL`:
   `postgresql://postgres.<project>:<password>@aws-<n>-eu-central-1.pooler.supabase.com:5432/postgres`. Not the
   direct one, which has no IPv4 address in the free plan, so GitHub's machines cannot reach it. And not the
   transaction pooler (6543): it forgets the prepared statements that Hyperdrive uses. `deploy` refuses that one.
   For some minutes after the project is made the pooler answers "tenant not found".
   Cloudflare [advises the direct one](https://developers.cloudflare.com/hyperdrive/examples/connect-to-postgres/postgres-database-providers/supabase/)
   for Hyperdrive, as it pools by itself; two pools in a row should only cost a little time.

The pooler gives out 15 connections, and Hyperdrive takes at most 5 of them: when its settings change, its old ones
stay open for up to 10 minutes beside the new ones, and `tables.ts` needs one too. For many more people, raise both
(at Supabase: Database > Settings).

The service gets the owner's user of this database, which holds nothing else. `tables.ts` checks the server's
certificate; Hyperdrive encrypts without checking it, as it does for T3 (checking needs Supabase's authority
uploaded at Cloudflare).

To move to another Postgres: close the service (below), copy the data with `pg_dump -n public -n drizzle` (the second holds which
steps the tables have taken) and `pg_restore`, change
`DATABASE_URL`, run `deploy-large`.

### 3. Clerk

1. Make an application (it begins as a development instance). Sign-in by email code needs nothing else;
   sign-in with Google or GitHub needs an app of our own there for production.
2. **Production instance**, with `talialabs.dev` as its domain. **Unlink every machine before the service goes over to
   another instance**: people get new ids there, so a machine that is still linked stays with the old account. Its tunnel
   goes on, it holds its place, and nobody can take it out on the page any more. Clerk lists some DNS records: enter them
   at Cloudflare by hand, each as **DNS only** (grey cloud). They are not the service's, and it does not
   touch them.
3. **Domains > Allowed subdomains** (a production instance has it, a development instance does not): switch on "Enable allowed subdomains" and enter **only the page's
   name** (`app.talialabs.dev`). It is off at first, and then Clerk answers a page on any name below the
   domain, also one that a linked machine serves (`prod-….talialabs.dev`), with the session of whoever
   visits it. **It has to be on before anybody else than the owner signs in.** The service itself refuses a
   session token that such a page gets (`CONNECT_PAGE_ORIGIN`). But the page could also approve a device
   sign-in in the visitor's name, and against that this switch is the ONLY protection: the service cannot
   tell the token that comes of it from the command line's own.
   ([Clerk's page about it](https://clerk.com/docs/guides/dashboard/dns-domains/subdomain-allowlist).)
   To be confirmed: whether it also shuts out Clerk's own sign-in pages (`accounts.talialabs.dev`), which
   Clerk does not say. So sign in with the command line after switching it on, once in a browser and once with
   a device code; if that fails, enter `accounts.talialabs.dev` as well.
4. **Access mode**: "Invite-only" is free, and right for the beginning (it was called "Restrictions" and "Restricted"). An
   allowlist needs a paid plan in production.
5. **JWT templates > New**: name `talia-connect`, claims `{ "aud": "talia-connect" }`. The audience is
   `CLERK_JWT_AUDIENCE`. Leave the rest as it is.
6. **OAuth applications > New**: public (PKCE, no secret), redirect address
   `http://127.0.0.1:34338/callback`, scopes `openid profile email offline_access`. Switch on **Device
   authorization grant**, for machines without a browser (through Clerk's API it is
   `device_authorization_grant_enabled` of the application). T3's documentation says that Clerk has to be asked
   to allow it for an account; a new account of ours had it at once. Its client id is `CLERK_CLI_OAUTH_CLIENT_ID`.
7. **OAuth applications > New**, a second one, for the desktop app ("Talia app"): public, PKCE, the same scopes, and
   three redirect addresses, as the first port may be in use: `http://127.0.0.1:34338/callback`,
   `http://127.0.0.1:34339/callback` and `http://127.0.0.1:34340/callback`. Its client id is `CLERK_APP_OAUTH_CLIENT_ID`.
   - **Why two**: the service tells the sign-ins apart by the application alone, and gives the app's more (patch 10
     above). `deploy` refuses the same id in both.
   - **Leave its Device authorization grant off.** With it anybody can start a sign-in of "Talia app", talk somebody
     into typing the code, and is then in all of that person's machines. With the command line's such a
     person can look at the list of machines and change it, but open none. The app always has a browser on the same computer.
   - **Leave the consent screen of both on.** It is the only thing between the account's machines and any other
     program on the person's computer. Such a program can listen on one of the three ports and open the sign-in in the
     name of "Talia app"; if the person then presses "Allow" at Clerk, it has what the app would have. The same goes for a
     program **on a server** whose port is forwarded to that computer (`ssh -L`, or an editor that forwards ports by
     itself). Clerk asks each time, also right after an earlier yes (tried on 26 December 2026), so nothing is given away
     without a press. Our page says "Only go on if you have just pressed “Sign in” in the Talia app", but such a program
     can open Clerk's address directly, past our page. So the rule for a person is: a question for "Talia app" that comes by itself
     is answered with "Deny".

   **Make no third one**, and **leave Dynamic client registration off**: it lets anybody register an application.
   The service takes no token of another one, but its sign-in page would carry our name.
8. **Webhooks > Add endpoint**: `https://relay.talialabs.dev/v1/webhooks/clerk`, only the event
   `user.deleted`. Its signing secret is `CLERK_WEBHOOK_SIGNING_SECRET`. The address answers only after
   the deployment.
9. **API keys**: the publishable key (`pk_live_…`) and the secret key (`sk_live_…`), both of the same
   instance. For a first trial the development instance will do (`pk_test_…`, `sk_test_…`); `deploy` then
   says so each time.

What a **development instance** does differently:

- **Anybody can sign up**, up to 100 people, and in its test mode everybody knows the code of an address with
  `+clerk_test` in it (424242). So as soon as the owner has signed in once, close it: "Invite-only" (step 4), and
  test mode off. Through the API: the owner's address with `POST /allowlist_identifiers`, then
  `PATCH /beta_features/instance_settings` with `{"restricted_to_allowlist": true, "test_mode": false}`.
- `talia connect` with a browser asks for the sign-in twice, once in our page and once on Clerk's own
  (`….accounts.dev`): a development instance hands a sign-in from page to page in the address, not in a
  cookie, and the page, which is T3's, does not pass it on. With a device code it asks once.
- Its sign-in window says "Development mode".

What Clerk's tokens looked like: the page's carry `aud` `talia-connect` and the page's address as `azp`, and
last a minute. The command line's are signed too (`at+jwt`, with the application as `client_id`) and last a
day; the app's are made with the same settings of the instance. The service checks all of them by their signature
without asking Clerk.

**What signing out ends.**

| | ended | not ended |
| --- | --- | --- |
| the desktop app | its renewing token, at Clerk (`/oauth/token/revoke`), and all that came from it: no new access token after that, and Clerk itself takes the old ones no more | the access token it had, if somebody copied it: up to a day. A token for machines that was made from it: up to 30 minutes, and only with the app's key. What a machine itself gave the app is ended there ("Revoke") |
| `talia connect logout` | the machine's place in the account | anything at Clerk (as at T3): a copied access token is good for up to a day, a copied renewing token until it is used or revoked |

So whoever copies the app's access token gets into the account's machines until its day is over, unless the person has
signed a computer out from elsewhere (patch 13): then a copy without the app's key brings nothing. The same goes for **a
person who is locked or deleted at Clerk**: their app's token works for up to a day more, a page's session for a minute, and a token for machines made from either for up to 30 minutes.
(The machines of a deleted account are removed, and removed again if the token links one.) A renewing token that was used
once is taken a second time for some seconds, so that a lost answer does not sign anybody out.

**In an emergency, end every token of the app at once**: set the variable `CLERK_APP_OAUTH_CLIENT_ID` to `none` (GitHub
takes no empty one) and run `deploy`. From then on the service takes no token of the app; tokens for machines that were
made before end within 30 minutes. Pages and the command line go on. **This closes the service, not the machines**: whoever
came to a machine with the copied token has a session there, which goes through the tunnel and not through the service. It
lasts up to an hour, and with it one can open a terminal and make a pairing link that lasts for weeks. So on each
machine of the account: "Revoke" every client, link and Talia Connect device you do not know, and treat the machine as one
where a stranger had a terminal. Look also for a machine in the account that you did not link.

To let the app in again, better make a new application at Clerk (step 3), delete the old one, and give the new id to the service, the page and the app: with the old id, whatever was
copied is good again until its day is over, and a copied renewing token for as long as nobody revokes it.

To have Clerk asked each time, switch off "JWT access tokens" for OAuth (`oauth_jwt_access_tokens`): the
service takes those tokens too (`round` plays it), but with the real Clerk that was not tried.

### 4. The passphrase

`ALCHEMY_STATE_PASSPHRASE`: at least 24 characters, for example `openssl rand -base64 32`. Keep it in a
password manager. Without it the secrets in the deployment's state cannot be read any more.

### The key for phone notices

`CONNECT_PUSH_KEY`, a secret of the environment `connect` (step 5, which comes first). It is made and stored in one go, so that
nobody sees it and no file has it:

    connect/service/push-key --store talialabs/talia

`gh`, which has to be signed in, encrypts it before it leaves the computer, and GitHub never shows it again. If the key could not
be made, the one before stays. **Nobody keeps a copy.** Then
run `check` of `connect.yml`: it names the *public* key, which anybody may know, or says what is wrong. `deploy` puts it into the Worker.

- **If it is lost or got out**: the same command again, and `deploy`. Until a phone has subscribed anew it gets no
  notices: Apple, Google and the others refuse the new key for an address of the old one. The page does that by
  itself the next time it is opened on that phone; nobody has to press anything. Tokens of the old key end within 12 hours.
- **What somebody with the key can do**: nothing alone. A notice needs the phone's push address and its keys as well, and those are
  only on the phone and its machines. They could name themselves as us to a push service, and get the key blocked.
- **To switch phone notices off for everybody**: give the secret the value `none` (or delete it) and run `deploy`, which says
  that they are off. Machines can go on for up to 12 hours with what they have. Any other value that is no key ends `deploy`.
  The word takes the key's place at GitHub, so switching them on again needs a new key, as if it were lost:

      printf none | gh secret set CONNECT_PUSH_KEY --env connect --repo talialabs/talia

### 5. GitHub

**Before the first run of `connect.yml`**, because a run that names an environment which is not there makes
one without any protection. (The workflow looks at that first, with `guard`, and ends if something is
missing.) **Settings > Environments > New environment**, twice, both with **Deployment branches**: "Selected branches",
only `main`, and "Allow administrators to bypass" off:

- `connect`, which has the secrets. No required reviewers.
- `connect-approve`, which has nothing in it. **Required reviewers**: the owner. "Prevent self-review" stays off, or the
  owner cannot allow a run that they started.

The owner does not want to press a button for each update. So `check`, `plan` and `deploy` run without one, and `deploy`
reads its own plan first (`small`): it goes on when nothing changes but the service's program, with the limits on how often something may be asked,
and its settings, which are the variables and secrets below. A change of the service's address, of the machines' zone, of the way to the
database, anything that would be made or taken away, or a step for the tables: then it changes nothing and ends
red. Then read the plan, and start `deploy-large`, which waits for the owner, as `prepare` does. The plan names a setting with another value nowhere.

This stops pull requests and branches, and a deployment that takes away more than somebody thought. It does **not** stop whoever may put
something on `main`, a person or a program that works with their token: the program that is on `main` goes online, and a workflow
there can reach the secrets below. Until 26 December 2026 the owner had to allow each run. That did not stop such a token either,
as it can allow a run through GitHub's API, but one saw the question. The owner accepts that. To have it back: "Required reviewers" for `connect`; nothing else has to change.

The **secrets** of `connect`: `CLOUDFLARE_API_TOKEN`, `RELAY_CLOUDFLARE_API_TOKEN`, `DATABASE_URL`,
`ALCHEMY_STATE_PASSPHRASE`, `CLERK_SECRET_KEY`, `CLERK_WEBHOOK_SIGNING_SECRET`,
`CONNECT_PUSH_KEY` (may be missing or `none`, then phones get no notices),
and one that opens nothing but would otherwise stand in the public log of a run: `CLOUDFLARE_ACCOUNT_ID`
(step 1).

Its **variables** (not secret):

| variable | |
| --- | --- |
| `CLERK_PUBLISHABLE_KEY` | `pk_live_…` |
| `CLERK_JWT_AUDIENCE` | `talia-connect` |
| `CLERK_CLI_OAUTH_CLIENT_ID` | the client id of the command line's OAuth application (step 3) |
| `CLERK_APP_OAUTH_CLIENT_ID` | the client id of the desktop app's, another one (step 3). `none` deploys without it, on purpose: then nobody gets in with the app |
| `RELAY_API_ZONE_NAME` | `talialabs.dev` |
| `RELAY_DOMAIN` | may be left out: `relay.` and the zone |
| `RELAY_TUNNEL_ZONE_NAME` | the zone of the machines' names: `taliahost.org`, a registered domain of its own; why, see "Before anybody else may sign up" |
| `CONNECT_PAGE_ORIGIN` | the page that people sign in to, `https://app.talialabs.dev`, without a `/` at the end |
| `CONNECT_CLOSED` | `false`; `true` ends the service |
| `RELAY_MAX_TUNNELS` | may be left out: 150 |

`deploy` ends when any other is missing, secrets too, but for `CONNECT_PUSH_KEY`. As long as the machines' names lie under the page's domain it
prints a warning each time.

The machines are called `prod-<hex digits>.<zone>` and the service `relay.<zone>`. Both are directly below the
zone, because the free certificate covers no deeper name; `deploy` refuses another one.

### 6. The first deployment

**Actions > Connect > Run workflow**, on `main`, three times. The first and the last wait for the owner ("Review
deployments", which appears after some minutes of rehearsal):

1. `prepare`: makes the Worker `talia-connect-state`, where the state is kept. Only this once.
2. `plan`: read it. It changes nothing, and ends if `prepare` never ran. It must want to create a Worker,
   its queues and one Hyperdrive, and must not name a zone, a DNS record or a token. The last line says which
   steps the tables need: at first all of them.
3. `deploy-large`: ends when `https://relay.<zone>/health` answers.

Each begins with what `check` does alone: are the settings there and right?

**If a `deploy-large` run was interrupted**, start `plan`, read it, and then start a new `deploy-large` run ("Re-run" is refused):
the tables take their missing steps all or none, and the rest goes on from what the state says was done. (By reading the code; not tried.)

**Later**, after a change on `main`: `deploy`, alone.

Cloudflare took about an hour until it ran the timers of a new Worker (seen on 25 December 2026). Until then
nothing is cleaned up: the data of a deleted account, the tunnels of machines that are gone.

The same by hand, with the settings in the environment: `connect/service/deploy check`, and so on.

### 7. What the programs have to know

None of this is secret: `CLERK_PUBLISHABLE_KEY`, the name of the JWT template (`talia-connect`),
`CLERK_CLI_OAUTH_CLIENT_ID` (the page and the app also `CLERK_APP_OAUTH_CLIENT_ID`), and `https://relay.<zone>`. T3 builds them in as `T3CODE_CLERK_PUBLISHABLE_KEY`,
`T3CODE_CLERK_JWT_TEMPLATE`, `T3CODE_CLERK_CLI_OAUTH_CLIENT_ID` and `T3CODE_RELAY_URL`.

## Before anybody else may sign up

What is above is enough while every linked machine is the owner's own and sign-up is closed. Before that
changes:

1. **A separate registered domain for the machines**, as Cloudflare zone of the same account, in
   `RELAY_TUNNEL_ZONE_NAME`. A machine serves whatever its owner likes, and a browser counts all names below
   one registered domain as one site: a page of a stranger's machine could use what the browser keeps
   for our page and for Clerk. `CONNECT_PAGE_ORIGIN` and Clerk's allowed subdomains stop the ways that we
   know, a separate domain all of them. A subdomain (`machines.talialabs.dev`) does **not** help. That domain is
   `taliahost.org` now. For the change to it, or to another one:
   - Unlink every machine first, then change the variable and run `deploy-large`, then link them again.
     Otherwise they keep names that no longer work, and their DNS records stay in the old zone.
   - `RELAY_CLOUDFLARE_API_TOKEN` needs DNS Edit for the new zone and no longer for the old one, and
     `CLOUDFLARE_API_TOKEN` Zone Read for both. The new zone needs nothing else in it.
2. **A rate-limiting rule** in the zone of the service (**Security > Security rules > Create rule > Rate limiting rules**).
   The free plan has [one rule](https://developers.cloudflare.com/waf/rate-limiting-rules/), which goes **by path and not by host
   name**, counts each address over 10 seconds and blocks for 10: URI path starts with `/v1/`, and not with `/v1/hooks/` or
   `/v1/webhooks/`; 100 requests; Block. It is for the whole zone, where nothing else uses `/v1/`. Webhooks are left out, as
   GitHub and others send those for many people from few addresses, and the service has limits of its own for them.
   The rule is set, and was tried on 26 December 2026: of 160 quick requests to `/v1/` from one address, 46 were answered
   429, and after about ten seconds the address was free again. Without the rule
   anybody can make the Worker and the database work, and Workers Paid charges for it.
3. **The spending limits** (step 1), the one for Workers and the one for Durable Objects, if they are not set yet.
4. **How many machines fit**: `RELAY_MAX_TUNNELS` against the DNS records of the new zone (step 1). An
   account has 5 places and holds them also while its machines are off, so 150 are 30 accounts that use
   all of theirs.
5. **The tokens and the approval** (steps 1 and 5): other people's machines then depend on them. It stays as it is all the same,
   which the owner decided for good on 26 December 2026: an update in which only the program or its settings change goes online
   without a press, and a larger one waits for a press through `connect-approve`. An
   account at Cloudflare for this service alone keeps the owner's other Workers out of it.
6. **A privacy policy and terms**, linked from Clerk's sign-in, and an address where somebody answers, also to reports
   of abuse (step 1).
7. Last, **Clerk's access mode** (step 3): no longer "Invite-only".

## Ending it, or making it smaller

Set the variable `CONNECT_CLOSED` to `true` and run `deploy`. From then on nobody can sign in a page, link
a machine or connect to one, and the answer (503) says that Talia Connect is closed. Looking at one's
machines, unlinking and deleting an account still work, and the clean-up goes on.

- **Quicker**: the Worker's setting of that name in Cloudflare's dashboard, set to `true`. **Set the
  variable at GitHub as well**, right away: the next `deploy`, whatever it is for, writes the variable's
  value, and `false` there would open the service again. (By reading the code; not tried.)
- **What it does not cut**: a tunnel that is open stays open, and a page that is connected goes on, until
  the machine goes offline. To end those at once, delete the tunnels at Cloudflare
  (**Zero Trust > Networks > Tunnels**, those called `talia-connect-…`).
- T3's page shows our text only when a machine is linked. At its other buttons it says "unexpected HTTP
  503".

`deploy` has no way to take everything down. By hand, in this order, each thing that this made:

1. Close it, as above.
2. **Cloudflare**: the tunnels `talia-connect-…` and their DNS records `prod-…`; the Worker's custom domain
   `relay.<zone>`, then the Worker, its six queues and the Hyperdrive (their names begin with
   `taliaconnect-`); the Worker `talia-connect-state`, and in the **Secrets Store** its two secrets,
   `AlchemyStateStoreToken_talia_connect_state` and `AlchemyStateStoreEncryptionKey_talia_connect_state`,
   and the store itself (`default_secrets_store`) if `prepare` made it, that is if nothing else is in it;
   the rate-limiting rule and the spending limit.
3. **Supabase**: the project `talia-connect`, with everybody's accounts and links, and the organization if it
   was made for this.
4. **Clerk**: the webhook, the two OAuth applications and the JWT template, or the whole application, and with it
   the accounts. Then Clerk's DNS records in the zone.
5. **The tokens** at Cloudflare, both. Then the domain of the machines, if there is a separate one.
6. **GitHub**: the environments `connect`, with its secrets and variables, and `connect-approve`.
7. **What costs**: go back to Workers Free, if no other Worker needs Paid. It does not end by itself.

A lower `RELAY_MAX_TUNNELS` takes nobody's machine away, it only refuses new ones.

**When one person's computer got lost**: they sign its app out themselves (patch 13), and end its browser in Clerk's list first.

**When tokens of the app got out**, or nobody knows whose: the emergency step under "What signing out ends"
(step 3).

**To go back to the version before**: revert its pull request on `main` and run `connect.yml` again; a run takes nothing but
`main`. **Not past patch 13, once anybody has signed a computer out**: the program from before does not read that table, so every
computer that was signed out is in again, and nobody is told; `deploy` does this without asking a person. If it has to be, set
`CLERK_APP_OAUTH_CLIENT_ID` to `none` first, and leave it so until patch 13 is back: as long as it is `none`, **nobody gets in with the
desktop app**. The rows stay in the table, and count again then. The program from before knows nothing of them when it deletes an account, so
those of accounts that are deleted meanwhile stay too, and have to be deleted by hand: `delete from relay_app_sign_ins where user_id = …`.

**When a machine was taken over** (or its disk copied): it has the push addresses of the phones that get notices from
it, and with a signature, which is good for up to 12 hours, it can go on calling them. Any linked machine's signature fits, as all share one key.
So, besides what the machine itself needs: take it out of the account, and then open the page once on each of those phones. The page then sees
that a machine is gone and takes a new push address, and the old one is dead. (The page's part is not built yet:
`docs/design/as-built/talia-connect.md`, "Notices on the phone".)

**When a phone is lost**: end its session at Clerk first, then press "Revoke" for the phone on **each**
machine. The machines do not hear of what ends at Clerk, and would go on sending titles to the phone, for 14 days
after it was last connected at the most. In the other order the phone can come back in between, unless new devices have to be approved.

**When a token of the deployment got out**: delete it where it was made (the database: reset its password), make a new one, put it
into the environment, run `deploy`; for the database's password `deploy-large`, as `deploy` does not touch the way to the database.

## When the pin moves

The step for our own table (`…_app_sign_ins`, patch 13) keeps its name for ever: the database knows by it that it was taken.
A later step of T3's is taken after it all the same, as each is looked up by name.

`connect/service/copy --check` tries every patch on the new commit, and says which one does not fit; so
does `connect-tests.yml` in the pull request that moves the pin. Nothing is bent to fit. To repair one, after
`scripts/setup-upstream.sh`:

    . scripts/upstream-env.sh
    git -C "$TALIA_UPSTREAM" worktree add --detach ~/code/t3code-wt/connect-repair "$UPSTREAM_COMMIT"
    cd ~/code/t3code-wt/connect-repair
    git apply .../connect/service/patches/0001-….patch    # and so on, up to the one that does not fit
    git add -A && git -c core.hooksPath=/dev/null commit -qm before
    git apply --reject .../connect/service/patches/000N-….patch   # then put in by hand what is in *.rej, and delete those
    git add -A && git diff --cached

Keep the text at the top of the patch (up to the first `diff --git`) and put the new diff below it. Remove
the worktree. Then read what upstream changed in `infra/relay` since the old commit, and run
`connect/service/test`: a new resource, account or setting shows up there as something that was not
agreed on. A new address that upstream adds is refused by a closed service by itself
(`src/http/ConnectClosed.ts` lists what is allowed).

## Not tried

The desktop app's sign-in with the real service, and through the real page. With the real Clerk alone it was tried on 26
December 2026, with an account that was thrown away: Clerk asks each time; the token is `at+jwt` with the application as
`client_id`, Clerk's address in the publishable key as issuer, and a day to live; `/oauth/token/revoke` ends what the table above says.
And at the real Clerk: an opaque token, and what it answers about one that was ended.

The signature for phone notices at the real service and at a real push service.

A second deployment over the first, `CONNECT_CLOSED`, and taking everything down. A production instance of
Clerk: its allowed subdomains, and its sign-in on our own domain.

What was tried with the real service, once it was up, with a test account and a talia that was thrown away: the
sign-in with a code; a machine linked within seconds; the page on a phone-sized screen connected to it; the
tunnel led to another port, closed by talia at once and put right by the service; "Revoke", which ends the open
connection; `logout`, after which the tunnel is gone at Cloudflare and the machine from the account; and an
account deleted at Clerk, whose machines and keys the service then removed from its tables.
