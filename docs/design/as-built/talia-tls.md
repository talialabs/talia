# talia-tls

Which certificates a client of talia that leaves this machine trusts: the
system's and, added to them, those of the file `NODE_EXTRA_CA_CERTS` names, as
upstream's server (Node) has it.

## What exists

- `load()` reads once, at the start of the server; `client_config()` is what
  every client is built with, `client_config_or_none()` for one that also speaks
  plain HTTP.
- The file is read as Node reads it: certificates in PEM up to the first that is
  broken, other blocks and text passed over, a warning when not all of it could
  be read, and the server goes on. Only a regular file of at most 8 MiB. Why it
  failed is said in fixed words: a parser's own can hold a line of a key.
- `sort.rs`: what each certificate may do, which webpki asks of no root. An
  authority that signed itself (CA, may sign certificates, for servers)
  vouches for others. A certificate that signed itself and may be a server's is
  trusted where a server shows exactly it, for nothing else. An authority that
  another signed only completes the way to a root, of the file or of the
  system (a server that forgets to send it is then trusted). Any other is
  named in a warning with the reason, and so is a file that holds none.
- `verify.rs`: the system's roots decide first, by rustls's own verifier. Only
  what they refuse is asked again with the file's authorities that others
  signed, and then held against the file: dates and the root's path length at
  the time of the connection, the key usage of the server and of every authority
  on the way, and always the host's name. Nothing turns a check off.
- `talia-source-rules` fails a client that builds roots, a configuration or a
  check of its own, and a dependency that is such a client.

## Differences: talia refuses more

- A certificate without a subject alternative name (rustls). Node falls back to
  the common name for DNS names.
- A server's certificate that says it is an authority and that another signed.
- An authority without a signature of its own (cross-signed only), one of an
  old version that a server shows as its own, one with a critical extension
  outside the usual ones.
- A root signed with a hash its curve does not go with (P-384 with SHA-512), or
  with critical policy limits.
- A root's path length counts self-issued authorities too.
- A block labelled `X509 CERTIFICATE` is not read.

## Differences: elsewhere

- Where a server's chain can be completed in several ways, talia takes any that
  holds; Node picks one by name and does not go back.
- An authority among the *system's* roots is held to no path length or date of
  its own (webpki asks a root nothing), with the variable or without.
- `SSL_CERT_FILE` and `SSL_CERT_DIR` still replace the system's certificates;
  Node ignores them.
- A service sees the variable only if it is in `<base dir>/service.env`; a
  terminal's export does not reach it (upstream's server does not take it from
  the login shell either). `talia service` says so.

## Proof

`tests/oracle/certificates.sh` makes authorities, their limits and the servers
under them, and records what upstream's Node says of each server with each file
(`tests/fixtures/node.json`); the tests ask `talia-tls` the same and get the
same answer for every pair.
