"""Two tenants with the same GitHub directory source, member id and login keep their own member profiles."""

from __future__ import annotations

import pytest
from git_rows import EMAIL, WATERMARK_LEAK, key
from two_tenants import OTHER_TENANT, TENANT, TENANTS, TenantLeak, Warehouse, assert_rows_or_leak

BRONZE = "bronze_github_directory"
ORG = "acme"
MEMBER = 4242
LOGIN = "author"
NOREPLY = f"{LOGIN}@users.noreply.github.com"
IDENTITY = "github_directory__identity_inputs"


def _member(case: Warehouse, tenant: str, email: str, name: str) -> None:
    case.insert(
        f"{BRONZE}.org_members",
        tenant,
        {
            "unique_key": key(tenant, ORG, MEMBER),
            "collected_at": "2026-01-10T00:00:00Z",
            "org": ORG,
            "login": LOGIN,
            "member_id": MEMBER,
            "name": name,
            "email": email,
            "role": "MEMBER",
        },
    )


def _noreply_commit(case: Warehouse, tenant: str) -> None:
    case.insert(
        "bronze_github.commits",
        tenant,
        {
            "unique_key": key(tenant, "https://github.com/acme/platform.git", "c0".ljust(40, "0")),
            "repository": "https://github.com/acme/platform.git",
            "sha": "c0".ljust(40, "0"),
            "authored_date": "2026-01-02T09:00:00Z",
            "committed_date": "2026-01-02T09:00:00Z",
            "author_name": "Example Author",
            "author_email": NOREPLY,
            "is_merge": False,
        },
    )


def _identity(case: Warehouse) -> dict[str, list[dict[str, object]]]:
    return case.by_tenant(
        "SELECT DISTINCT toString(insight_tenant_id) AS insight_tenant_id, source_account_id, value_type, value"
        f" FROM staging.{IDENTITY} WHERE value_type IN ('email', 'display_name')"
        " ORDER BY insight_tenant_id, value_type"
    )


def _profile(email: str, name: str) -> list[dict[str, object]]:
    return [
        {"source_account_id": str(MEMBER), "value_type": "display_name", "value": name},
        {"source_account_id": str(MEMBER), "value_type": "email", "value": email},
    ]


def test_each_tenant_reads_only_its_own_member_profile(case: Warehouse) -> None:
    _member(case, OTHER_TENANT, "other@example.com", "Other Name")
    _member(case, TENANT, EMAIL, "Example Author")
    case.build(f"+{IDENTITY}")

    assert _identity(case) == {
        OTHER_TENANT: _profile("other@example.com", "Other Name"),
        TENANT: _profile(EMAIL, "Example Author"),
    }


def test_a_member_login_known_only_in_another_tenant_does_not_claim_a_noreply_email(case: Warehouse) -> None:
    for tenant in TENANTS:
        _noreply_commit(case, tenant)
    _member(case, TENANT, EMAIL, "Example Author")
    case.build("+github__account_emails")

    owners = case.by_tenant(
        "SELECT insight_tenant_id, account_id FROM staging.github__account_emails"
        f" WHERE email = '{NOREPLY}' ORDER BY insight_tenant_id"
    )

    assert owners == {OTHER_TENANT: [], TENANT: [{"account_id": str(MEMBER)}]}, owners


@pytest.mark.parametrize(
    "full_refresh",
    [pytest.param(False, marks=pytest.mark.xfail(strict=True, raises=TenantLeak, reason=WATERMARK_LEAK)), True],
    ids=["incremental", "full-refresh"],
)
def test_identity_inputs_keep_a_tenant_whose_history_is_older_than_another_tenants_watermark(
    case: Warehouse, full_refresh: bool
) -> None:
    _member(case, TENANT, EMAIL, "Example Author")
    case.build(f"+{IDENTITY}")
    _member(case, OTHER_TENANT, "other@example.com", "Other Name")
    case.build("+github_directory__org_members_snapshot")
    case.track_earlier("github_directory__org_members_snapshot", OTHER_TENANT)
    case.build("github_directory__org_members_fields_history")
    case.build(IDENTITY, full_refresh=full_refresh)

    assert_rows_or_leak(
        _identity(case),
        {OTHER_TENANT: _profile("other@example.com", "Other Name"), TENANT: _profile(EMAIL, "Example Author")},
        OTHER_TENANT,
    )
