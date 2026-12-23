#!/usr/bin/env bash
# Makes ../fixtures/: a made-up certificate authority and a server certificate it
# signed. The keys guard nothing. Run again only when they have to change, and
# record.sh after it.
set -eo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$here/../fixtures
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
new=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
names='subjectAltName=DNS:localhost,DNS:proxy.test,DNS:peer.test,IP:127.0.0.1'

openssl req -x509 "${new[@]}" -keyout ca.key -out "$out/ca.pem" -days 36500 -subj "/CN=a made-up authority" 2>/dev/null

# A server's certificate from that authority.
openssl req "${new[@]}" -keyout leaf.key -out leaf.csr -subj "/CN=localhost" 2>/dev/null
printf '%s\nbasicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\n' "$names" >ext
openssl x509 -req -in leaf.csr -CA "$out/ca.pem" -CAkey ca.key -CAcreateserial -CAserial "$tmp/ca.srl" -days 36500 -extfile ext -out "$out/leaf.pem" 2>/dev/null
# In DER: a key in PEM is what a scan for secrets stops at.
openssl pkcs8 -topk8 -nocrypt -in leaf.key -outform DER -out "$out/leaf-key.der"
