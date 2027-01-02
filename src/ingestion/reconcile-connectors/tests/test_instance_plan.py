"""The desired state: every descriptor, joined with every instance of it.

This is the relation the whole tick is driven from, including its destructive
half — "not in the plan" is what removes a source. So the cases here are mostly
about what the plan must NOT say: not short because an annotation was missing,
not arbitrary because two Secrets claimed one instance, not silent about a
connector this build does not ship.

Run: pytest src/ingestion/reconcile-connectors/tests
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest
from extract_secret_loop import Metadata, Secret

ROOT = Path(__file__).resolve().parents[1]
EXTRACT = ROOT / "python" / "extract_secret_loop.py"
PLAN = ROOT / "python" / "plan_instances.py"

DESCRIPTOR_COLUMNS = ("dir", "1", "nocode", "", "")
TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
NEIGHBOUR = "0f6b3c2e-1a2b-4c3d-8e4f-5a6b7c8d9e0f"


def descriptor(name: str) -> str:
    """The seven columns `disc_load_descriptors` emits, namespace last."""
    namespace = "bronze_" + name.replace("-", "_")
    return "\t".join([name, *DESCRIPTOR_COLUMNS, namespace])


def secret_row(connector: str, source_id: str, name: str, cfg_hash: str = "hash", tenant: str = TENANT) -> str:
    return "\t".join([connector, source_id, name, cfg_hash, tenant])


def run_plan(
    tmp_path: Path, descriptors: list[str], secrets: list[str], *install_tenant: str
) -> subprocess.CompletedProcess[str]:
    descriptors_file = tmp_path / "descriptors.tsv"
    secrets_file = tmp_path / "secrets.tsv"
    descriptors_file.write_text("\n".join(descriptors) + "\n", encoding="utf-8")
    secrets_file.write_text("\n".join(secrets) + "\n" if secrets else "", encoding="utf-8")
    return subprocess.run(
        [sys.executable, str(PLAN), str(descriptors_file), str(secrets_file), *install_tenant],
        capture_output=True,
        text=True,
        check=False,
    )


def instances(result: subprocess.CompletedProcess[str]) -> list[tuple[str, str, str]]:
    """`(connector, source_id, secret_name)` per emitted row."""
    rows = []
    for line in result.stdout.splitlines():
        fields = line.split("\t")
        rows.append((fields[0], fields[7], fields[8]))
    return rows


def tenants(result: subprocess.CompletedProcess[str]) -> list[tuple[str, str, str]]:
    return [(fields[10], fields[0], fields[7]) for fields in (line.split("\t") for line in result.stdout.splitlines())]


def run_extract(secrets: list[dict], *legacy: str) -> subprocess.CompletedProcess[str]:
    return run_extract_with([], secrets, *legacy)


def run_extract_with(borrowers: list[str], secrets: list[dict], *legacy: str) -> subprocess.CompletedProcess[str]:
    return run_extract_listing(json.dumps({"items": secrets}), *legacy, *borrowers)


def run_extract_listing(listing: str, *arguments: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(EXTRACT), *arguments], input=listing, capture_output=True, text=True, check=False
    )


def a_secret(name: str, annotations: dict[str, str], tenant: str | None = TENANT) -> dict:
    labels = {} if tenant is None else {"insight.cyberfabric.com/tenant": tenant}
    metadata = Metadata(name=name, annotations=annotations, labels=labels)
    return Secret(metadata=metadata, data={"k": "dg=="}).model_dump(mode="json")


JIRA = {"insight.cyberfabric.com/connector": "jira"}


class TestTheTenantOfASecret:
    def test_the_tenant_label_names_the_tenant(self) -> None:
        result = run_extract([a_secret("insight-jira", JIRA)], "--legacy-tenant", NEIGHBOUR)

        assert result.returncode == 0, result.stderr
        assert result.stdout.strip().split("\t")[4] == TENANT

    def test_a_secret_without_the_label_takes_the_legacy_tenant(self) -> None:
        result = run_extract([a_secret("insight-jira", JIRA, tenant=None)], "--legacy-tenant", NEIGHBOUR)

        assert result.returncode == 0, result.stderr
        assert result.stdout.strip().split("\t")[4] == NEIGHBOUR

    @pytest.mark.parametrize("label", [TENANT.upper(), TENANT.replace("-", "")], ids=["uppercase", "no-hyphens"])
    def test_a_label_names_its_uuid_in_the_canonical_form(self, label: str) -> None:
        result = run_extract([a_secret("insight-jira", JIRA, tenant=label)])

        assert result.returncode == 0, result.stderr
        assert result.stdout.strip().split("\t")[4] == TENANT, f"should read {label!r} as {TENANT}"

    @pytest.mark.parametrize(
        ("tenant", "legacy"),
        [
            (None, ()),
            ("", ("--legacy-tenant", NEIGHBOUR)),
            ("default", ("--legacy-tenant", NEIGHBOUR)),
            ("00000000-0000-0000-0000-000000000000", ("--legacy-tenant", NEIGHBOUR)),
        ],
        ids=["unlabelled-outside-the-app-namespace", "empty", "not-a-uuid", "nil"],
    )
    def test_a_secret_without_a_valid_tenant_is_a_row_without_a_tenant_and_a_warning(
        self, tenant: str | None, legacy: tuple[str, ...]
    ) -> None:
        result = run_extract([a_secret("insight-jira", JIRA, tenant=tenant)], *legacy)

        assert result.returncode == 0, result.stderr
        assert result.stdout == "jira\tmain\tinsight-jira\t\t\n", f"should refuse: {tenant!r}"
        assert "WARN: secret insight-jira has no valid insight.cyberfabric.com/tenant label" in result.stderr


class TestASecretIsReadIntoAnInstance:
    def test_the_annotated_source_id_names_the_instance(self) -> None:
        result = run_extract(
            [
                a_secret(
                    "insight-claude-team-second",
                    {
                        "insight.cyberfabric.com/connector": "claude-team",
                        "insight.cyberfabric.com/source-id": "claude-team-second",
                    },
                )
            ]
        )

        assert result.returncode == 0, result.stderr
        assert result.stdout.split("\t")[:3] == ["claude-team", "claude-team-second", "insight-claude-team-second"]

    def test_a_secret_naming_no_source_id_is_the_main_instance(self) -> None:
        """Not skipped. A skipped Secret takes its connector out of the desired
        state, and a connector absent from the desired state is one the loop
        deletes the sources of."""
        result = run_extract([a_secret("insight-claude-team", {"insight.cyberfabric.com/connector": "claude-team"})])

        assert result.returncode == 0, result.stderr
        assert result.stdout.split("\t")[1] == "main"

    @pytest.mark.parametrize(
        "source_id",
        [f"x\tinsight-jira\tforged\t{NEIGHBOUR}", "x\nother", 'x"', "Main", "-main", "a" * 65],
        ids=["tab", "newline", "quote", "upper-case", "leading-dash", "too-long"],
    )
    def test_a_secret_with_an_invalid_source_id_is_held_without_its_value(self, source_id: str) -> None:
        result = run_extract([a_secret("insight-jira", {**JIRA, "insight.cyberfabric.com/source-id": source_id})])

        assert result.returncode == 0, result.stderr
        assert result.stdout == "jira\t\tinsight-jira\t\t\n", f"should hold: {source_id!r}"
        assert "WARN: secret insight-jira has an invalid insight.cyberfabric.com/source-id annotation" in result.stderr

    @pytest.mark.parametrize("connector", ["jira\tx", "jira\n", "Jira"], ids=["tab", "newline", "upper-case"])
    def test_a_secret_with_an_invalid_connector_is_skipped_with_a_warning(self, connector: str) -> None:
        result = run_extract([a_secret("insight-jira", {"insight.cyberfabric.com/connector": connector})])

        assert result.returncode == 0, result.stderr
        assert result.stdout == "", f"should skip: {connector!r}"
        assert "WARN: secret insight-jira has an invalid insight.cyberfabric.com/connector annotation" in result.stderr

    def test_a_secret_naming_no_connector_is_skipped_with_a_warning(self) -> None:
        """It names nothing this loop manages, so there is nothing to place it
        against — and no connector loses anything by its absence."""
        result = run_extract([a_secret("someone-elses", {"other/annotation": "x"})])

        assert result.returncode == 0, result.stderr
        assert result.stdout.strip() == ""
        assert "missing connector annotation" in result.stderr


def test_a_secret_without_annotations_or_data_is_skipped_and_the_listing_is_read() -> None:
    listing = json.dumps({"items": [{"metadata": {"name": "tls-cert"}, "type": "kubernetes.io/tls"}]})

    result = run_extract_listing(listing)

    assert result.returncode == 0, result.stderr
    assert result.stdout == ""


class TestAnUnreadableListing:
    @pytest.mark.parametrize(
        ("listing", "field", "error"),
        [
            ('{"items": {"private-value": {}}}', "items", "list_type"),
            (
                json.dumps(
                    {
                        "items": [
                            {
                                "metadata": {
                                    "name": "insight-jira",
                                    "annotations": {"insight.cyberfabric.com/connector": {"x": "private-value"}},
                                }
                            }
                        ]
                    }
                ),
                "items.0.metadata.annotations.insight.cyberfabric.com/connector",
                "string_type",
            ),
            ('{"items": [private-value', "", "json_invalid"),
        ],
        ids=["items-not-a-list", "connector-not-a-string", "not-json"],
    )
    def test_fails_naming_the_field_but_never_its_value(self, listing: str, field: str, error: str) -> None:
        result = run_extract_listing(listing)

        assert result.returncode == 1, f"should refuse: {listing!r}"
        assert result.stdout == ""
        assert f"loc={field} type={error}" in result.stderr
        assert "private-value" not in result.stderr


class TestTheJoin:
    def test_a_connector_installed_twice_is_two_rows(self, tmp_path: Path) -> None:
        result = run_plan(
            tmp_path,
            [descriptor("claude-team")],
            [
                secret_row("claude-team", "claude-team-main", "secret-main"),
                secret_row("claude-team", "claude-team-second", "secret-second"),
            ],
        )

        assert result.returncode == 0, result.stderr
        assert instances(result) == [
            ("claude-team", "claude-team-main", "secret-main"),
            ("claude-team", "claude-team-second", "secret-second"),
        ]

    def test_a_descriptor_no_secret_names_is_still_a_row(self, tmp_path: Path) -> None:
        """It is the row the loop reads as "not installed here", and the cascade
        that removes such a connector's leftovers walks the plan — dropped, its
        sources and schedules would stay behind for ever."""
        result = run_plan(tmp_path, [descriptor("jira")], [], TENANT)

        assert result.returncode == 0, result.stderr
        assert instances(result) == [("jira", "", "")]

    def test_a_secret_for_a_connector_this_build_lacks_is_reported(self, tmp_path: Path) -> None:
        result = run_plan(tmp_path, [descriptor("jira")], [secret_row("from-the-future", "main", "secret-future")])

        assert result.returncode == 0, result.stderr
        assert instances(result) == [("jira", "", "")]
        assert "this build does not ship" in result.stderr

    def test_two_secrets_claiming_one_instance_give_one_row_without_a_cfg_hash(self, tmp_path: Path) -> None:
        """Which one won would depend on the order the API listed them, so one
        tick would reconcile the instance towards one Secret's credentials and
        the next towards the other's — with nothing wrong-looking in either."""
        result = run_plan(
            tmp_path,
            [descriptor("claude-team")],
            [
                secret_row("claude-team", "main", "secret-b"),
                secret_row("claude-team", "main", "secret-a"),
                secret_row("claude-team", "main", "secret-c", tenant=NEIGHBOUR),
            ],
        )

        assert result.returncode == 0, result.stderr
        rows = sorted(tuple(line.split("\t")[7:]) for line in result.stdout.splitlines())
        assert rows == sorted([("main", "secret-a,secret-b", "", TENANT), ("main", "secret-c", "hash", NEIGHBOUR)])

    def test_two_tenants_with_the_same_instance_are_two_plans(self, tmp_path: Path) -> None:
        result = run_plan(
            tmp_path,
            [descriptor("jira"), descriptor("zulip")],
            [secret_row("jira", "main", "secret-a"), secret_row("jira", "main", "secret-b", tenant=NEIGHBOUR)],
        )

        assert result.returncode == 0, result.stderr
        assert tenants(result) == sorted(
            [(TENANT, "jira", "main"), (TENANT, "zulip", ""), (NEIGHBOUR, "jira", "main"), (NEIGHBOUR, "zulip", "")]
        )

    def test_the_install_tenant_is_planned_without_a_secret(self, tmp_path: Path) -> None:
        """Its plan holds only descriptor rows, so the cascade removes what its
        deleted Secrets left behind."""
        result = run_plan(tmp_path, [descriptor("jira")], [secret_row("jira", "main", "secret-a")], NEIGHBOUR)

        assert result.returncode == 0, result.stderr
        assert tenants(result) == sorted([(TENANT, "jira", "main"), (NEIGHBOUR, "jira", "")])

    def test_a_secret_without_a_tenant_is_a_row_without_a_tenant(self, tmp_path: Path) -> None:
        result = run_plan(
            tmp_path,
            [descriptor("jira"), descriptor("zulip")],
            [secret_row("jira", "main", "secret-a"), secret_row("jira", "main", "secret-b", "", tenant="")],
        )

        assert result.returncode == 0, result.stderr
        assert tenants(result) == [("", "jira", "main"), (TENANT, "jira", "main"), (TENANT, "zulip", "")]
        assert instances(result)[0] == ("jira", "main", "secret-b")

    def test_the_order_is_the_same_from_one_tick_to_the_next(self, tmp_path: Path) -> None:
        """The log is read by comparing ticks, which an order that moves makes
        impossible."""
        result = run_plan(
            tmp_path,
            [descriptor("zulip"), descriptor("alpha")],
            [
                secret_row("zulip", "zulip-main", "s1"),
                secret_row("alpha", "b-second", "s2"),
                secret_row("alpha", "a-first", "s3"),
            ],
        )

        assert result.returncode == 0, result.stderr
        assert [(row[0], row[1]) for row in instances(result)] == [
            ("alpha", "a-first"),
            ("alpha", "b-second"),
            ("zulip", "zulip-main"),
        ]


