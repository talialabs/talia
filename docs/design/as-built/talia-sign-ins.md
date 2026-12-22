# talia-sign-ins (T63)

`provider.auth.*`: a person signs in to an agent's account from the web app, changes the account and signs out.

| File | What |
| --- | --- |
| `flow.rs` | One instance's sign-in as a state machine: upstream's `providerAuthFlow.ts`. |
| `claude.rs` | How Claude does it: upstream's `ClaudeAuth.ts`. |
| `codex.rs` | How Codex does it: upstream's `CodexCliAuth.ts`. |
| `antigravity/` | Antigravity's sign-in: a state machine of its own as upstream has it (`flow.rs`, `AntigravityAuth.ts`), the links, codes and addresses (`link.rs`, `antigravityCallback.ts`), and how `agy` is driven (`agent.rs`, `AntigravityDriver.ts`). |
| `chatgpt/` | A ChatGPT account whose login the server keeps: upstream's `CodexChatGptAuth.ts`. What is asked of OpenAI's sign-in (`oauth.rs`), the page the browser comes back to (`callback.rs`, `page.rs`), the files (`secrets.rs`, `ServerSecretStore.ts`). |
| `credits.rs`, `feedback.rs` | `provider.consumeResetCredit` and `provider.uploadFeedback`. |
| `service.rs` | Which instance a call is about, the sessions and other instances a change concerns: `ProviderAuthService.ts`, and the gate of `ProviderAdapterRegistry.ts`. |

## What exists

