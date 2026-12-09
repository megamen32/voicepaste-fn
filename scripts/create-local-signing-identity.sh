#!/usr/bin/env bash
# Create a stable, local code-signing identity for VoicePaste.
#
# macOS ties Accessibility and Input Monitoring grants to the code signature.
# Ad-hoc signatures hash the exact binary, so every rebuild leaves a switch
# that looks enabled but only authorises the previous build. A stable
# self-signed certificate keeps the TCC requirement identical across builds.
#
# The key goes into the login keychain and is trusted for code signing only.
# Run once; the local installer does it automatically. Pass an identity name
# or set VOICEPASTE_SIGN_IDENTITY to use a different one.
set -euo pipefail

NAME="${1:-${VOICEPASTE_SIGN_IDENTITY:-VoicePaste Local Signing}}"

identity_exists() {
  security find-identity -v -p codesigning | grep -Fq "\"$NAME\""
}

if identity_exists; then
  echo "Local signing identity already present: $NAME"
  exit 0
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/voicepaste-signing.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
umask 077
KEYCHAIN="${VOICEPASTE_KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}"

cat > "$WORK/openssl.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = $NAME
[v3]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
EOF

openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
  -keyout "$WORK/key.pem" -out "$WORK/cert.pem" \
  -config "$WORK/openssl.cnf" >/dev/null 2>&1

# macOS `security import` reads the older PKCS#12 encryption. OpenSSL 3+ needs
# `-legacy` for it, while LibreSSL writes a compatible file without the flag.
if ! openssl pkcs12 -export -legacy -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
  -out "$WORK/identity.p12" -passout pass:voicepaste -name "$NAME" >/dev/null 2>&1; then
  openssl pkcs12 -export -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
    -out "$WORK/identity.p12" -passout pass:voicepaste -name "$NAME" >/dev/null 2>&1
fi

# -T limits private-key access to codesign so builds do not prompt.
security import "$WORK/identity.p12" -k "$KEYCHAIN" -P voicepaste \
  -T /usr/bin/codesign >/dev/null
security add-trusted-cert -r trustRoot -p codeSign -k "$KEYCHAIN" "$WORK/cert.pem"

if ! identity_exists; then
  echo "Could not create the local signing identity '$NAME'." >&2
  exit 1
fi
echo "Created local code-signing identity: $NAME"
