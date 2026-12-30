"""Write one digest per release of constructorfabric/insight: every change since
the previous release, with its PR description."""

import argparse
import concurrent.futures
import datetime as dt
import json
import pathlib
import re
import subprocess
import sys
from collections.abc import Iterator
from typing import NotRequired, TypedDict

REPO = "constructorfabric/insight"
CHART = re.compile(r"^chore\(release\): umbrella (\S+) \(build [\d.]+-([0-9a-f]{7,})")
NUMBER = re.compile(r"\(#(\d+)\)|^Merge pull request #(\d+)", re.MULTILINE)
SUBJECT = re.compile(r"^(?P<type>[a-z]+)(?:\((?P<scope>[^)]*)\))?!?: ")
READ_BODY = {"feat", "fix", "perf", "revert", "other"}
CUT = re.compile(r"^\*\*(Verified|Size)\b|^## (Test|Verif)", re.MULTILINE)
NOISE = re.compile(
    r"<!-- CURSOR_SUMMARY -->.*?<!-- /CURSOR_SUMMARY -->|<!--.*?-->|!\[[^\]]*\]\([^)]*\)|\n{3,}", re.DOTALL
)


class Commit(TypedDict):
    sha: str
    when: dt.datetime
    subject: str
    type: NotRequired[str]


class PullRequest(TypedDict):
    url: str
    title: str
    body: str | None
    mergeCommit: dict[str, str] | None


def run(*cmd: str, cwd: str | None = None) -> str:
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=True).stdout


def commits(clone: str, rng: str) -> Iterator[Commit]:
    out = run("git", "log", "--first-parent", "--reverse", "--format=%H%x1f%cI%x1f%s", rng, cwd=clone)
    for line in out.splitlines():
        sha, when, subject = line.split("\x1f")
        yield {"sha": sha, "when": dt.datetime.fromisoformat(when).astimezone(dt.UTC), "subject": subject}


def normalized(title: str) -> str:
    return re.sub(r"\s*\(#\d+\)", "", title).strip().lower()


def numbers_in(subject: str) -> list[int]:
    return [int(a or b) for a, b in NUMBER.findall(subject)]


def query(numbers: list[int]) -> dict[int, PullRequest]:
    owner, name = REPO.split("/")
    fields = " ".join(f"p{n}: pullRequest(number: {n}) {{ url title body mergeCommit {{ oid }} }}" for n in numbers)
    done = subprocess.run(
        ["gh", "api", "graphql", "-f", f'query={{ repository(owner: "{owner}", name: "{name}") {{ {fields} }} }}'],
        capture_output=True,
        check=False,
        text=True,
    )
    answer = json.loads(done.stdout or "{}")
    found = (answer.get("data") or {}).get("repository")
    failed = [e["message"] for e in answer.get("errors", []) if e.get("type") != "NOT_FOUND"]
    if not found or failed:
        sys.exit(f"gh could not read pull requests of {REPO}: {'; '.join(failed) or done.stderr.strip()}")
    return {int(key[1:]): pr for key, pr in found.items() if pr}


def pull_requests(items: list[Commit]) -> dict[int, PullRequest]:
    numbers = sorted(set(numbers_in("\n".join(c["subject"] for c in items))))
    batches = [numbers[i : i + 40] for i in range(0, len(numbers), 40)]
    found: dict[int, PullRequest] = {}
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for part in pool.map(query, batches):
            found.update(part)
    return found


