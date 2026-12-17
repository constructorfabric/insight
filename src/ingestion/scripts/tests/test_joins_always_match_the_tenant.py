"""Every join in a dbt model matches the tenant on both sides.

Two tenants can hold the same source, account, issue and person IDs. A join
that matches only on those IDs pairs the rows of one tenant with the rows of
the other, and the result carries data across the tenant boundary.
"""

from __future__ import annotations

import re
from collections.abc import Iterator
from typing import NamedTuple

import pytest
from dbt_models import INGESTION, models

COMMENT = re.compile(r"--[^\n]*|\{#.*?#\}", re.DOTALL)
STRING = re.compile(r"'(?:\\.|[^'\\])*'")
JOIN = re.compile(r"\bJOIN\b", re.IGNORECASE)
CONDITION_START = re.compile(r"\b(?:ON|USING|JOIN)\b", re.IGNORECASE)
CONDITION_END = re.compile(
    r"\b(?:JOIN|WHERE|PREWHERE|GROUP\s+BY|ORDER\s+BY|HAVING|UNION|SETTINGS|LIMIT|QUALIFY|WINDOW"
    r"|LEFT|RIGHT|INNER|FULL|CROSS|ARRAY|GLOBAL|ASOF|SEMI|ANTI|ANY|ALL)\b(?!\s*\()|;",
    re.IGNORECASE,
)
CONJUNCTION = re.compile(r"\bAND\b", re.IGNORECASE)
EQUALITY = re.compile(r"\bIS\s+NOT\s+DISTINCT\s+FROM\b|(?<![!<>=])=(?!=)", re.IGNORECASE)
TENANT = re.compile(r"tenant", re.IGNORECASE)
MACRO_CALL = re.compile(r"\{\{-?\s*(\w+)\s*\(.*\)\s*-?\}\}", re.DOTALL)

# INVARIANT: `unique_key` starts with `{insight_tenant_id}-`, so an equality on it matches the tenant.
KEYS_THAT_CARRY_THE_TENANT = re.compile(r"\bunique_key\b")

EXEMPT = {
    "dbt/macros/snapshot.sql": "the macro refuses a key without the tenant",
    "dbt/macros/silver_incremental_watermark.sql": "the macro refuses a key list without the tenant",
    "dbt/tests/assert_staging_rows_reach_silver.sql": "k is cityHash64(unique_key)",
}


class JoinCondition(NamedTuple):
    line: int
    kind: str
    text: str


def blank_strings(sql: str) -> str:
    """Replace the content of each string literal with spaces, so keywords in a string do not count."""
    return STRING.sub(lambda literal: "'" + " " * (len(literal.group()) - 2) + "'", sql)


def depth_zero_match(masked: str, start: int, pattern: re.Pattern[str]) -> tuple[int, re.Match[str] | None]:
    """Find `pattern` outside parentheses, before the enclosing `)` closes."""
    depth = 0
    for position in range(start, len(masked)):
        char = masked[position]
        if char == "(":
            depth += 1
        elif char == ")":
            if depth == 0:
                return position, None
            depth -= 1
        elif depth == 0 and (match := pattern.match(masked, position)):
            return position, match
    return len(masked), None


def join_conditions(sql: str) -> Iterator[JoinCondition]:
    """Yield each `ON` or `USING` join condition."""
    sql = COMMENT.sub(lambda comment: "\n" * comment.group().count("\n"), sql)
    masked = blank_strings(sql)
    for join in JOIN.finditer(masked):
        _, start = depth_zero_match(masked, join.end(), CONDITION_START)
        if start is None or start.group().upper() == "JOIN":
            continue

        end, _ = depth_zero_match(masked, start.end(), CONDITION_END)
        line = sql.count("\n", 0, join.start()) + 1
        yield JoinCondition(line, start.group().upper(), sql[start.end() : end].strip())


def split_depth_zero(text: str, pattern: re.Pattern[str]) -> list[str]:
    masked = blank_strings(text)
    parts = []
    start = 0
    while (found := depth_zero_match(masked, start, pattern))[1] is not None:
        position, match = found
        parts.append(text[start:position])
        start = match.end()
    parts.append(text[start:])
    return parts


def equates(conjunct: str, key: re.Pattern[str]) -> bool:
    sides = split_depth_zero(conjunct, EQUALITY)
    return len(sides) == 2 and all(key.search(blank_strings(side)) for side in sides)


def macro_body(name: str) -> str | None:
    definition = re.compile(rf"\{{%-?\s*macro\s+{name}\s*\(.*?%\}}(.*?)\{{%-?\s*endmacro", re.DOTALL)
    for path in (INGESTION / "dbt" / "macros").rglob("*.sql"):
        if found := definition.search(path.read_text()):
            return found.group(1)
    return None


