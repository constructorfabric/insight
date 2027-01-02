"""Which tenant reconcile writes into Airbyte and Argo.

Reconcile names everything by the tenant UUID. A neighbour tenant with the same
connectors and source ids in the same Airbyte workspace gets its own sources,
connections and schedules. The objects of the first tenant do not change.
"""

from __future__ import annotations

from conftest import CONNECTORS, Snapshot, Stand

TENANT = "0f6b3c2e-5d4a-4e7b-9c1d-2a3b4c5d6e7f"
NEIGHBOUR = "7a1e9d4c-3b2f-4c6a-8e5d-1f0a9b8c7d6e"
TENANT_LABEL = "insight.cyberfabric.com/tenant"


def _synthetic_state(stand: Stand, connection: dict) -> dict:
    catalog = stand.airbyte._post("/api/v1/connections/get", {"connectionId": connection["connectionId"]})
    streams = [s["stream"] for s in catalog["syncCatalog"]["streams"] if s["config"]["selected"]]
    return {
        "stateType": "stream",
        "streamState": [
            {
                "streamDescriptor": {
                    "name": s["name"],
                    **({"namespace": s["namespace"]} if s.get("namespace") else {}),
                },
                "streamState": {"cursor": "2024-01-01T00:00:00Z"},
            }
            for s in streams
        ],
    }


def _ids(snapshot: Snapshot) -> tuple[set[str], set[str]]:
    return (
        {s["sourceId"] for s in snapshot.sources.values()},
        {c["connectionId"] for c in snapshot.connections.values()},
    )


def test_a_fresh_install_names_everything_by_the_tenant(stand: Stand) -> None:
    stand.apply_connector_secrets()
    stand.reconcile(INSIGHT_TENANT_ID=TENANT)
    first = stand.snapshot()

    assert set(first.sources) == {f"{c}-main-{TENANT}" for c in CONNECTORS}, sorted(first.sources)
    assert set(first.connections) == {f"{c}-main-{TENANT}-conn" for c in CONNECTORS}, sorted(first.connections)
    assert len(first.cronworkflows) == len(CONNECTORS), sorted(first.cronworkflows)
    assert {cw["metadata"]["labels"][TENANT_LABEL] for cw in first.cronworkflows.values()} == {TENANT}

    stand.reconcile(INSIGHT_TENANT_ID=TENANT)
    second = stand.snapshot()

    assert _ids(second) == _ids(first), "a second tick must change nothing"
    assert set(second.cronworkflows) == set(first.cronworkflows)


def test_a_neighbour_tenant_gets_its_own_objects_and_leaves_ours_alone(stand: Stand) -> None:
    stand.apply_connector_secrets()
    stand.reconcile(INSIGHT_TENANT_ID=TENANT)
    for connection in stand.snapshot().connections.values():
        stand.airbyte.set_state(connection["connectionId"], _synthetic_state(stand, connection))
    ours = stand.snapshot()

    stand.reconcile(INSIGHT_TENANT_ID=NEIGHBOUR)
    both = stand.snapshot()

    neighbour_sources = {f"{c}-main-{NEIGHBOUR}" for c in CONNECTORS}
    assert set(both.sources) == set(ours.sources) | neighbour_sources, sorted(both.sources)
    for name, source in ours.sources.items():
        assert both.sources[name]["sourceId"] == source["sourceId"]
        assert both.sources[name]["connectionConfiguration"]["insight_tenant_id"] == TENANT
    for name in neighbour_sources:
        assert both.sources[name]["connectionConfiguration"]["insight_tenant_id"] == NEIGHBOUR
    for name, connection in ours.connections.items():
        assert both.connections[name]["connectionId"] == connection["connectionId"]
        assert both.states[name] == ours.states[name], f"the neighbour changed the sync state of {name}"
    assert set(ours.cronworkflows) <= set(both.cronworkflows), "the neighbour removed a schedule of ours"
    labels = [cw["metadata"]["labels"][TENANT_LABEL] for cw in both.cronworkflows.values()]
    assert sorted(labels) == sorted([TENANT, NEIGHBOUR] * len(CONNECTORS))