def describe(clone: str, commit: Commit, prs: dict[int, PullRequest]) -> tuple[str | None, str]:
    for number in reversed(numbers_in(commit["subject"])):
        pr = prs.get(number)
        if pr and (
            normalized(pr["title"]) == normalized(commit["subject"])
            or (pr["mergeCommit"] or {}).get("oid") == commit["sha"]
        ):
            return pr["url"], pr["body"] or ""
    return None, run("git", "log", "-1", "--format=%b", commit["sha"], cwd=clone)


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--clone", required=True, help="local clone of the product repo, already fetched")
    p.add_argument("--since", required=True, help="tag or commit of the previous release")
    p.add_argument(
        "--release",
        action="append",
        required=True,
        metavar="DATE=VERSION",
        help="release date and its insight version, such as 2027-01-12=0.8.40; repeat in order for several releases",
    )
    p.add_argument("--ref", default="origin/main", help="branch to read (default: origin/main)")
    p.add_argument("--body-limit", type=int, default=1500, help="characters kept of each description (default: 1500)")
    p.add_argument("--out", required=True, type=pathlib.Path)
    a = p.parse_args()

    a.out.mkdir(parents=True, exist_ok=True)
    base = run("git", "rev-parse", f"{a.since}^{{commit}}", cwd=a.clone).strip()
    if base not in run("git", "rev-list", "--first-parent", a.ref, cwd=a.clone).split():
        sys.exit(
            f"{a.since} is not on {a.ref} itself, so its range would repeat backported changes. Pass the commit on {a.ref} that it was cut from."
        )
    log = list(commits(a.clone, f"{a.since}..{a.ref}"))
    charts = {m[1]: (c["when"].date(), m[2]) for c in log if (m := CHART.match(c["subject"]))}
    releases = [item.partition("=")[::2] for item in a.release]
    try:
        releases = [(dt.date.fromisoformat(day).isoformat(), version) for day, version in releases]
    except ValueError as error:
        sys.exit(f"--release takes DATE=VERSION with an ISO date: {error}")
    unknown = [version for _, version in releases if version not in charts]
    if unknown:
        sys.exit(f"no build of {', '.join(unknown)} between {a.since} and {a.ref}")
    position = {c["sha"]: i for i, c in enumerate(log)}
    order = [
        next((i for sha, i in position.items() if sha.startswith(charts[version][1])), None) for _, version in releases
    ]
    days = [day for day, _ in releases]
    if None in order or order != sorted(set(order)) or days != sorted(set(days)):
        sys.exit("give the releases oldest first, each with its own date and its own build")

    kept = [c for c in log if (m := SUBJECT.match(c["subject"])) is None or m["type"] in READ_BODY]
    prs = pull_requests(kept)

    start = a.since
    summary = []
    for day, version in releases:
        when, sha = charts[version]
        items = [c for c in commits(a.clone, f"{start}..{sha}") if not c["subject"].startswith("chore(release)")]
        for c in items:
            m = SUBJECT.match(c["subject"])
            c["type"] = m["type"] if m else "other"
        read = [c for c in items if c["type"] in READ_BODY]
        rest = [c for c in items if c["type"] not in READ_BODY]
        bodies = [describe(a.clone, c, prs) for c in read]
        lines = [f"# {day} · insight version {version} · built {when} from {sha} · {start}..{sha}", ""]
        empty = 0
        for c, (url, body) in zip(read, bodies):
            body = body.replace("\r", "")
            body = NOISE.sub("\n", body)
            cut = CUT.search(body)
            body = (body[: cut.start()] if cut else body).strip()
            empty += not body
            if len(body) > a.body_limit or cut:
                body = body[: a.body_limit] + " [CUT SHORT]"
            inside = set(numbers_in(run("git", "log", "-1", "--format=%b", c["sha"], cwd=a.clone))) - set(
                numbers_in(c["subject"])
            )
            if inside:
                body += "\n\nALSO CONTAINS " + " ".join(f"#{n}" for n in sorted(inside))
            lines += [
                f"## {c['subject']}",
                f"{c['sha'][:9]} {url or 'NO PR FOUND, commit body below'}",
                "",
                body or "[EMPTY]",
                "",
            ]
        lines += ["## Titles only (refactor, chore, security, docs, test, ci)", ""]
        lines += [f"- {c['sha'][:9]} {c['subject']}" for c in rest]
        path = a.out / f"{day}.md"
        path.write_text("\n".join(lines) + "\n")
        missing = sum(url is None for url, _ in bodies)
        summary.append(
            f"{day}  {version}  {start}..{sha}  {len(read)} described, {len(rest)} titles only, {missing} without a PR, {empty} empty  {path}"
        )
        start = sha
    sys.stdout.write("\n".join(summary) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
