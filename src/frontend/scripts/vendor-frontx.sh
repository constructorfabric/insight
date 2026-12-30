#!/usr/bin/env bash
# Copy the FrontX dashboard template into vendor/gears-frontx-templates/.
# Usage: scripts/vendor-frontx.sh <repo-url> <ref>
# Do not edit the copy. Commit a change to the fork branch, then run this script again.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 <repo-url> <ref>" >&2
  exit 2
fi
repo=$1
ref=$2

frontend=$(cd "$(dirname "$0")/.." && pwd)
dest="$frontend/vendor/gears-frontx-templates"
paths=(
  LICENSE
  NOTICE
  template-dashboard/package.json
  template-dashboard/package-lock.json
  template-dashboard/src-app/mfe_packages/dashboard
  template-dashboard/src-app/mfe_packages/widgets
)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

git -C "$work" init --quiet
git -C "$work" fetch --quiet --depth 1 "$repo" "$ref"
commit=$(git -C "$work" rev-parse FETCH_HEAD)

# Check for widget dependency downgrades before removing the current copy.
lock=template-dashboard/package-lock.json
if [[ -f "$dest/$lock" ]]; then
  git -C "$work" show "$commit:$lock" | node -e '
    const read = file => JSON.parse(require("fs").readFileSync(file)).packages;
    const locks = [read(process.argv[1]), read(0)];
    for (const name of ["markdown-it", "linkify-it"]) {
      const [from, to] = locks.map(lock => lock["node_modules/" + name]?.version);
      if (from && to && to.localeCompare(from, "en", { numeric: true }) < 0)
        throw new Error(name + " would drop from " + from + " to " + to + ". Update the template fork first.");
    }
  ' "$dest/$lock"
fi

rm -rf "$dest"
mkdir -p "$dest"
git -C "$work" archive "$commit" -- "${paths[@]}" |
  tar -x -C "$dest" --exclude='*.test.*'

printf 'repo: %s\nref: %s\ncommit: %s\n' "$repo" "$ref" "$commit" >"$dest/SOURCE"
echo "Copied $repo $ref ($commit) to $dest. Run pnpm install to link the copy again."
