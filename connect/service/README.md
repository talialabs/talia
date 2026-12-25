# The account service

Talia Connect's account service is T3's own (`infra/relay` of T3 Code, MIT), with seven small patches
on top of the commit in `scripts/upstream-pin.sh`. Its source is not in this repository: `copy` makes
a private copy of it and puts the patches on it, and everything else here works in that copy.

| | |
| --- | --- |
| `local` | the service on this machine, for tests |
| `round` | plays sign in, link, list, connect, unlink against it |
| `test` | T3's own tests on the patched copy, ours, a rehearsed deployment, and the round |
| `deploy` | puts it up at Cloudflare and PlanetScale, or changes it |
| `copy` | the private copy: makes it, tries the patches (`--check`), removes it (`--remove`) |
| `patches/` | what is different from T3's, each with its reason at the top |
| `src/` | our own programs, which run inside the copy |

`.github/workflows/connect-tests.yml` runs `test` when something here or the pin changes, and
`connect.yml` runs `deploy`, by hand.


## What is different from T3's

1. **The database** is PlanetScale's smallest Postgres, `PS_5`, as a single node in Frankfurt, with
   the Worker beside it and at most 10 connections. T3 orders `PS_640` with two replicas.
2. **Taken out**: Axiom, AWS, the phone app's telemetry, the email about a deleted account. Switched
   off by settings: push for Apple and Android, T3 Chat. The deployment's state is sealed with a
   passphrase (AES-256-GCM, alchemy's own) and not with a key at AWS.
3. **The running service's Cloudflare token** is made by a person, so that the deployment's token
   need not be allowed to make tokens.
4. **The DNS zone is only looked up.** T3's way would create a zone that is missing, and set some
   settings of an existing one back.
5. **Names**: what is made at Cloudflare and PlanetScale begins with `talia-connect` or
   `TaliaConnect`, and the page that describes the API is gone.
6. **A limit for all accounts together**, `RELAY_MAX_TUNNELS`, never above 900. An account may have 3
   machines, as at T3. More tunnels are never bought: nothing here can.
7. **A switch that ends the service**, `CONNECT_CLOSED`.

`src/inspect.ts` compares the order with what was agreed on before each deployment, and refuses any
other database, kind or number of things. `src/rehearsal.ts` runs a whole deployment against made-up
answers and looks at what is really sent.

### Where it still says "t3"

On the wire, because T3's unmodified page and server must understand it, and no person sees it:
`t3-env:<id>` (issuer and audience of a machine's proofs), the token types `t3-link-challenge+jwt` and
`t3-relay-dpop-access+jwt`, the addresses `/api/t3-connect/…` of a machine, the client's name `t3-web`,
the headers `x-t3-relay-…` and `x-t3-hook-outcome`, the beginning `t3env_` of a machine's key, the
field `t3MintCredential`, and `/v1/client/t3chat-link…`, which answer that there is no such thing.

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
| `clerk.frontendUrl` | the stand-in for Clerk: `/oauth/authorize`, `/oauth/token`, `/oauth/device_authorization`, `/oauth/device` (the page for the code), `/oauth/userinfo`, `/connect` (what the hosted page does), and `POST /v1/client/sessions/sess_<user>/tokens/<template>` |
| `clerk.publishableKey`, `clientId`, `jwtTemplate`, `jwtAudience`, `redirectUris` | the public settings |
| `clerk.user` | the person who is signed in there; `?as=<user id>` on `/oauth/authorize` signs in another, `?deny` says no |
| `edgeUrl` | the stand-in for Cloudflare's edge: send a request here with a machine's public name in the `Host` header (WebSockets, too), and it arrives at the machine |
| `domain` | machines are called `local-<16 hex digits>.<domain>` |
| `controlUrl` | what a test needs and no real service offers, below |
| `caFile` | with `--tls`: the certificate to trust (`NODE_EXTRA_CA_CERTS`) |

The control address takes and gives JSON: `GET /state` (tunnels, DNS records, every call to
Cloudflare, users), `POST /users {id?, email?, name?}`,
`POST /session-token {user?, audience?, seconds?}` (what a signed-in page has),
`POST /device {userCode, approve}`, `POST /sign-out {user?}`, `POST /delete-user {user?}`,
`POST /connector {token, connected}` (a connector with this tunnel token came or went; the answer has
the tunnel's rules), `POST /timers` (run the service's timers now), and
`POST /switches {closed?, maximumTunnels?}`.

`connect/service/round` plays a whole round against it.

T3's own programs want https and a certificate they trust: `--tls`, and `NODE_EXTRA_CA_CERTS` set to
`caFile`.

Different from the real one: the timers run only when they are asked to (`/timers`), Cloudflare's queue
is not there (the timers do its work), and nothing is sent to phones.

## Putting it up

**Not done yet, by anyone.** What follows is from the providers' documentation and from the rehearsal;
"to be confirmed" marks what we could not see without an account.

It costs about 10 dollars a month: [PlanetScale PS-5, single node](https://planetscale.com/docs/postgres/pricing),
5 dollars with 10 GB of disk, and [Workers Paid](https://developers.cloudflare.com/workers/platform/pricing/),
5 dollars. The free Workers plan allows 10 ms of computing for a request, which checking signatures
can exceed. Clerk's free plan is enough.

Do it in this order. Values go straight into GitHub's page (step 5) or a password manager, and
never into a file of this repository.

### 1. Cloudflare

The zone (`talialabs.dev`) must be active in the account. Look at **DNS > Records** first: `relay` and
names that begin with `prod-` must be free, since the service makes those.

- **Workers & Pages**: choose the plan Workers Paid, and a workers.dev subdomain if the account has
  none (the deployment's state is kept in a Worker there).
- Note the **account id** (32 hex digits).
- Make two tokens under **Manage account > Account API tokens**, "Custom token":

| token | permissions | for |
| --- | --- | --- |
| `CLOUDFLARE_API_TOKEN` | account: Workers Scripts Edit, Queues Edit, Hyperdrive Edit, Secrets Store Edit; zone, only the one: Zone Read | the deployment |
| `RELAY_CLOUDFLARE_API_TOKEN` | account: Cloudflare Tunnel Edit; zone, only the one: DNS Edit | the running service |

  To be confirmed: the exact word for Secrets Store in that form. If the deployment is refused at the
  service's own address (`workers/domains`), add Workers Routes Edit for the zone;
  [the documentation](https://developers.cloudflare.com/api/resources/workers/subresources/domains/methods/update/index.md)
  says that Workers Scripts is enough. Cloudflare cannot limit DNS Edit to some records of a zone: the
  second token could change the website's. The code only touches records that it made itself, but whoever
  gets this token could do more. A separate zone for the machines' names (`RELAY_TUNNEL_ZONE_NAME`, a
  domain of its own) avoids that; then the token gets that zone, and Zone Read is needed for both.

**How many machines fit.** Each machine needs one DNS record, and
[a free zone holds 200](https://developers.cloudflare.com/dns/manage-dns-records/) if it was made since
September 2024 (1,000 if older; Pro 3,500). So `RELAY_MAX_TUNNELS` is 150 when it is not set. Raise it
only up to what is free in the zone. [An account has 1,000 tunnels](https://developers.cloudflare.com/cloudflare-one/account-limits/).

### 2. PlanetScale

Make an organization and give it a card. Do not make a database: the deployment does. Under
**Settings > Service tokens** make a token with the organization access `create_databases` and nothing
else. PlanetScale [gives such a token access to the database it creates](https://planetscale.com/docs/api/reference/service-tokens).
To be confirmed: that this covers `read_database`, `write_database`, `read_branch` and
`connect_production_branch`, which the deployment uses. If `deploy` is refused after the database is
there, give the token these four for `talia-connect`, and run it again. Afterwards `create_databases`
can be taken away.

### 3. Clerk

1. Make an application (it begins as a development instance). Sign-in by email code needs nothing else;
   sign-in with Google or GitHub needs an app of our own there for production.
2. **Production instance**, with `talialabs.dev` as its domain. Clerk lists some DNS records: enter them
   at Cloudflare by hand, each as **DNS only** (grey cloud). They are not the service's, and it does not
   touch them.
3. **Restrictions**: "Restricted" (only invited people) is free, and right for the beginning. An
   allowlist needs a paid plan in production.
4. **JWT templates > New**: name `talia-connect`, claims `{ "aud": "talia-connect" }`. The audience is
   `CLERK_JWT_AUDIENCE`. Leave the rest as it is.
5. **OAuth applications > New**: public (PKCE, no secret), redirect address
   `http://127.0.0.1:34338/callback`, scopes `openid profile email offline_access`. Switch on **Device
   authorization grant**, for machines without a browser. Clerk's documentation has it as a switch; T3's
   says that Clerk has to be asked to allow it for an account. If it is not there, write to Clerk's
   support. **Make no second OAuth application in this instance**: the service accepts a token of any of
   them.
6. **Webhooks > Add endpoint**: `https://relay.talialabs.dev/v1/webhooks/clerk`, only the event
   `user.deleted`. Its signing secret is `CLERK_WEBHOOK_SIGNING_SECRET`. The address answers only after
   the deployment.
7. **API keys**: the publishable key (`pk_live_…`) and the secret key (`sk_live_…`).

### 4. The passphrase

`ALCHEMY_STATE_PASSPHRASE`: at least 24 characters, for example `openssl rand -base64 32`. Keep it in a
password manager. Without it the secrets in the deployment's state cannot be read any more.

### 5. GitHub

**Settings > Environments > New environment**, `connect`:

- **Required reviewers**: the owner. "Prevent self-review" stays off, or the owner cannot allow a run
  that they started.
- **Deployment branches**: "Selected branches", only `main`. "Allow administrators to bypass" off.

Its **secrets**: `CLOUDFLARE_API_TOKEN`, `RELAY_CLOUDFLARE_API_TOKEN`, `PLANETSCALE_API_TOKEN_ID`,
`PLANETSCALE_API_TOKEN`, `ALCHEMY_STATE_PASSPHRASE`, `CLERK_SECRET_KEY`, `CLERK_WEBHOOK_SIGNING_SECRET`.

Its **variables** (not secret):

| variable | |
| --- | --- |
| `CLOUDFLARE_ACCOUNT_ID` | from step 1 |
| `PLANETSCALE_ORGANIZATION` | its name in PlanetScale's addresses |
| `CLERK_PUBLISHABLE_KEY` | `pk_live_…` |
| `CLERK_JWT_AUDIENCE` | `talia-connect` |
| `RELAY_API_ZONE_NAME` | `talialabs.dev` |
| `RELAY_DOMAIN` | may be left out: `relay.` and the zone |
| `RELAY_TUNNEL_ZONE_NAME` | may be left out: the same zone |
| `RELAY_MAX_TUNNELS` | may be left out: 150 |
| `CONNECT_CLOSED` | may be left out: `false` |

The machines are called `prod-<hex digits>.<zone>` and the service `relay.<zone>`. Both are directly below the
zone, because the free certificate covers no deeper name; `deploy` refuses another one.

### 6. The first deployment

**Actions > Connect > Run workflow**, on `main`, four times, each allowed by the owner:

1. `check`: are the settings there and right? It asks no account.
2. `prepare`: makes the Worker `talia-connect-state`, where the state is kept. Only this once.
3. `plan`: read it. It must want to create a Worker, its queues, one Hyperdrive and one database with a
   branch's role, and must not name a zone, a DNS record or a token.
4. `deploy`: ends when `https://relay.<zone>/health` answers.

The same by hand, with the settings in the environment: `connect/service/deploy check`, and so on.

### 7. What the programs have to know

None of this is secret: `CLERK_PUBLISHABLE_KEY`, the name of the JWT template (`talia-connect`), the OAuth
application's client id, and `https://relay.<zone>`. T3 builds them in as `T3CODE_CLERK_PUBLISHABLE_KEY`,
`T3CODE_CLERK_JWT_TEMPLATE`, `T3CODE_CLERK_CLI_OAUTH_CLIENT_ID` and `T3CODE_RELAY_URL`.

## Ending it, or making it smaller

Set the variable `CONNECT_CLOSED` to `true` and run `deploy`. From then on nobody can sign in a page, link
a machine or connect to one, and the answer (503) says that Talia Connect is closed. Looking at one's
machines, unlinking and deleting an account still work, and the clean-up goes on.

- **Quicker**: the Worker's setting of that name in Cloudflare's dashboard, set to `true`. The next
  `deploy` writes the variable's value again. (By reading the code; not tried.)
- **What it does not cut**: a tunnel that is open stays open, and a page that is connected goes on, until
  the machine goes offline. To end those at once, delete the tunnels at Cloudflare
  (**Zero Trust > Networks > Tunnels**, those called `talia-connect-…`).
- T3's page shows our text only when a machine is linked. At its other buttons it says "unexpected HTTP
  503".

`deploy` takes nothing down for good, on purpose: that would delete the database. By hand: close it,
delete the tunnels and the `prod-…` records, then the Worker, its queues, the Hyperdrive and
`talia-connect-state` at Cloudflare, and the database at PlanetScale.

A lower `RELAY_MAX_TUNNELS` takes nobody's machine away, it only refuses new ones.

**When a token got out**: delete it where it was made, make a new one, put it into the environment, run
`deploy`.

## When the pin moves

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

A real deployment, and with it: the permissions of the tokens, the database's migrations on PlanetScale,
the store of the state, a real Clerk instance and its device sign-in, T3's real server or page against
the local service, and how many connections PS-5 allows (PlanetScale does not say; we open at most 10).
