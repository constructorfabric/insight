"""Removing one instance while its siblings keep running.

The multi-instance case neither existing removal path covers: the cascade fires
only when a connector has NO Secret, and the orphan GC only when the connector
itself is unknown. Between them sits the ordinary thing an operator does —
delete the second Secret — and its source and schedule have to go with it while
the first instance is left untouched.

Every case here is about a refusal as much as a removal: this pass deletes live
Airbyte sources, so what it declines to touch is the part worth pinning.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

from reconcile_inputs import Definition, Source, listing, plan_row

ROOT = Path(__file__).resolve().parents[1]
FINDER = ROOT / "python" / "find_removed_instances.py"

TENANT = "example-tenant"


def find(
    tmp_path: Path,
    plan: list[str],
    sources: list[Source],
    connector: str | None = None,
    definitions: list[Definition] | None = None,
) -> list[tuple[str, ...]]:
    plan_file = tmp_path / "plan.tsv"
    plan_file.write_text("\n".join(plan) + "\n", encoding="utf-8")
    definitions_file = tmp_path / "definitions.json"
    definitions_file.write_text(listing(definitions or []), encoding="utf-8")
    argv = [sys.executable, str(FINDER), str(plan_file), TENANT, str(definitions_file)]
    if connector is not None:
        argv.append(connector)
    result = subprocess.run(argv, input=listing(sources), capture_output=True, text=True, check=False)
    assert result.returncode == 0, result.stderr
    return [tuple(line.split("\t")) for line in result.stdout.splitlines()]


#: One connector installed twice, as Airbyte holds it.
SIBLINGS = [
    Source(f"claude-team-claude-team-main-{TENANT}", "src-main", tenant=TENANT),
    Source(f"claude-team-claude-team-second-{TENANT}", "src-second", tenant=TENANT),
]


class TestTheSiblingCase:
    def test_the_instance_whose_secret_is_gone_is_removed(self, tmp_path: Path) -> None:
        removed = find(tmp_path, [plan_row("claude-team", "claude-team-main", "secret-main")], SIBLINGS)

        assert removed == [("src-second", "claude-team", "claude-team-second")]

    def test_the_surviving_instance_is_left_alone(self, tmp_path: Path) -> None:
        """The whole point of the pass: deleting the second Secret must not cost
        the first instance its source."""
        removed = find(
            tmp_path,
            [
                plan_row("claude-team", "claude-team-main", "secret-main"),
                plan_row("claude-team", "claude-team-second", "secret-second"),
            ],
            SIBLINGS,
        )

        assert removed == []


class TestWhatThisPassRefusesToTouch:
    def test_a_connector_with_no_instance_left_belongs_to_the_cascade(self, tmp_path: Path) -> None:
        """The cascade takes its definition and schedules too. Taking the
        sources here would race it and report one removal twice."""
        removed = find(
            tmp_path,
            [plan_row("claude-team")],
            [Source(f"claude-team-claude-team-main-{TENANT}", "src-main", tenant=TENANT)],
        )

        assert removed == []

    def test_a_source_that_does_not_carry_this_tenant_is_left_alone(self, tmp_path: Path) -> None:
        """Its instance cannot be read out of the name, and deleting a source
        whose owner is unknown is how a healthy connector loses its data."""
        removed = find(
            tmp_path,
            [plan_row("claude-team", "claude-team-main", "secret-main")],
            [Source("claude-team-claude-team-second-someone-else", "src-elsewhere", tenant="someone-else")],
        )

        assert removed == []

    def test_a_longer_connector_keeps_its_own_sources(self, tmp_path: Path) -> None:
        """`claude-team` is a prefix of `claude-team-invoices`. Matched as a
        bare prefix, the short one would claim every source of the long one and
        delete all of them."""
        removed = find(
            tmp_path,
            [
                plan_row("claude-team", "claude-team-main", "secret-a"),
                plan_row("claude-team-invoices", "claude-team-invoices-main", "secret-b"),
            ],
            [
                Source(f"claude-team-claude-team-main-{TENANT}", "src-team", tenant=TENANT),
                Source(f"claude-team-invoices-claude-team-invoices-main-{TENANT}", "src-invoices", tenant=TENANT),
            ],
        )

        assert removed == []


#: `claude-team` with the source id `invoices-main` is named exactly as an
#: instance of `claude-team-invoices` would be — the INVARIANT in
#: `python/airbyte_sources.py`.
AMBIGUOUS = Source(f"claude-team-invoices-main-{TENANT}", "src-ambiguous", "def-team", tenant=TENANT)
BOTH_PUBLISHED = [Definition("claude-team", "def-team"), Definition("claude-team-invoices", "def-invoices")]


class TestANameTwoConnectorsCanSpell:
    def test_a_live_source_is_not_pruned_as_its_neighbours_removed_instance(self, tmp_path: Path) -> None:
        """The destructive case. Read as `claude-team-invoices`'s, the instance
        comes out as `main`, which that connector does not have — so the pass
        would delete a source that is live, configured, and someone else's."""
        removed = find(
            tmp_path,
            [
                plan_row("claude-team", "invoices-main", "secret-a"),
                plan_row("claude-team-invoices", "claude-team-invoices-main", "secret-b"),
            ],
            [AMBIGUOUS],
            definitions=BOTH_PUBLISHED,
        )

        assert removed == [], "a live source was pruned under another connector's name"

    def test_the_definition_still_names_its_owner_when_the_instance_is_gone(self, tmp_path: Path) -> None:
        """The other half: the same name, and this time the Secret really is
        gone. It must be removed as `claude-team`'s instance `invoices-main`,
        never as `claude-team-invoices`'s instance `main`."""
        removed = find(
            tmp_path,
            [
                plan_row("claude-team", "claude-team-main", "secret-a"),
                plan_row("claude-team-invoices", "claude-team-invoices-main", "secret-b"),
            ],
            [AMBIGUOUS],
            definitions=BOTH_PUBLISHED,
        )

        assert removed == [("src-ambiguous", "claude-team", "invoices-main")]

    def test_a_source_outside_the_listing_is_claimed_by_nobody(self, tmp_path: Path) -> None:
        """Fail closed per source: the listing reads but does not carry this
        source's definition, so the name is all there is — and two connectors
        can spell it. Inaction is the only answer that cannot delete the wrong
        connector's data."""
        removed = find(
            tmp_path,
            [
                plan_row("claude-team", "claude-team-main", "secret-a"),
                plan_row("claude-team-invoices", "claude-team-invoices-main", "secret-b"),
            ],
            [AMBIGUOUS],
            definitions=[Definition("gitlab", "def-gitlab")],
        )

        assert removed == []

    def test_a_source_of_a_connector_outside_the_filter_is_left_alone(self, tmp_path: Path) -> None:
        """`--connector` narrows what a tick reconciles, so it has to narrow
        what the tick removes by the same amount."""
        removed = find(
            tmp_path,
            [plan_row("claude-team", "claude-team-main", "secret-a"), plan_row("zulip", "zulip-main", "secret-b")],
            [
                Source(f"claude-team-claude-team-gone-{TENANT}", "src-gone", tenant=TENANT),
                Source(f"zulip-zulip-gone-{TENANT}", "src-zulip-gone", tenant=TENANT),
            ],
            connector="zulip",
        )

        assert removed == [("src-zulip-gone", "zulip", "zulip-gone")]


