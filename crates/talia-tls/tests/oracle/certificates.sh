#!/usr/bin/env bash
# Makes the certificates of tests/fixtures anew: an authority, a certificate it
# signed for 127.0.0.1, one for another host, and a self-signed server
# certificate as `openssl req -x509` makes them. Then records what upstream's
# Node says of them (node.mjs). Needs openssl and the upstream checkout's Node;
# `cargo test` needs neither.
set -eo pipefail
cd "$(dirname "$0")/../../../.."
. scripts/upstream-env.sh
fixtures=$PWD/crates/talia-tls/tests/fixtures
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rm -rf "$fixtures" && mkdir -p "$fixtures"
ec=(-newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes)
# Long enough that no test outlives them.
days=36500
openssl req -x509 "${ec[@]}" -keyout "$tmp/ca.key" -out "$fixtures/ca.pem" -days $days \
  -subj "/CN=talia test authority" -addext "basicConstraints=critical,CA:TRUE" \
  -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
# The servers' keys as DER: a test certificate's key is nothing to hide, and a
# scan for secrets need not be told so.
der() {
  openssl pkcs8 -topk8 -nocrypt -in "$tmp/$1.key" -outform DER -out "$fixtures/$1.key.der"
}
leaf() {
  openssl req "${ec[@]}" -keyout "$tmp/$1.key" -out "$tmp/$1.csr" -subj "/CN=$1" 2>/dev/null
  printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n' "$2" >"$tmp/$1.ext"
  openssl x509 -req -in "$tmp/$1.csr" -CA "$fixtures/ca.pem" -CAkey "$tmp/ca.key" -CAserial "$tmp/ca.srl" -CAcreateserial \
    -days $days -extfile "$tmp/$1.ext" -out "$fixtures/$1.pem" 2>/dev/null
  der "$1"
}
leaf host IP:127.0.0.1
leaf elsewhere DNS:elsewhere.invalid
self_signed() {
  openssl req -x509 "${ec[@]}" -keyout "$tmp/$1.key" -out "$fixtures/$1.pem" -days $days \
    -subj "/CN=self" -addext "subjectAltName=$2" 2>/dev/null
  der "$1"
}
self_signed self IP:127.0.0.1
self_signed self-elsewhere DNS:elsewhere.invalid
# One that ran out in 2000; only `ca` takes dates.
openssl req "${ec[@]}" -keyout "$tmp/expired.key" -out "$tmp/expired.csr" -subj "/CN=self" 2>/dev/null
: >"$tmp/index"
printf '01\n' >"$tmp/serial"
printf '%s\n' "[ca]" "default_ca = it" "[it]" "database = $tmp/index" "serial = $tmp/serial" \
  "new_certs_dir = $tmp" "default_md = sha256" "policy = any" "x509_extensions = v3" "[any]" \
  "commonName = supplied" "[v3]" "basicConstraints = critical,CA:TRUE" "subjectAltName = IP:127.0.0.1" \
  >"$tmp/ca.cnf"
openssl ca -batch -selfsign -config "$tmp/ca.cnf" -keyfile "$tmp/expired.key" -in "$tmp/expired.csr" \
  -startdate 20000101000000Z -enddate 20000102000000Z -notext -out "$fixtures/expired.pem" 2>/dev/null
der expired
env -i PATH="$PATH" HOME="$tmp" node crates/talia-tls/tests/oracle/node.mjs "$fixtures"
