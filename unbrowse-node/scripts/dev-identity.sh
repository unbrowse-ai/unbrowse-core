#!/bin/sh
# Make the self-signed "Unbrowse Node Dev" code-signing identity in the login keychain, once per machine.
# It is for dev builds on this machine only: it is never trusted by anyone else and never signs a release.
set -e
if security find-identity -p codesigning | grep -q '"Unbrowse Node Dev"'; then echo "already there"; exit 0; fi
dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
cat > "$dir/cert.cnf" <<'CNF'
[req]
distinguished_name=dn
x509_extensions=ext
prompt=no
[dn]
CN=Unbrowse Node Dev
[ext]
basicConstraints=critical,CA:false
keyUsage=critical,digitalSignature
extendedKeyUsage=critical,codeSigning
CNF
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -keyout "$dir/key.pem" -out "$dir/cert.pem" -config "$dir/cert.cnf" 2>/dev/null
pass=$(openssl rand -hex 12)
openssl pkcs12 -export -legacy -inkey "$dir/key.pem" -in "$dir/cert.pem" -out "$dir/id.p12" -passout "pass:$pass" -name "Unbrowse Node Dev" 2>/dev/null \
  || openssl pkcs12 -export -inkey "$dir/key.pem" -in "$dir/cert.pem" -out "$dir/id.p12" -passout "pass:$pass" -name "Unbrowse Node Dev"
security import "$dir/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" -P "$pass" -T /usr/bin/codesign
echo "made. The first signing asks for your login password once: choose Always Allow."