- **The flow.** One attempt at a time, for five minutes. The client session that started it alone sees the link and may answer or cancel; others read that it goes on elsewhere. A second start of the same client shows the attempt that runs. Cancel, time-out, sign-out and shutdown wait until the login program has ended, which has up to three seconds for it.
- **Claude.** The unmodified `claude auth login` runs with the instance's environment in an empty directory of its own that only the user can enter. A small script stands in for `$BROWSER` and writes down the link, so no browser opens on the server. A browser on the server's machine gets the page that returns to the CLI by itself, any other the page that shows a code. Only `https` links to Claude's own hosts are passed on. Success is the CLI's exit code and `claude auth status`.
- **Codex.** Every sign-in and sign-out starts a `codex app-server` of its own in the account's home and drives its `account/login/*`; Codex alone opens `auth.json`. A browser on the server's machine gets the page that returns to Codex, any other a code to type in (`chatgptDeviceCode`), and an API key is the other way. Success is what `account/read` says. An attempt that is given up is cancelled at Codex, which has five seconds for it, and the app-server is ended. The home is prepared again before each start, and an `auth.json` that is a link to another file is refused in every home, not written through (upstream refuses it only beside a shared home). Signing out goes on when the account has thread locks of its own; signing in does not.
- **Antigravity.** A Google account signs in with `agy acp --login` in the instance's own profile: its link is shown, and the code of the page (or that page's whole address) goes to its input. A business account signs in inside an ACP session, whose link comes back through a stand-in for `$BROWSER`, or is printed by `agy` on either output; the address the browser ends on is pasted and visited here, only if it is on this machine's loopback and answers this very link. A key of the settings is only tried out. At the end a session is opened to learn the account's models. Signing out is the agent's own `logout`, also of a version too old to be used, and the models go. A person's message `/logout` in a thread does the same (`SignIns::prompt_command`, asked by `talia-turn-start`), and goes on to its end if the turn is stopped. A server that stops gives a running sign-out up. The account is checked again beside the sign-in, not as a part of it: a check may open a session of its own and take a minute. None does while somebody signs in or out, and one that runs then is ended. A session that opens anywhere ends the talk of a sign-in that failed.
- **ChatGPT accounts that the server keeps** (`setupMode: "managed"`, "Connect a ChatGPT account"). The server is the OAuth client: PKCE, a listener on 127.0.0.1 or a pasted address, an ID token that must be signed by OpenAI for this client and this attempt. Each account has a registration that outlives signing out, so that the same person comes back without a new one. `Account::access` renews tokens three minutes before they end, one renewal at a time, and saves what replaces a refresh token even when nobody waits any more; a server that stops waits for that, 20 seconds at most. A sign-in that is given up while its login is being written ends once all of it is written, so signing out removes it. None of this is offered while nobody installs a Codex for these accounts (`talia_codex::managed::Programs`): the list of ways to sign in is empty and the form for a new account says why. The tests here run as if somebody did. Signing out has the refresh token revoked, in three tries, and says so when that is not certain.
- **A token for `codex`.** `SignIns::codex_login` names the command with which a `codex` that runs with a kept account gets its token: this program itself, as `talia __managed-chatgpt-token` (`chatgpt/token.rs`). It asks on a Unix socket (`chatgpt/broker.rs`) in a folder that only the user can enter, for one server, instance and sign-in, and prints the token to `codex` alone. The arguments name the socket and the sign-in, not the token. They do not expire by themselves: while the server runs and that person is signed in, any process of the same user that knows them gets a token, as in upstream. The socket opens with the first account that is used and goes when the server stops; after a crash the socket and its folder stay, with nobody behind them. `talia-codex` starts `codex` that way and asks for the login, the person and their models through `managed::Logins`, which this crate provides.
- **From server to server.** `provider.chatgpt.handoff.subscribe` signs in on a machine with a browser for a server without one and keeps nothing: its store is in memory (`secrets::Memory`). `.reconnect-profile` says what it needs to know for that, `.import-profile` takes the login in after checking the ID token itself.
- **A banked reset of the limits.** An app-server in the account's home redeems it. It costs credit, so one redemption runs at a time per login, and one that nobody heard of again is asked for with the same key the next time. After a `reset` the limits are read again, up to four times, until they are new.
- **Feedback.** `/feedback` in a Codex thread has the thread's own session send its logs to OpenAI (`SessionRuntime::upload_feedback`).
- **One interface.** `flow::Controls` is what `service.rs` and the calls know of a sign-in; `flow::Flow` (Claude, Codex) and `antigravity::Flow` are behind it.
- **What a change concerns.** Instances with the same config directory, or whose Codex homes lead to the same `auth.json` (links are followed, each time anew; upstream compares the paths as text), share a login: while one changes it, no other may, sessions of all of them are ended (`Provider sign-in changed.`) and none opens (`talia_kernel::SignInGate`, asked by `talia-sessions`). A session that is just opening is given up. The account in the provider list is read again, for every instance with that login, after each login program that ran or was asked for a login, whatever came of it (`ProviderSnapshots::account_changed`): an agent stores a login before it says so, and a cancel can fall in between. Upstream also watches `auth.json`; talia does not, so a `codex login` in a terminal shows with the next check.
- **Settings.** An instance whose entry changes is another one: its attempt ends. A change of its name, colour or usage access is not one, as upstream has it, nor is a change of another instance. Until the login program of an instance that is gone has ended, up to three seconds, no session opens with that login and nobody may change it: the program may still save it.

## Secrets

The pasted code goes from the call's payload into the CLI's input and nowhere else. The CLI's output is searched for a link and dropped; none of it is put in a message. An API key goes from the payload into one request on the app-server's input, and what Codex answers to it is not repeated: it may name the key. A login that the server keeps is in `<state>/secrets/provider-auth-<hash>.bin`, a folder with the rights 0700 and files with 0600 from their first byte, written beside and renamed; no type that holds a token has a `Debug`. The tokens go to OpenAI's own addresses only: the discovery document must name `https://auth.openai.com` in every one of them. The crate logs nothing of these, `Interaction` has no `Debug`, and every error is a fixed sentence. talia never opens an agent's credential files. `tests/it/codex.rs` looks for the key in every message, command line and environment; `tests/it/claude.rs` checks the messages, the CLI's command line and environment, and the directory's mode.

## Proof

