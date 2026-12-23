#!/usr/bin/env bash
# Makes tls/leaf.der and tls/leaf-key.der: a certificate for 127.0.0.1, signed by
# an authority that is thrown away at once, so that nothing trusts it. The key
# guards nothing. And tls/self.der with tls/self-key.der: one that signed itself,
# as `openssl req -x509` makes them.
set -eo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
new=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
openssl req -x509 "${new[@]}" -keyout ca.key -out ca.pem -days 36500 -subj "/CN=a test authority nobody trusts"
openssl req "${new[@]}" -keyout leaf.key -out leaf.csr -subj "/CN=127.0.0.1"
printf 'subjectAltName=IP:127.0.0.1\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' >ext
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 36500 -extfile ext \
  -outform DER -out "$here/tls/leaf.der"
openssl pkcs8 -topk8 -nocrypt -in leaf.key -outform DER -out "$here/tls/leaf-key.der"
openssl req -x509 "${new[@]}" -keyout self.key -outform DER -out "$here/tls/self.der" -days 36500 \
  -subj "/CN=127.0.0.1" -addext subjectAltName=IP:127.0.0.1
openssl pkcs8 -topk8 -nocrypt -in self.key -outform DER -out "$here/tls/self-key.der"
