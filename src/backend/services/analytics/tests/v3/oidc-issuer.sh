#!/usr/bin/env bash
# Sourced: a gateway JWT issuer for the live tests, served by oidc-stub.py.
#
#   oidc_issuer_start <dir> <port>     keys, TLS cert, stub; sets OIDC_ISSUER_PID
#   oidc_issuer_config <dir> <port> <config> <out>
#                                      a copy of <config> that trusts the stub
#   oidc_issuer_mint <dir> <port> <sub> <tenant> <sub_type> [<scopes>]
#                                      print a signed gateway JWT
#   oidc_issuer_stop                   stop the stub

OIDC_STUB="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/oidc-stub.py"
OIDC_ISSUER_PID=""

oidc_issuer_start() {
  local dir="$1" port="$2"
  cat >"${dir}/openssl.cnf" <<'CNF'
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = 127.0.0.1
[v3]
subjectAltName = IP:127.0.0.1
extendedKeyUsage = serverAuth
CNF
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
    -pkeyopt ec_param_enc:named_curve -out "${dir}/signing.pem" 2>/dev/null
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 \
    -pkeyopt ec_param_enc:named_curve -out "${dir}/tls.key" 2>/dev/null
  openssl req -new -x509 -key "${dir}/tls.key" -out "${dir}/tls.crt" \
    -days 1 -config "${dir}/openssl.cnf"

  python3 "${OIDC_STUB}" serve "${dir}" "${port}" &
  OIDC_ISSUER_PID=$!
  for _ in $(seq 1 50); do
    if curl --silent --output /dev/null --max-time 1 --cacert "${dir}/tls.crt" \
      "https://127.0.0.1:${port}/.well-known/jwks.json"; then
      return 0
    fi
    sleep 0.1
  done
  echo "  the OIDC stub did not come up on :${port}" >&2
  return 1
}

# The committed config trusts a placeholder issuer; the copy trusts the stub and its CA.
oidc_issuer_config() {
  local dir="$1" port="$2" config="$3" out="$4"
  awk -v issuer="https://127.0.0.1:${port}" -v ca="${dir}/tls.crt" '
    { gsub("https://gateway.invalid", issuer); print }
    /^      http_client:$/ { print "        custom_ca_certificate_paths: [\"" ca "\"]" }
  ' "${config}" >"${out}"
}

oidc_issuer_mint() {
  python3 "${OIDC_STUB}" mint "$@"
}

oidc_issuer_stop() {
  if [[ -n "${OIDC_ISSUER_PID}" ]]; then
    kill "${OIDC_ISSUER_PID}" 2>/dev/null || true
    wait "${OIDC_ISSUER_PID}" 2>/dev/null || true
  fi
  OIDC_ISSUER_PID=""
}
