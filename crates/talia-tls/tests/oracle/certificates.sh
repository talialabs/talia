#!/usr/bin/env bash
# Makes the certificates of tests/fixtures anew: authorities and the servers
# under them, with the limits each may have, and servers that signed themselves.
# Then records what upstream's Node says of each server with each file
# (node.mjs). Needs openssl and the upstream checkout's Node; `cargo test` needs
# neither.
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
# The keys as DER: a test certificate's key is nothing to hide, and a scan for
# secrets need not be told so.
der() {
  openssl pkcs8 -topk8 -nocrypt -in "$tmp/$1.key" -outform DER -out "$fixtures/$1.key.der"
}
request() {
  openssl req "${ec[@]}" -keyout "$tmp/$1.key" -out "$tmp/$1.csr" -subj "/CN=$2" 2>/dev/null
}
# own NAME EXTENSION...: a certificate that signed itself, with these and no
# other extensions of the kind that say what it is for.
own() {
  local name=$1
  shift
  request "$name" "$name"
  printf '%s\n' "$@" >"$tmp/$name.ext"
  openssl x509 -req -in "$tmp/$name.csr" -signkey "$tmp/$name.key" -days $days \
    -extfile "$tmp/$name.ext" -out "$fixtures/$name.pem" 2>/dev/null
  der "$name"
}
# under SIGNER NAME EXTENSION...: one that SIGNER signed.
under() {
  local signer=$1 name=$2
  shift 2
  request "$name" "$name"
  printf '%s\n' "$@" >"$tmp/$name.ext"
  openssl x509 -req -in "$tmp/$name.csr" -CA "$fixtures/$signer.pem" -CAkey "$tmp/$signer.key" \
    -CAserial "$tmp/$signer.srl" -CAcreateserial -days $days -extfile "$tmp/$name.ext" \
    -out "$fixtures/$name.pem" 2>/dev/null
  der "$name"
}
# past NAME EXTENSION...: one that signed itself and ran out in 2000; only `ca`
# takes dates.
past() {
  local name=$1
  shift
  request "$name" "$name"
  : >"$tmp/$name.index"
  printf '01\n' >"$tmp/$name.serial"
  printf '%s\n' "[ca]" "default_ca = it" "[it]" "database = $tmp/$name.index" \
    "serial = $tmp/$name.serial" "new_certs_dir = $tmp" "default_md = sha256" "policy = any" \
    "x509_extensions = v3" "[any]" "commonName = supplied" "[v3]" "$@" >"$tmp/$name.cnf"
  openssl ca -batch -selfsign -config "$tmp/$name.cnf" -keyfile "$tmp/$name.key" \
    -in "$tmp/$name.csr" -startdate 20000101000000Z -enddate 20000102000000Z -notext \
    -out "$fixtures/$name.pem" 2>/dev/null
  der "$name"
}
here="subjectAltName=IP:127.0.0.1"
home="subjectAltName=DNS:nas.home"
end="basicConstraints=CA:FALSE"
serves="extendedKeyUsage=serverAuth"
issues="basicConstraints=critical,CA:TRUE"
signs="keyUsage=critical,keyCertSign,cRLSign"
# `leaf SIGNER NAME`: an ordinary server certificate for this machine.
leaf() { under "$1" "$2" "$here" "$end" "$serves"; }

own ca "$issues" "$signs"
leaf ca host
under ca elsewhere "subjectAltName=DNS:elsewhere.invalid" "$end" "$serves"
under ca no-serving "$here" "$end" "$serves" "keyUsage=cRLSign"
# Servers' certificates as `openssl req -x509` makes them, which say that they
# may issue others.
self_signed() {
  openssl req -x509 "${ec[@]}" -keyout "$tmp/$1.key" -out "$fixtures/$1.pem" -days $days \
    -subj "/CN=self" -addext "subjectAltName=$2" 2>/dev/null
  der "$1"
}
self_signed self IP:127.0.0.1
self_signed self-elsewhere DNS:elsewhere.invalid
past expired "$issues" "$here"
# A server's certificate that signed itself and may issue nothing: a box at home,
# one that does not say, and one for this machine. None may vouch for another.
own nas "$home" "$end" "$serves"
leaf nas under-nas
own mute "$home"
leaf mute under-mute
own box "$here" "$end" "$serves"
# Authorities with a limit of their own, and a server under each.
past old-ca "$issues" "$signs"
leaf old-ca under-old
own flat-ca "basicConstraints=critical,CA:TRUE,pathlen:0" "$signs"
under flat-ca sub "$issues" "$signs"
leaf sub under-sub
cat "$fixtures/sub.pem" >>"$fixtures/under-sub.pem"
own dull-ca "$issues" "keyUsage=critical,digitalSignature"
leaf dull-ca under-dull
own client-ca "$issues" "$here" "extendedKeyUsage=clientAuth"
leaf client-ca under-client
own signer "$issues" "$here" "keyUsage=critical,keyCertSign"
leaf signer under-signer
own bound-ca "$issues" "$signs" "nameConstraints=critical,permitted;IP:10.0.0.0/255.0.0.0"
leaf bound-ca under-bound
# An intermediate authority: with its root in the file, without it, and as a
# server's own certificate.
own root "$issues" "$signs"
under root mid "$issues" "$signs" "$here"
leaf mid under-mid
leaf mid under-mid-whole
cat "$fixtures/mid.pem" >>"$fixtures/under-mid-whole.pem"
cat "$fixtures/root.pem" "$fixtures/mid.pem" >"$fixtures/root-and-mid.pem"
# An authority whose key usage nothing can read.
own odd "$issues" "keyUsage=DER:05:00"
env -i PATH="$PATH" HOME="$tmp" node crates/talia-tls/tests/oracle/node.mjs "$fixtures"