- `tests/upstream/regenerate.sh` drives upstream's own `providerAuthFlow.ts` through 26 cases on a test clock (`flow.json`: every answer, what two clients saw, what the driver was asked), and its three link functions over odd links (`links.json`). `tests/it/{flow,links}.rs` replay both.
- `tests/it/claude.rs`: a scripted `claude`, as in upstream's `ClaudeAuth.test.ts`, also one that ignores `TERM`. `tests/it/service.rs`: shared logins, sessions, settings.
- `tests/it/codex.rs`: a scripted `codex`, also one that never answers a cancel.
- `tests/upstream/antigravity.mjs` drives upstream's `AntigravityAuth.ts` in the same way (`antigravity.json`); `tests/it/antigravity.rs` replays it, `tests/it/agy.rs` runs a scripted `agy`.
- `tests/upstream/chatgpt.mjs` drives upstream's `CodexChatGptAuth.ts` and `CodexChatGptHandoff.ts` against a scripted OpenAI on this machine (`chatgpt.json`: every answer, state, request and saved file); `tests/it/chatgpt.rs` replays it against `tests/it/oauth.rs`. Parity `37-chatgpt-accounts` compares the calls that need no OpenAI.
- `tests/upstream/token.mjs` records what upstream's token command and its socket say, and with what it starts `codex` (`token.json`); `tests/it/token.rs` compares. `crates/talia-server/tests/it/token.rs` runs the real program as the command.
- Parity `38-codex-account-calls`: resets and feedback.
- Parity `36-antigravity-sign-in`, and the walk step "another login for Antigravity" in both looks of the app. It does not run on upstream's server: there the thread it needs has no models before somebody signs in.
- Parity `23-sign-in` and `32-codex-sign-in`, and the walk steps "another login for Claude" and "another login for Codex", which also pass on upstream's server. The walk's browser runs on the server's machine, so the device code is seen in parity only.

The walk step "a ChatGPT account that the server keeps" signs one in at a stand-in of OpenAI on the machine: `TALIA_CHATGPT_SIGN_IN=http://127.0.0.1:<port>/` puts it in OpenAI's place (`Place::named`; any address that is not of this machine is ignored).

Nobody has signed in with the real `codex` or `agy` through talia, nor at the real OpenAI with a ChatGPT account that the server keeps. Nobody has seen what the real `claude` does with a `TERM` that comes while it saves a login: talia sends one, as upstream does, when a sign-in is cancelled, runs out of time or loses its instance.

## What is missing

- The other agents. Their instances answer `provider.auth.subscribe` with no methods, and every other call that they do not support it. With them come terminal forms and taking over credentials that exist.
- Two servers with one state folder: upstream locks a kept login between processes, talia only within one. The counts of accounts that upstream sends to its analytics are left out.
- `provider.install.*`.
- Claude's banked resets: talia does not read them, so the app shows none and the call answers `noCredit`. Usage limit hubs (`usageLimitSources`): every one is "missing or disabled".
- Upstream adds a `cause` to the error of a sign-out whose `claude` could not be started; talia leaves it out.

A sign-in to an MCP server can use `flow.rs` as it is: implement `SignIn`.

## What surprised us

- The sign-in page of a ChatGPT account shows the name of the app that asks (`agent_name_hint`). Upstream sends its own name there; talia sends "talia", and its page that the browser comes back to says so too.
- The registration has no fixed client: `dynamic_agent_client` asks for one, and the address the browser comes back to names it (`client_id`).
- Another client's last state of an attempt says "Sign-in is in progress in another client." beside `succeeded`, `failed` or `cancelled`. One that subscribes later reads how it ended.
- Upstream tells every state twice that is set twice: `starting` once more when the methods are known, `verifying` again when the CLI ends.
- Every app-server carries a marker in its environment, and ending one ends all processes with the same marker. Tests that start several need random ids: counted ones made them end each other's.
- `tempfile::tempdir()` makes a directory that others can read, unless told otherwise.
