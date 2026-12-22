# talia-sign-ins (T63)

`provider.auth.*`: a person signs in to an agent's account from the web app, changes the account and signs out.

| File | What |
| --- | --- |
| `flow.rs` | One instance's sign-in as a state machine: upstream's `providerAuthFlow.ts`. |
| `claude.rs` | How Claude does it: upstream's `ClaudeAuth.ts`. |
| `codex.rs` | How Codex does it: upstream's `CodexCliAuth.ts`. |
| `service.rs` | Which instance a call is about, the sessions and other instances a change concerns: `ProviderAuthService.ts`, and the gate of `ProviderAdapterRegistry.ts`. |

## What exists

- **The flow.** One attempt at a time, for five minutes. The client session that started it alone sees the link and may answer or cancel; others read that it goes on elsewhere. A second start of the same client shows the attempt that runs. Cancel, time-out, sign-out and shutdown wait until the login program has ended.
- **Claude.** The unmodified `claude auth login` runs with the instance's environment in an empty directory of its own that only the user can enter. A small script stands in for `$BROWSER` and writes down the link, so no browser opens on the server. A browser on the server's machine gets the page that returns to the CLI by itself, any other the page that shows a code. Only `https` links to Claude's own hosts are passed on. Success is the CLI's exit code and `claude auth status`.
- **Codex.** Every sign-in and sign-out starts a `codex app-server` of its own in the account's home and drives its `account/login/*`; Codex alone opens `auth.json`. A browser on the server's machine gets the page that returns to Codex, any other a code to type in (`chatgptDeviceCode`), and an API key is the other way. Success is what `account/read` says. An attempt that is given up is cancelled at Codex, which has five seconds for it, and the app-server is ended. The home is prepared again before each start, and an `auth.json` that is a link to another file is refused in every home, not written through (upstream refuses it only beside a shared home). Signing out goes on when the account has thread locks of its own; signing in does not.
- **What a change concerns.** Instances with the same config directory, or whose Codex homes lead to the same `auth.json` (links are followed, each time anew; upstream compares the paths as text), share a login: while one changes it, no other may, sessions of all of them are ended (`Provider sign-in changed.`) and none opens (`talia_kernel::SignInGate`, asked by `talia-sessions`). A session that is just opening is given up. The account in the provider list is read again, for every instance with that login, after each login program that ran or was asked for a login, whatever came of it (`ProviderSnapshots::account_changed`): an agent stores a login before it says so, and a cancel can fall in between. Upstream also watches `auth.json`; talia does not, so a `codex login` in a terminal shows with the next check.
- **Settings.** An instance whose entry changes is another one: its attempt ends. A change of its name, colour or usage access is not one, as upstream has it, nor is a change of another instance. Until the login program of an instance that is gone has ended, up to three seconds, no session opens with that login and nobody may change it: the program may still save it.

## Secrets

The pasted code goes from the call's payload into the CLI's input and nowhere else. The CLI's output is searched for a link and dropped; none of it is put in a message. An API key goes from the payload into one request on the app-server's input, and what Codex answers to it is not repeated: it may name the key. The crate logs nothing, `Interaction` has no `Debug`, and every error is a fixed sentence. talia never opens an agent's credential files. `tests/it/codex.rs` looks for the key in every message, command line and environment; `tests/it/claude.rs` checks the messages, the CLI's command line and environment, and the directory's mode.

## Proof

- `tests/upstream/regenerate.sh` drives upstream's own `providerAuthFlow.ts` through 26 cases on a test clock (`flow.json`: every answer, what two clients saw, what the driver was asked), and its three link functions over odd links (`links.json`). `tests/it/{flow,links}.rs` replay both.
- `tests/it/claude.rs`: a scripted `claude`, as in upstream's `ClaudeAuth.test.ts`, also one that ignores `TERM`. `tests/it/service.rs`: shared logins, sessions, settings.
- `tests/it/codex.rs`: a scripted `codex`, also one that never answers a cancel.
- Parity `23-sign-in` and `32-codex-sign-in`, and the walk steps "another login for Claude" and "another login for Codex", which also pass on upstream's server. The walk's browser runs on the server's machine, so the device code is seen in parity only.

Nobody has signed in with the real `codex` through talia. Nobody has seen what the real `claude` does with a `TERM` that comes while it saves a login: talia sends one, as upstream does, when a sign-in is cancelled, runs out of time or loses its instance.

## What is missing

- Antigravity and the ACP agents. Their instances answer `provider.auth.subscribe` with no methods, and every other call that they do not support it. With them come terminal forms, `removeMethod`, and taking over credentials that exist.
- Codex accounts whose login the server keeps (`setupMode: "managed"`, the web app's "Connect a ChatGPT account"; upstream's `CodexChatGptAuth.ts`). `talia-codex` refuses to run them, and they answer as the agents above.
- `provider.install.*`, `provider.chatgpt.*`, `provider.consumeResetCredit`, `provider.uploadFeedback`.
- Upstream adds a `cause` to the error of a sign-out whose `claude` could not be started; talia leaves it out.

A sign-in to an MCP server can use `flow.rs` as it is: implement `SignIn`.

## What surprised us

- Another client's last state of an attempt says "Sign-in is in progress in another client." beside `succeeded`, `failed` or `cancelled`. One that subscribes later reads how it ended.
- Upstream tells every state twice that is set twice: `starting` once more when the methods are known, `verifying` again when the CLI ends.
- Every app-server carries a marker in its environment, and ending one ends all processes with the same marker. Tests that start several need random ids: counted ones made them end each other's.
- `tempfile::tempdir()` makes a directory that others can read, unless told otherwise.
