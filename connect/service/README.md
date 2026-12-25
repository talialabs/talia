# The account service

Talia Connect's account service is T3's own (`infra/relay` of T3 Code, MIT), with a small set of
patches on top of the pinned commit. Its source is not in this repository: `copy` makes a private
copy of it and puts the patches on it.

(The deployment and the patches are described here as soon as they are in.)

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
Cloudflare, users, emails), `POST /users {id?, email?, name?}`,
`POST /session-token {user?, audience?, seconds?}` (what a signed-in page has),
`POST /device {userCode, approve}`, `POST /sign-out {user?}`, `POST /delete-user {user?}`,
`POST /connector {token, connected}` (a connector with this tunnel token came or went; the answer has
the tunnel's rules), `POST /timers` (run the service's timers now), and
`POST /switches {closed?, maximumTunnels?}`.

`connect/service/round` plays a whole round against it.
