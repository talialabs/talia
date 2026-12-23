# talia-secrets

Upstream: `secrets/SecretResolver.ts`, `secrets/SecretCheck.ts`, `secrets/settingsSecretValue.ts`, the packages `secret-provider-core` and `secret-provider-onepassword`, and `shared/FeatureFlags.ts`, pin `e6cb4d2`.

A setting can name a secret in a password manager (`{provider, reference}`) instead of holding it. Upstream has one kind, 1Password, read with the user's `op` command line.

## What exists

- `Resolver`: upstream's cache (by provider and reference, a failed read held too, forgotten by `invalidate`, a fresh read never replacing a held value with nothing) and one read at a time.
- The 1Password reader: `op --cache=false read` or `op --cache=false inject` with a template file that holds only references, 45 seconds for a batch, 8 MiB of output, the process group ended with `SIGTERM` then `SIGKILL`. `op` is looked for in the absolute folders of `PATH` only.
- `SecretsFeature`: provides `talia_kernel::SecretReader`, and puts `secretProviderSettings`, `secretReferences`, `secretRequestReferences`, `pastedSecretReferences` and `featureFlags.secretProviders` (from `T3CODE_FEATURE_FLAGS`) into the server config. The web app shows secret providers only with `secret_providers` in that variable, as upstream's does.
- Who reads: provider instances (environment and `apiKey`, `serverPassword`), the check button, secret requests and pasted references, device hosts, text generators (settings page and the writers of titles), cloud speech keys, saved GitHub tokens, ACP session lists.
- `server.refreshProviders {reloadSecrets}` reads again; so does a change of a secret provider's kind or config. A working provider instance keeps what it holds when a re-read fails; a value the check button just read reaches it also then.
- A vault that waits to be unlocked holds up only the instances that name it: the others are checked and take turns, and the catalog lists a named one once its secrets are read.
- A rotated secret is a changed variable: `AdapterCatalog::instance_settings` gives the entry with its secrets in, and once an instance that names some has read them the sessions compare it (`talia-sessions/src/retired.rs`, the one mechanism for every change). A vault that is locked or slow changes nothing: a reference it cannot answer stands as the catalog last read it (`talia-providers/src/secrets.rs`, `Remembered`). A settings save that gives a running instance a new reference reads it before it compares, so a locked vault can delay that comparison by the 45 seconds of a read; upstream ends those sessions first.

## Where a secret is seen

`src/one_password.rs` reads it, `src/resolver.rs` holds it, `talia-kernel/src/secrets.rs` puts it into an instance's entry. `talia-providers/src/secrets.rs` calls that; the entry then goes to the driver in memory and is never written or logged.

## What is missing

- Only ACP sign-ins read an instance's secrets. Other sign-ins, installs, the provider updater and the MCP list of the host take a variable that names one out of the environment, and signing in or out of Claude or Codex is refused when one names the CLI's home. Upstream reads it and signs in there.
- Usage limit sources with a `managementKey` are not built in talia, so nothing reads one.
- Source control tokens other than GitHub's are not read in talia.

## Proof

`tests/upstream/record.sh` runs upstream's resolver and 1Password driver on `scenarios.json`, with `tests/upstream/op` as the `op` on `PATH`, and records what was answered and how `op` was run; also which references and accounts upstream takes and what it reads from `T3CODE_FEATURE_FLAGS`. `cargo test` compares. No real password manager is ever run.

`talia-server/tests/it/first_turn/secrets.rs` runs the whole server with the same stand-in: the scripted `claude` reads the variable in its own process, and the value is in neither the log, the settings file nor the database.
