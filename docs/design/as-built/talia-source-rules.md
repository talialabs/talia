# talia-source-rules

Tests that only read the source of the other crates. No dependencies, so it
compiles in seconds; every pull request runs it (`ci.yml`), and
`scripts/check-changed.sh` before the other tests.

- `tests/it/defaults.rs`: which port methods (traits in `talia-kernel`) a
  service still leaves at the trait's default. The allow-list is `KNOWN` there.
- `tests/it/certificates.rs`: every client in `crates/*/src` takes what it trusts
  from `talia_tls`, so that `NODE_EXTRA_CA_CERTS` reaches it. Outside that crate
  and test modules nothing builds roots, a configuration or a check of its own.
- Of the native app (`native/crates/app/src`), so that they fail in a minute and not in the app's
  own tests after an hour: `wake_keys.rs`, `whole_window.rs` (the keyboard and lists in a pane),
  `painted_over.rs`, `agent_signs.rs`, `browser_press.rs`, `made_up_people.rs`, and `by_hand.rs`
  and `parts_only.rs`. The last two stand in `native/crates/app/tests/it`, beside the lists that
  `native/scripts/by-hand` lowers, and are built here by their path; the app does not build them.

A new rule of this kind goes here only if it needs nothing but the files.
