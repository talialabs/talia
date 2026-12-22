# talia-secrets

Upstream: `secrets/SecretResolver.ts`, `secrets/SecretCheck.ts`, `secrets/settingsSecretValue.ts`, the packages `secret-provider-core` and `secret-provider-onepassword`, and `shared/FeatureFlags.ts`, pin `e6cb4d2`.

A setting can name a secret in a password manager (`{provider, reference}`) instead of holding it. Upstream has one kind, 1Password, read with the user's `op` command line.

## What exists

- `Resolver`: upstream's cache (by provider and reference, a failed read held too, forgotten by `invalidate`, a fresh read never replacing a held value with nothing) and one read at a time.
- The 1Password reader: `op --cache=false read` or `op --cache=false inject` with a template file that holds only references, 45 seconds for a batch, 8 MiB of output, the process group ended with `SIGTERM` then `SIGKILL`. `op` is looked for in the absolute folders of `PATH` only.
- `SecretsFeature`: provides `talia_kernel::SecretReader`, and puts `secretProviderSettings`, `secretReferences`, `secretRequestReferences`, `pastedSecretReferences` and `featureFlags.secretProviders` (from `T3CODE_FEATURE_FLAGS`) into the server config. The web app shows secret providers only with `secret_providers` in that variable, as upstream's does.
- Who reads: provider instances (environment and `apiKey`, `serverPassword`), the check button, secret requests and pasted references, device hosts, text generators (settings page and the writers of titles), cloud speech keys, saved GitHub tokens, ACP session lists.
- `server.refreshProviders {reloadSecrets}` reads again; so does a change of a secret provider's kind or config. A working provider instance keeps what it holds when a re-read fails.

## Where a secret is seen

`src/one_password.rs` reads it, `src/resolver.rs` holds it, `talia-kernel/src/secrets.rs` puts it into an instance's entry. `talia-providers/src/secrets.rs` calls that; the entry then goes to the driver in memory and is never written or logged.

## What is missing

- Nothing hydrates the environment for sign-ins, installs, the provider updater and the MCP list of the host: a variable that names a secret is empty there.
- Usage limit sources with a `managementKey` are not built in talia, so nothing reads one.
- Source control tokens other than GitHub's are not read in talia.

## Proof

`tests/upstream/record.sh` runs upstream's resolver and 1Password driver on `scenarios.json`, with `tests/upstream/op` as the `op` on `PATH`, and records what was answered and how `op` was run; also which references and accounts upstream takes and what it reads from `T3CODE_FEATURE_FLAGS`. `cargo test` compares. No real password manager is ever run.

`talia-server/tests/it/first_turn/secrets.rs` runs the whole server with the same stand-in: the scripted `claude` reads the variable in its own process, and the value is in neither the log, the settings file nor the database.
