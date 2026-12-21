#!/bin/sh
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
entrypoint="$here/../docker-entrypoint.sh"

workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT

stubdir="$workdir/bin"
argsfile="$workdir/routegen.args"
routes="$workdir/routes.yaml"
globdir="$workdir/cwd"
mkdir -p "$stubdir" "$globdir"
: > "$routes"
: > "$globdir/decoy-file"
: > "$globdir/10.0.0.0"

cat > "$stubdir/routegen" <<EOF
#!/bin/sh
printf '%s\n' "\$@" > "$argsfile"
EOF
chmod +x "$stubdir/routegen"

cat > "$stubdir/openresty" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$stubdir/openresty"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

cidrs_from_args() {
    awk '
        $0 == "--set-real-ip-from" { take = 1; next }
        take { print; take = 0 }
    ' "$argsfile"
}

run_entrypoint() {
    cidr_list=$1
    rm -f "$argsfile"
    (
        cd "$globdir"
        PATH="$stubdir:$PATH" \
        GATEWAY_ROUTES_FILE="$routes" \
        GATEWAY_NGINX_CONF="$workdir/nginx.conf" \
        GATEWAY_VALIDATE_ONLY=1 \
        GATEWAY_SET_REAL_IP_FROM="$cidr_list" \
        sh "$entrypoint" >/dev/null
    )
}

expect_cidrs() {
    name=$1
    expected=$2
    actual=$(cidrs_from_args)
    if [ "$actual" != "$expected" ]; then
        fail "$name: got [$actual] want [$expected]"
    fi
}

run_entrypoint '10.0.0.0/8'
expect_cidrs 'single CIDR' '10.0.0.0/8'

run_entrypoint '10.0.0.0/8,192.168.0.0/16'
expect_cidrs 'comma-separated CIDRs' '10.0.0.0/8
192.168.0.0/16'

run_entrypoint '10.0.0.0/8,,192.168.0.0/16,'
expect_cidrs 'empty segments' '10.0.0.0/8
192.168.0.0/16'

run_entrypoint '*'
expect_cidrs 'glob star stays a literal CIDR token' '*'

run_entrypoint '10.0.0.0/8,*'
expect_cidrs 'glob star after a CIDR stays literal' '10.0.0.0/8
*'

echo "ok: entrypoint splits GATEWAY_SET_REAL_IP_FROM on commas without globbing"
