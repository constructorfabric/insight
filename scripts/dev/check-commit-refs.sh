set -euo pipefail
shopt -s nocasematch

pattern=$(git config --get hooks.privateRefPattern) || { [[ $? == 1 ]] && exit 0; exit 1; }
[[ -n "$pattern" ]] || exit 0
github='^((https?|ssh|git)://)?([^/@]+@)?(ssh\.)?github\.com[:/]'

if [[ $# -eq 1 ]]; then
    urls=$(git remote -v | awk '$3 == "(push)" {print $2}')
    [[ -n "$urls" ]] || exit 0
    while read -r url; do
        [[ "$url" =~ $github ]] || exit 0
    done <<< "$urls"
    message=$(sed '/^.* ------------------------ >8 ------------------------$/,$d' "$1" | git stripspace -s)
    grep -Ei -- "$pattern" <<< "$message" >/dev/null || {
        [[ $? -eq 1 ]] && exit 0
        exit 1
    }
else
    [[ ${PRE_COMMIT_REMOTE_URL:-} =~ $github ]] || exit 0
    tip=${PRE_COMMIT_TO_REF:-${PRE_COMMIT_LOCAL_BRANCH:?}}
    commit=$(git log -1 -i -E --no-show-signature --grep="$pattern" --format=%h \
        "${PRE_COMMIT_FROM_REF:+$PRE_COMMIT_FROM_REF..}$tip" --not --remotes="${PRE_COMMIT_REMOTE_NAME:?}" --)
    [[ -n "$commit" ]] || exit 0
fi

echo "Private reference in commit ${commit:-message}. Use a GitHub issue number." >&2
exit 1
