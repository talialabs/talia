# talia-sign-ins (T63)

`provider.auth.*`: a person signs in to an agent's account from the web app, changes the account and signs out.

| File | What |
| --- | --- |
| `flow.rs` | One instance's sign-in as a state machine: upstream's `providerAuthFlow.ts`. |
| `claude.rs` | How Claude does it: upstream's `ClaudeAuth.ts`. |
| `codex.rs` | How Codex does it: upstream's `CodexCliAuth.ts`. |
| `antigravity/` | Antigravity's sign-in: a state machine of its own as upstream has it (`flow.rs`, `AntigravityAuth.ts`), the links, codes and addresses (`link.rs`, `antigravityCallback.ts`), and how `agy` is driven (`agent.rs`, `AntigravityDriver.ts`). |
| `service.rs` | Which instance a call is about, the sessions and other instances a change concerns: `ProviderAuthService.ts`, and the gate of `ProviderAdapterRegistry.ts`. |

## What exists

- **The flow.** One attempt at a time, for five minutes. The client session that started it alone sees the link and may answer or cancel; others read that it goes on elsewhere. A second start of the same client shows the attempt that runs. Cancel, time-out, sign-out and shutdown wait until the login program has ended, which has up to three seconds for it.
- **Claude.** The unmodified `claude auth login` runs with the instance's environment in an empty directory of its own that only the user can enter. A small script stands in for `$BROWSER` and writes down the link, so no browser opens on the server. A browser on the server's machine gets the page that returns to the CLI by itself, any other the page that shows a code. Only `https` links to Claude's own hosts are passed on. Success is the CLI's exit code and `claude auth status`.
- **Codex.** Every sign-in and sign-out starts a `codex app-server` of its own in the account's home and drives its `account/login/*`; Codex alone opens `auth.json`. A browser on the server's machine gets the page that returns to Codex, any other a code to type in (`chatgptDeviceCode`), and an API key is the other way. Success is what `account/read` says. An attempt that is given up is cancelled at Codex, which has five seconds for it, and the app-server is ended. The home is prepared again before each start, and an `auth.json` that is a link to another file is refused in every home, not written through (upstream refuses it only beside a shared home). Signing out goes on when the account has thread locks of its own; signing in does not.
- **Antigravity.** A Google account signs in with `agy acp --login` in the instance's own profile: its link is shown, and the code of the page (or that page's whole address) goes to its input. A business account signs in inside an ACP session, whose link comes back through a stand-in for `$BROWSER`, or is printed by `agy` on either output; the address the browser ends on is pasted and visited here, only if it is on this machine's loopback and answers this very link. A key of the settings is only tried out. At the end a session is opened to learn the account's models. Signing out is the agent's own `logout`, also of a version too old to be used, and the models go. A server that stops gives a running sign-out up. The account is checked again beside the sign-in, not as a part of it: a check may open a session of its own and take a minute. None does while somebody signs in or out, and one that runs then is ended. A session that opens anywhere ends the talk of a sign-in that failed.
- **One interface.** `flow::Controls` is what `service.rs` and the calls know of a sign-in; `flow::Flow` (Claude, Codex) and `antigravity::Flow` are behind it.
- **What a change concerns.** Instances with the same config directory, or whose Codex homes lead to the same `auth.json` (links are followed, each time anew; upstream compares the paths as text), share a login: while one changes it, no other may, sessions of all of them are ended (`Provider sign-in changed.`) and none opens (`talia_kernel::SignInGate`, asked by `talia-sessions`). A session that is just opening is given up. The account in the provider list is read again, for every instance with that login, after each login program that ran or was asked for a login, whatever came of it (`ProviderSnapshots::account_changed`): an agent stores a login before it says so, and a cancel can fall in between. Upstream also watches `auth.json`; talia does not, so a `codex login` in a terminal shows with the next check.
- **Settings.** An instance whose entry changes is another one: its attempt ends. A change of its name, colour or usage access is not one, as upstream has it, nor is a change of another instance. Until the login program of an instance that is gone has ended, up to three seconds, no session opens with that login and nobody may change it: the program may still save it.

## Secrets

The pasted code goes from the call's payload into the CLI's input and nowhere else. The CLI's output is searched for a link and dropped; none of it is put in a message. An API key goes from the payload into one request on the app-server's input, and what Codex answers to it is not repeated: it may name the key. The crate logs nothing, `Interaction` has no `Debug`, and every error is a fixed sentence. talia never opens an agent's credential files. `tests/it/codex.rs` looks for the key in every message, command line and environment; `tests/it/claude.rs` checks the messages, the CLI's command line and environment, and the directory's mode.

## Proof

- `tests/upstream/regenerate.sh` drives upstream's own `providerAuthFlow.ts` through 26 cases on a test clock (`flow.json`: every answer, what two clients saw, what the driver was asked), and its three link functions over odd links (`links.json`). `tests/it/{flow,links}.rs` replay both.
- `tests/it/claude.rs`: a scripted `claude`, as in upstream's `ClaudeAuth.test.ts`, also one that ignores `TERM`. `tests/it/service.rs`: shared logins, sessions, settings.
- `tests/it/codex.rs`: a scripted `codex`, also one that never answers a cancel.
- `tests/upstream/antigravity.mjs` drives upstream's `AntigravityAuth.ts` in the same way (`antigravity.json`); `tests/it/antigravity.rs` replays it, `tests/it/agy.rs` runs a scripted `agy`.
- Parity `36-antigravity-sign-in`, and the walk step "another login for Antigravity" in both looks of the app. It does not run on upstream's server: there the thread it needs has no models before somebody signs in.
- Parity `23-sign-in` and `32-codex-sign-in`, and the walk steps "another login for Claude" and "another login for Codex", which also pass on upstream's server. The walk's browser runs on the server's machine, so the device code is seen in parity only.

Nobody has signed in with the real `codex` or `agy` through talia. Nobody has seen what the real `claude` does with a `TERM` that comes while it saves a login: talia sends one, as upstream does, when a sign-in is cancelled, runs out of time or loses its instance.

## What is missing

- A link that `agy` prints without a sign-in (upstream marks the account signed out and answers "Sign in to Antigravity in Settings"); talia drops it, and the session fails by itself.
- `/logout` typed as a message to Antigravity signs out in upstream (`tryHandlePromptCommand`); talia sends it to the agent.
- The other agents. Their instances answer `provider.auth.subscribe` with no methods, and every other call that they do not support it. With them come terminal forms, `removeMethod`, and taking over credentials that exist.
- Codex accounts whose login the server keeps (`setupMode: "managed"`, the web app's "Connect a ChatGPT account"; upstream's `CodexChatGptAuth.ts`). `talia-codex` refuses to run them, and they answer as the agents above.
- `provider.install.*`, `provider.chatgpt.*`, `provider.consumeResetCredit`, `provider.uploadFeedback`.
- Upstream adds a `cause` to the error of a sign-out whose `claude` could not be started; talia leaves it out.

A sign-in to an MCP server can use `flow.rs` as it is: implement `SignIn`.

## What surprised us

- Another client's last state of an attempt says "Sign-in is in progress in another client." beside `succeeded`, `failed` or `cancelled`. One that subscribes later reads how it ended.
- Upstream tells every state twice that is set twice: `starting` once more when the methods are known, `verifying` again when the CLI ends.
- Every app-server carries a marker in its environment, and ending one ends all processes with the same marker. Tests that start several need random ids: counted ones made them end each other's.
- `tempfile::tempdir()` makes a directory that others can read, unless told otherwise.
