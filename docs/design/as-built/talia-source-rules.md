# talia-source-rules

Tests that only read the source of the other crates. No dependencies, so it
compiles in seconds; `~/talia-restart/bin/final` runs it before anything is
pushed, and `scripts/check-changed.sh` before the other tests.

- `tests/it/defaults.rs`: which port methods (traits in `talia-kernel`) a
  service still leaves at the trait's default. The allow-list is `KNOWN` there.

A new rule of this kind goes here only if it needs nothing but the files.
