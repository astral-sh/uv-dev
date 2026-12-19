#!/bin/sh
# Create short-lived credentials for an isolated benchmark. Never install the CA.
set -eu
umask 077
mkdir "$1"
cd "$1"
openssl req -new -x509 -newkey rsa:2048 -nodes -sha256 -days 2 \
    -keyout ca.key -out ca.pem -subj "/CN=uv benchmark CA" \
    -addext "basicConstraints=critical,CA:TRUE,pathlen:0" \
    -addext "keyUsage=critical,keyCertSign,cRLSign"
cat > extensions <<'END'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectAltName=DNS:pypi.org,DNS:files.pythonhosted.org,DNS:github.com,DNS:api.github.com,DNS:raw.githubusercontent.com
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid,issuer
END
openssl req -new -newkey rsa:2048 -nodes -sha256 -subj "/CN=uv replay" -out leaf.csr -keyout key
openssl x509 -req -in leaf.csr -CA ca.pem -CAkey ca.key -set_serial 2 \
    -days 2 -sha256 -extfile extensions -out cert
rm ca.key