class TestANeighbourTenant:
    def test_a_source_configured_for_another_tenant_is_never_removed(self, tmp_path: Path) -> None:
        """The name is not the proof of the tenant: the source configuration is."""
        removed = find(
            tmp_path,
            [plan_row("claude-team", "claude-team-main", "insight-claude-team-main")],
            [
                Source(f"claude-team-claude-team-main-{TENANT}", "src-main", tenant=TENANT),
                Source(f"claude-team-claude-team-second-{TENANT}", "src-other", tenant="example-neighbour"),
            ],
        )

        assert removed == []


class TestASourceWithNoTenant:
    def test_the_pass_stops_and_names_it(self, tmp_path: Path) -> None:
        plan = tmp_path / "plan.tsv"
        plan.write_text(plan_row("claude-team", "claude-team-main", "secret-main") + "\n", encoding="utf-8")
        definitions = tmp_path / "definitions.json"
        definitions.write_text("[]", encoding="utf-8")
        sources = [
            Source(f"claude-team-claude-team-second-{TENANT}", "src-second", tenant=TENANT),
            Source(f"claude-team-claude-team-third-{TENANT}", "src-untenanted"),
        ]

        result = subprocess.run(
            [sys.executable, str(FINDER), str(plan), TENANT, str(definitions)],
            input=listing(sources),
            capture_output=True,
            text=True,
            check=False,
        )

        assert result.returncode != 0
        assert result.stdout == "", "the pass emitted a source to delete while one of unknown tenant exists"
        assert "src-untenanted have no insight_tenant_id" in result.stderr
