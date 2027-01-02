#!/usr/bin/env bash
set -euo pipefail

priority_time() {
  local pin changed published
  pin="$(git log -1 --first-parent --format=%H --grep='^chore(release): umbrella' "$1" -- deploy/gitops/.insight-version)" || return 1
  [ -n "$pin" ] || return 0
  changed="$(git diff --no-renames --name-only "$pin" "$1" -- src/backend src/frontend src/ingestion charts/insight)" || return 1
  [ -n "$changed" ] || return 0

  published="$(git show -s --format=%ct "$pin")" || return 1
  echo "$(( published + 2 * 60 * 60 ))"
}

case "$1" in
  deadline) priority_time HEAD; exit 0 ;;
  wait) ;;
  *) exit 2 ;;
esac

actions="$GITHUB_API_URL/repos/$GITHUB_REPOSITORY/actions"
runs="$actions/workflows/build-images.yml/runs"
build_wait=$(( 75 * 60 ))
# The ruleset drops a merge group that has not answered 120 minutes after its creation.
if created="$(curl -fsS --max-time 15 -H "Authorization: Bearer $GH_TOKEN" \
    "$actions/runs/$GITHUB_RUN_ID" | jq -er '.created_at | fromdate')"; then
  limit=$(( created + 110 * 60 ))
else
  limit=$(( $(date +%s) + 60 * 60 ))
fi

set_deadline() {
  deadline=$(( $(date +%s) + build_wait ))
  [ "$deadline" -le "$limit" ] || deadline="$limit"
}

set_deadline
sha=
missing=0

build_status() {
  curl -fsS --max-time 15 -H "Authorization: Bearer $GH_TOKEN" \
    "$runs?event=push&branch=main&head_sha=$1" |
    jq -er '.workflow_runs | arrays |
      if length == 0 then "missing"
      elif all(.[]; .status == "completed") then "completed"
      else first(.[] | select(.status != "completed") | .id | numbers)
      end'
}

can_merge() {
  local tip priority_at run current
  if ! timeout 15 git fetch --quiet --no-tags origin refs/heads/main ||
     ! tip="$(git rev-parse --verify FETCH_HEAD)"; then
    echo "::warning::The fetch of main failed. Retry the release check."
    return 1
  fi
  if [ "$tip" != "$sha" ]; then
    priority_at="$(priority_time "$tip")" || return 1
    if [ -z "$priority_at" ] || [ "$(date +%s)" -lt "$priority_at" ]; then
      return 0
    fi
    sha="$tip"
    missing=0
    set_deadline
  fi

  if ! run="$(build_status "$sha")"; then
    echo "::warning::The build lookup failed. Retry the release check. sha=$sha"
    return 1
  fi
  case "$run" in
    missing)
      missing=$(( missing + 1 ))
      if [ "$missing" -le 3 ]; then
        echo "The merge group waits for the build to appear. sha=$sha"
        return 1
      fi
      echo "::warning::No push build appeared for main. sha=$sha"
      ;;
    completed) ;;
    *)
      missing=0
      echo "The merge group waits for the main release. run=$run sha=$sha"
      return 1
      ;;
  esac

  current="$(timeout 15 git ls-remote --exit-code origin refs/heads/main | cut -f1)" || return 1
  [ "$current" = "$sha" ]
}

while :; do
  if can_merge; then
    exit 0
  fi
  if [ "$(( deadline - $(date +%s) ))" -le 30 ]; then
    break
  fi
  sleep 30
done
echo "::warning::The release wait reached its limit. The merge group can proceed."
