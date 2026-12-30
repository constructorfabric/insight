#!/usr/bin/env bash
set -euo pipefail
shopt -s nocasematch

pattern=$(git config --get hooks.privateRefPattern) || { [[ $? == 1 ]] && exit 0; exit 1; }
[[ -n "$pattern" ]] || exit 0
github='^((https?|ssh|git)://)?([^/@]+@)?(ssh\.)?github\.com[:/]'

github_only() {
    local url
    while IFS= read -r url; do
        [[ "$url" =~ $github ]] || return 1
    done
}

if [[ $# -eq 1 ]]; then
    urls=$(git remote -v | awk '$3 == "(push)" {print $2}')
    github_only <<< "$urls" || exit 0
    message=$(cat "$1")
    if [[ ${GIT_EDITOR:-} != : ]]; then
        cleanup=$(git config --default default --get commit.cleanup)
        if [[ $cleanup == scissors || $message == *'diff --git '* ]]; then
            message=$(sed '/^.* ------------------------ >8 ------------------------$/,$d' "$1")
        fi
        if [[ $cleanup == default || $cleanup == strip ]] &&
            ! git config --get-regexp '^core\.comment(char|string)$' '^auto$' >/dev/null; then
            message=$(git stripspace -s <<< "$message")
        fi
    fi
    grep -Ei -- "$pattern" <<< "$message" >/dev/null || {
        [[ $? -eq 1 ]] && exit 0
        exit 1
    }
else
    [[ $2 =~ $github ]] || exit 0
    tips=()
    exclude=(--not)
    while read -r _ tip _ old; do
        [[ $tip =~ ^0+$ ]] || tips+=("$tip")
        if [[ ! $old =~ ^0+$ ]] && git cat-file -e "$old^{commit}" 2>/dev/null; then
            exclude+=("$old")
        fi
    done
    (( ${#tips[@]} )) || exit 0

    remotes=$(git remote)
    while IFS= read -r remote; do
        [[ -n $remote ]] || continue
        urls=$(git remote get-url --all "$remote" && git remote get-url --push --all "$remote")
        github_only <<< "$urls" && exclude+=("--remotes=$remote")
    done <<< "$remotes"
    commit=$(git log -1 -i -E --no-show-signature --grep="$pattern" --format=%h \
        "${tips[@]}" "${exclude[@]}" --)
    [[ -n $commit ]] || exit 0
fi

echo "Private reference in commit ${commit:-message}. Use a GitHub issue number." >&2
exit 1
