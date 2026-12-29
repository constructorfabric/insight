#!/usr/bin/env bash
set -euo pipefail

pin="$(git log -1 --first-parent --format=%H --grep='^chore(release): umbrella' HEAD -- deploy/gitops/.insight-version)"
if [ -z "$pin" ]; then
  exit 0
fi
changed="$(git diff --no-renames --name-only "$pin" HEAD -- src/backend src/frontend src/ingestion charts/insight)"
[ -n "$changed" ] || exit 0

published="$(git show -s --format=%ct "$pin")"
priority_at=$(( published + 2 * 60 * 60 ))
case "$1" in
  deadline) echo "$priority_at"; exit 0 ;;
  wait) ;;
  *) exit 2 ;;
esac

if [ "$(date +%s)" -lt "$priority_at" ]; then
  exit 0
fi

sha="$(git rev-parse HEAD)"
runs="$GITHUB_API_URL/repos/$GITHUB_REPOSITORY/actions/workflows/build-images.yml/runs"
deadline=$(( $(date +%s) + 60 * 60 ))
while [ "$(( deadline - $(date +%s) ))" -ge 15 ]; do
  response="$(curl -fsS --max-time 15 -H "Authorization: Bearer $GH_TOKEN" \
    "$runs?event=push&branch=main&head_sha=$sha")"
  run="$(jq -er '[.workflow_runs[] | select(.status != "completed")][0].id // 0' <<< "$response")"
  if [ "$run" = 0 ]; then
    exit 0
  fi
  if [ "$(( deadline - $(date +%s) ))" -lt 30 ]; then
    break
  fi
  echo "The merge group waits for the main release. run=$run sha=$sha"
  sleep 30
done
echo "::warning::The release wait reached 60 minutes. The merge group can proceed."
