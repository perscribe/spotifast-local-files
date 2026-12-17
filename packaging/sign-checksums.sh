#!/usr/bin/env bash
# Signs a release's checksums.txt the way the app's updater verifies it: a raw
# 64-byte Ed25519 signature over the file's exact bytes, in checksums.txt.sig.
#
#   UPDATE_SIGNING_KEY="$(cat key.pem)" packaging/sign-checksums.sh checksums.txt assets/update-public-key.hex
#
# The private key is a PKCS#8 PEM in UPDATE_SIGNING_KEY. It is never written to
# disk. The public key is the one the app carries: 32 bytes as 64 hex digits.
set -euo pipefail

manifest=$1
public_hex=$(tr -d '[:space:]' < "$2" | tr 'A-F' 'a-f')
key=${UPDATE_SIGNING_KEY:?UPDATE_SIGNING_KEY holds no key}
unset UPDATE_SIGNING_KEY

if [[ ! "$public_hex" =~ ^[0-9a-f]{64}$ ]]; then
  echo "$2 is not an Ed25519 public key as 64 hex digits" >&2
  exit 1
fi
# A public key in DER is this fixed prefix and the 32 bytes.
wanted=302a300506032b6570032100$public_hex
found=$(openssl pkey -pubout -outform DER <<< "$key" 2> /dev/null | od -An -v -tx1 | tr -d ' \n') || {
  echo 'UPDATE_SIGNING_KEY is not a usable PEM private key' >&2
  exit 1
}
if [ "$found" != "$wanted" ]; then
  echo "UPDATE_SIGNING_KEY does not match $2, so the app would refuse this signature" >&2
  exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
perl -e 'print pack "H*", shift' "$wanted" > "$work/public.der"
openssl pkeyutl -sign -rawin -inkey <(printf '%s\n' "$key") -in "$manifest" -out "$manifest.sig"
openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$work/public.der" -in "$manifest" -sigfile "$manifest.sig"
test "$(wc -c < "$manifest.sig")" -eq 64