def matches_the_tenant(condition: JoinCondition) -> bool:
    if condition.kind == "USING":
        return bool(TENANT.search(condition.text) or KEYS_THAT_CARRY_THE_TENANT.search(condition.text))

    if call := MACRO_CALL.fullmatch(condition.text):
        body = macro_body(call.group(1))
        return body is not None and matches_the_tenant(JoinCondition(condition.line, "ON", body.strip()))

    conjuncts = split_depth_zero(condition.text, CONJUNCTION)
    return any(equates(conjunct, TENANT) or equates(conjunct, KEYS_THAT_CARRY_THE_TENANT) for conjunct in conjuncts)


def offenders_in(sql: str) -> list[JoinCondition]:
    return [condition for condition in join_conditions(sql) if not matches_the_tenant(condition)]


@pytest.mark.parametrize(
    ("sql", "expected"),
    [
        ("FROM a JOIN b ON a.insight_source_id = b.insight_source_id AND a.issue_id = b.issue_id", True),
        ("FROM a LEFT JOIN b ON b.account_id = a.author_id", True),
        ("FROM a JOIN b ON lower(a.email) = b.email", True),
        ("FROM a JOIN b ON a.commit_hash = b.commit_hash", True),
        ("FROM a JOIN b USING (insight_source_id, issue_id)", True),
        ("FROM a JOIN b ON a.account_id = b.account_id WHERE a.insight_tenant_id = 't'", True),
        ("FROM a JOIN b ON a.issue_id = b.issue_id AND a.insight_tenant_id = 't'", True),
        ("FROM a JOIN b ON a.issue_id = b.issue_id AND a.insight_tenant_id != b.insight_tenant_id", True),
        ("FROM a JOIN b ON a.issue_id = b.issue_id AND a.insight_tenant_id = 'tenant-1'", True),
        ("FROM a JOIN b ON a.issue_id = b.issue_id AND a.insight_tenant_id = {{ var('insight_tenant_id') }}", True),
        (
            "FROM t JOIN (SELECT x.issue_id FROM x JOIN y ON y.insight_tenant_id = x.insight_tenant_id"
            " AND y.issue_id = x.issue_id) AS s ON s.issue_id = t.issue_id",
            True,
        ),
        ("FROM a JOIN b ON a.issue_id = b.issue_id -- AND a.insight_tenant_id = b.insight_tenant_id\n", True),
        ("FROM a JOIN b ON a.label = 'JOIN b ON a.insight_tenant_id = b.insight_tenant_id'", True),
        (
            "FROM a JOIN b ON a.insight_tenant_id = b.insight_tenant_id AND a.insight_source_id = b.insight_source_id",
            False,
        ),
        ("FROM a JOIN b ON a.insight_tenant_id IS NOT DISTINCT FROM b.insight_tenant_id AND a.x = b.x", False),
        ("FROM a JOIN b USING (insight_tenant_id, insight_source_id, issue_id)", False),
        (
            "FROM a JOIN b ON b.insight_tenant_id = {{ bronze_tenant('a.insight_tenant_id') }}"
            " AND b.issue_id = a.issue_id",
            False,
        ),
        ("FROM a JOIN b ON coalesce(a.insight_tenant_id, '') = b.tenant_key AND a.email = b.email", False),
        ("FROM a JOIN b ON a.unique_key = b.unique_key AND a.version = b.version + 1", False),
        ("FROM a ARRAY JOIN splitByChar(';', a.issue_ids) AS issue_id", False),
        ("FROM a CROSS JOIN b", False),
        ("FROM prs JOIN result ON {{ git_merge_result_match('prs', 'result') }}", False),
    ],
)
def test_the_detector_flags_a_join_that_does_not_match_the_tenant(sql: str, expected: bool) -> None:
    assert bool(offenders_in(sql)) is expected, f"should {'flag' if expected else 'pass'}: {sql!r}"


def test_every_join_matches_the_tenant() -> None:
    offenders = [
        f"{path.relative_to(INGESTION)}:{condition.line}: {condition.kind} {condition.text}"
        for path in models()
        if str(path.relative_to(INGESTION)) not in EXEMPT
        for condition in offenders_in(path.read_text())
    ]

    assert offenders == [], "match insight_tenant_id on both sides of every join:\n" + "\n".join(offenders)


@pytest.mark.parametrize("relative_path", sorted(EXEMPT))
def test_each_exemption_covers_a_join_the_detector_flags(relative_path: str) -> None:
    assert offenders_in((INGESTION / relative_path).read_text()), f"remove the stale exemption: {relative_path}"
