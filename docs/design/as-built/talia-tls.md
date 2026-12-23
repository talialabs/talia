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
  be read, and the server goes on.
- A listed certificate that a server presents as its own is accepted when it is
  in date and names the host, though it says it may issue others (`listed.rs`):
  `openssl req -x509` makes such certificates and Node takes them.
- Nothing turns a check off.
- `talia-source-rules` fails a client that builds its own roots.

## Differences

- A certificate without a subject alternative name is refused (rustls). Node
  falls back to the common name for DNS names.
- A block labelled `X509 CERTIFICATE` is not read.
- `SSL_CERT_FILE` and `SSL_CERT_DIR` still replace the system's certificates;
  Node ignores them.
- A service sees the variable only if it is in `<base dir>/service.env`; a
  terminal's export does not reach it (upstream's server does not take it from
  the login shell either).

## Proof

`tests/oracle/certificates.sh` makes certificates and records what upstream's
Node says of each server with each file (`tests/fixtures/node.json`); the tests
ask `talia-tls` the same.
