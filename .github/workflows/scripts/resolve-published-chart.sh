#!/usr/bin/env bash
set -euo pipefail

RUN_ID="${1:?usage: $0 <run-id> <source-sha>}"
SOURCE_SHA="${2:?usage: $0 <run-id> <source-sha>}"
OUTPUT="${GITHUB_OUTPUT:-/dev/null}"

artifact="$(gh api --paginate "repos/$GITHUB_REPOSITORY/actions/runs/$RUN_ID/artifacts" \
  --jq '.artifacts[] | select(.name == "published-helm" and .expired == false) | .id')"
if [ -z "$artifact" ]; then
  echo 'The run published no chart.'
  exit 0
fi

receipt_dir="$(mktemp -d)"
trap 'rm -rf "$receipt_dir"' EXIT
gh run download "$RUN_ID" --repo "$GITHUB_REPOSITORY" --name published-helm --dir "$receipt_dir"
receipt="$receipt_dir/chart.json"

test "$(jq -er '.source_sha' "$receipt")" = "$SOURCE_SHA"
version="$(jq -er '.version' "$receipt")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
validated="$(jq -r '.validated_on_stand' "$receipt")"
[[ "$validated" == true || "$validated" == false ]]

printf 'version=%s\nvalidated=%s\n' "$version" "$validated" >> "$OUTPUT"
echo "The run published chart $version (validated on the stand: $validated)."
