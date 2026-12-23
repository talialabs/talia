# talia-source-rules

Tests that only read the source of the other crates. No dependencies, so it
compiles in seconds; `~/talia-restart/bin/final` runs it before anything is
pushed, and `scripts/check-changed.sh` before the other tests.

- `tests/it/defaults.rs`: which port methods (traits in `talia-kernel`) a
  service still leaves at the trait's default. The allow-list is `KNOWN` there.
- `tests/it/certificates.rs`: every client in `crates/*/src` takes what it trusts
  from `talia_tls`, so that `NODE_EXTRA_CA_CERTS` reaches it. Outside that crate
  and test modules nothing builds roots, a configuration or a check of its own.

A new rule of this kind goes here only if it needs nothing but the files.
