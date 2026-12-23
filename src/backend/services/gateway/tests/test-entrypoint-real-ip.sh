#!/bin/sh
set -eu

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
entrypoint="$here/../docker-entrypoint.sh"
routegen_bin="$here/../../../target/debug/routegen"
routes_fixture="$here/../../../tools/routegen/tests/fixtures/full.routes.yaml"

if [ ! -x "$routegen_bin" ]; then
    echo "build routegen first: cargo build -p routegen --manifest-path src/backend/Cargo.toml" >&2
    exit 1
fi

workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT

stubdir="$workdir/bin"
globdir="$workdir/cwd"
errfile="$workdir/entrypoint.err"
mkdir -p "$stubdir" "$globdir"
: > "$globdir/decoy-file"
: > "$globdir/10.0.0.0"
ln -s "$routegen_bin" "$stubdir/routegen"

cat > "$stubdir/openresty" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$stubdir/openresty"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

run_entrypoint() {
    cidr_list=$1
    rm -f "$workdir/nginx.conf"
    : > "$errfile"
    (
        cd "$globdir"
        PATH="$stubdir:$PATH" \
        GATEWAY_ROUTES_FILE="$routes_fixture" \
        GATEWAY_NGINX_CONF="$workdir/nginx.conf" \
        GATEWAY_VALIDATE_ONLY=1 \
        GATEWAY_SET_REAL_IP_FROM="$cidr_list" \
        sh "$entrypoint"
    ) >"$workdir/entrypoint.out" 2>"$errfile"
}

expect_success_cidrs() {
    name=$1
    shift
    if ! run_entrypoint "$1"; then
        fail "$name: entrypoint failed: $(cat "$errfile")"
    fi
    shift
    conf=$(cat "$workdir/nginx.conf")
    for cidr in "$@"; do
        case "$conf" in
            *"set_real_ip_from $cidr;"*) ;;
            *) fail "$name: nginx.conf missing set_real_ip_from $cidr;" ;;
        esac
    done
}

expect_reject_star() {
    name=$1
    cidr_list=$2
    if run_entrypoint "$cidr_list"; then
        fail "$name: entrypoint accepted $cidr_list"
    fi
    err=$(cat "$errfile")
    case "$err" in
        *'"*"'*) ;;
        *) fail "$name: rejection did not name the literal star: $err" ;;
    esac
    case "$err" in
        *decoy-file*) fail "$name: entrypoint globbed star into decoy-file: $err" ;;
    esac
}

expect_success_cidrs 'single CIDR' '10.0.0.0/8' '10.0.0.0/8'

expect_success_cidrs 'comma-separated CIDRs' '10.0.0.0/8,192.168.0.0/16' \
    '10.0.0.0/8' '192.168.0.0/16'

expect_success_cidrs 'empty segments' '10.0.0.0/8,,192.168.0.0/16,' \
    '10.0.0.0/8' '192.168.0.0/16'

expect_reject_star 'glob star is rejected and not expanded' '*'

expect_reject_star 'glob star after a CIDR is rejected and not expanded' '10.0.0.0/8,*'

echo "ok: entrypoint splits GATEWAY_SET_REAL_IP_FROM on commas without globbing"