PREFERRED = "example-connector-secrets"
OWNER = a_secret("insight-example", {"insight.cyberfabric.com/connector": "example"})
OWN = a_secret("insight-example-joined", {"insight.cyberfabric.com/connector": "example-joined"})


class TestABorrowedSecret:
    """A descriptor with `secret.from_connector` runs on its owner's Secrets."""

    def test_every_owner_secret_is_also_an_instance_of_the_borrower(self) -> None:
        result = run_extract_with(
            ["example-joined=example"],
            [
                a_secret("insight-example", {"insight.cyberfabric.com/connector": "example"}),
                a_secret(
                    "insight-example-second",
                    {"insight.cyberfabric.com/connector": "example", "insight.cyberfabric.com/source-id": "second"},
                ),
                a_secret("insight-other", {"insight.cyberfabric.com/connector": "other"}),
            ],
        )

        assert result.returncode == 0, result.stderr
        assert [line.split("\t")[:3] for line in result.stdout.splitlines()] == [
            ["example", "main", "insight-example"],
            ["example-joined", "main", "insight-example"],
            ["example", "second", "insight-example-second"],
            ["example-joined", "second", "insight-example-second"],
            ["other", "main", "insight-other"],
        ]

    def test_the_borrower_has_no_instance_when_the_owner_has_none(self) -> None:
        """No owner Secret means "not installed", which removes the borrower's sources too."""
        result = run_extract_with(
            ["example-joined=example"], [a_secret("insight-other", {"insight.cyberfabric.com/connector": "other"})]
        )

        assert result.returncode == 0, result.stderr
        assert [line.split("\t")[0] for line in result.stdout.splitlines()] == ["other"]

    def test_the_own_secret_of_the_borrower_wins_over_the_owner_secret_for_the_same_instance(self) -> None:
        result = run_extract_with(["example-joined=example"], [OWN, OWNER])

        assert result.returncode == 0, result.stderr
        assert [line.split("\t")[:3] for line in result.stdout.splitlines()] == [
            ["example-joined", "main", "insight-example-joined"],
            ["example", "main", "insight-example"],
        ]
        assert result.stderr == (
            "WARN: secret insight-example does not configure instance example-joined/main "
            f"of tenant {TENANT}. Secret insight-example-joined configures it.\n"
        )

    @pytest.mark.parametrize(
        ("app", "preferred", "expected"),
        [
            (OWN, OWNER, {"example": f"{PREFERRED}/insight-example", "example-joined": "insight-example-joined"}),
            (OWNER, OWN, {"example": "insight-example", "example-joined": f"{PREFERRED}/insight-example-joined"}),
        ],
        ids=["owner-in-the-preferred-namespace", "own-in-the-preferred-namespace"],
    )
    def test_the_own_secret_of_the_borrower_wins_in_each_namespace(
        self, app: dict, preferred: dict, expected: dict[str, str], tmp_path: Path
    ) -> None:
        listing = tmp_path / "preferred.json"
        listing.write_text(json.dumps({"items": [preferred]}), encoding="utf-8")
        command = [sys.executable, str(EXTRACT), "--preferred", PREFERRED, "example-joined=example"]

        result = subprocess.run(
            ["bash", "-c", 'listing="$1"; shift; exec "$@" 3<"$listing"', "bash", str(listing), *command],
            input=json.dumps({"items": [app]}),
            capture_output=True,
            text=True,
            check=False,
        )

        assert result.returncode == 0, result.stderr
        rows = [line.split("\t") for line in result.stdout.splitlines()]
        assert sorted((row[0], row[2]) for row in rows) == sorted(expected.items())

    def test_the_owner_secret_gives_the_instance_after_the_own_secret_is_gone(self) -> None:
        before = run_extract_with(["example-joined=example"], [OWN, OWNER])
        after = run_extract_with(["example-joined=example"], [OWNER])

        rows = [[line.split("\t") for line in result.stdout.splitlines()] for result in (before, after)]
        joined = [[(row[1], row[2], row[4]) for row in each if row[0] == "example-joined"] for each in rows]
        assert joined == [[("main", "insight-example-joined", TENANT)], [("main", "insight-example", TENANT)]]
        assert after.stderr == ""

    @pytest.mark.parametrize(
        "others",
        [
            [
                a_secret(
                    "insight-example",
                    {"insight.cyberfabric.com/connector": "example", "insight.cyberfabric.com/source-id": "second"},
                )
            ],
            [a_secret("insight-example", {"insight.cyberfabric.com/connector": "example"}, tenant=NEIGHBOUR)],
            [],
        ],
        ids=["owner-with-another-source-id", "owner-of-another-tenant", "no-owner"],
    )
    def test_the_own_secret_of_the_borrower_runs_when_no_owner_secret_gives_its_instance(
        self, others: list[dict]
    ) -> None:
        result = run_extract_with(["example-joined=example"], [OWN, *others])

        assert result.returncode == 0, result.stderr
        rows = [line.split("\t") for line in result.stdout.splitlines()]
        assert ["example-joined", "main", "insight-example-joined", TENANT] in [[*row[:3], row[4]] for row in rows]
        assert result.stderr == ""


class TestDiscoveryReadsBorrowersFromDescriptors:
    def test_owner_and_borrowers_come_from_secret_from_connector(self, tmp_path: Path) -> None:
        for name, extra in [("example", ""), ("example-joined", "secret:\n  from_connector: example\n")]:
            directory = tmp_path / "area" / name
            directory.mkdir(parents=True)
            (directory / "descriptor.yaml").write_text(f"name: {name}\nversion: '1'\n{extra}")
        script = (
            f'export INSIGHT_NAMESPACE=ns CONNECTORS_DIR="{tmp_path}"; source "{ROOT}/lib/discover.sh"; '
            "disc_secret_borrowers; echo; disc_secret_owner example-joined; echo; disc_secret_owner example"
        )

        result = subprocess.run(["bash", "-c", script], capture_output=True, text=True, check=False)

        assert result.returncode == 0, result.stderr
        assert result.stdout.split() == ["example-joined=example", "example", "example"]
