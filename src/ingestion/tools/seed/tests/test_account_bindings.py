"""Which demo accounts the seeder binds to which seeded person."""

from __future__ import annotations

import unittest
import uuid

from insight_seed.account_bindings import (
    AccountBinding,
    DemoAccount,
    SeededPerson,
    bindings_for,
)

_TENANT_A = uuid.UUID("00000000-df51-5b42-9538-d2b56b7ee953")
_TENANT_B = uuid.UUID("11111111-1111-4111-8111-111111111111")
_SOURCE = uuid.UUID("00000000-0000-0000-0000-00000000aaaa")
_ALICE = uuid.UUID("bbbbbbbb-0000-0000-0000-000000000001")
_BOB = uuid.UUID("bbbbbbbb-0000-0000-0000-000000000002")


def _account(
    email: str, *, tenant: uuid.UUID = _TENANT_A, account_id: str = "acc-1"
) -> DemoAccount:
    return DemoAccount(
        tenant=tenant,
        source_type="slack",
        source_id=_SOURCE,
        account_id=account_id,
        email=email,
    )


def _person(email: str, person_id: uuid.UUID, *, tenant: uuid.UUID = _TENANT_A) -> SeededPerson:
    return SeededPerson(tenant=tenant, email=email, person_id=person_id)


class BindingsForTest(unittest.TestCase):
    def test_an_account_binds_to_the_seeded_person_with_its_address(self) -> None:
        account = _account("alice@example.com")

        got = bindings_for([account], [_person("alice@example.com", _ALICE)])

        self.assertEqual(got, [AccountBinding(account, _ALICE)])

    def test_addresses_match_case_insensitively(self) -> None:
        account = _account("Alice@Example.com")

        got = bindings_for([account], [_person("alice@example.com", _ALICE)])

        self.assertEqual(got, [AccountBinding(account, _ALICE)])

    def test_rejected_matches(self) -> None:
        cases = {
            "address of nobody seeded": (
                [_account("carol@example.com")],
                [_person("alice@example.com", _ALICE)],
            ),
            "same address in another tenant": (
                [_account("alice@example.com", tenant=_TENANT_B)],
                [_person("alice@example.com", _ALICE)],
            ),
            "address held by two seeded persons": (
                [_account("shared@example.com")],
                [_person("shared@example.com", _ALICE), _person("shared@example.com", _BOB)],
            ),
            "account with addresses of two persons": (
                [_account("alice@example.com"), _account("bob@example.com")],
                [_person("alice@example.com", _ALICE), _person("bob@example.com", _BOB)],
            ),
            "account with a contested address beside a clean one": (
                [_account("alice@example.com"), _account("shared@example.com")],
                [
                    _person("alice@example.com", _ALICE),
                    _person("shared@example.com", _ALICE),
                    _person("shared@example.com", _BOB),
                ],
            ),
            "whitespace is not trimmed": (
                [_account(" alice@example.com")],
                [_person("alice@example.com", _ALICE)],
            ),
        }
        for name, (accounts, persons) in cases.items():
            with self.subTest(name):
                self.assertEqual(bindings_for(accounts, persons), [], f"should not bind: {name}")

    def test_each_tenant_binds_only_to_its_own_person(self) -> None:
        in_a = _account("lead@example.com", tenant=_TENANT_A)
        in_b = _account("lead@example.com", tenant=_TENANT_B)
        persons = [
            _person("lead@example.com", _ALICE, tenant=_TENANT_A),
            _person("lead@example.com", _BOB, tenant=_TENANT_B),
        ]

        got = bindings_for([in_a, in_b], persons)

        self.assertCountEqual(got, [AccountBinding(in_a, _ALICE), AccountBinding(in_b, _BOB)])

    def test_an_account_with_several_matching_addresses_binds_once(self) -> None:
        first = _account("alice@example.com")
        second = _account("ALICE@example.com")

        got = bindings_for([first, second], [_person("alice@example.com", _ALICE)])

        self.assertEqual(got, [AccountBinding(first, _ALICE)])


if __name__ == "__main__":
    unittest.main()
