# talia-managed-policy

Upstream's managed policy, read from its own places (`/etc/t3code/policy.json`, on a Mac
`/Library/Application Support/T3Code/policy.json` or the configuration profile), for whoever has to ask
an administrator's limit. Two do: `talia-tailscale` (`limits.clients`) and the native app before it
imports cookies (`limits.browserCookieImport`).

- **Strict on purpose:** an unknown key, `null` for a missing key, a wrong form, a file that cannot be
  read, or a file and a profile together give `Unusable`, which every caller takes for a no. The type in
  `talia-contracts` lets unknown keys through: do not use it to decide something.
- The words for a person are the callers', since they say what is not allowed.
- `talia-service/src/ahead.rs` reads the same files for updates alone and more loosely.
- Tests are the callers': `talia-tailscale/tests/it/policy.rs` for the whole form (against upstream),
  `native/crates/client/src/browser_import/tests.rs` for the cookies.
